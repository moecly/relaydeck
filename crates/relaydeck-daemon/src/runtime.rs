use std::collections::{BTreeMap, BTreeSet};

use relaydeck_protocol::{
    ApiError, ApiResult, AppConfig, CoreState, CoreStatus, ErrorCode, RenderRequest,
    RuntimeCloseResult, RuntimeConnections, RuntimeDelayRequest, RuntimeDelayResult, RuntimeHealth,
    RuntimeMode, RuntimeProviderRefreshRequest, RuntimeProviders, RuntimeProxies, RuntimeProxyNode,
    RuntimeRule, RuntimeSelectRequest, RuntimeSelectionResult, RuntimeVersion,
};
use relaydeck_runtime::{RuntimeClient, RuntimeError, build_proxy_view};

use crate::Daemon;

impl Daemon {
    pub(crate) fn runtime_client(&self, config: &AppConfig) -> ApiResult<RuntimeClient> {
        RuntimeClient::new(config).map_err(runtime_error)
    }

    pub async fn runtime_proxies(&self) -> ApiResult<RuntimeProxies> {
        let config = self.raw_config().await;
        match self.live_runtime_proxies(&config).await {
            Ok(proxies) => Ok(proxies),
            Err(error) => {
                if self.core_status().await.state == CoreState::Running {
                    Err(error)
                } else {
                    Ok(self.preview_runtime_proxies(&config).await)
                }
            }
        }
    }

    async fn live_runtime_proxies(&self, config: &AppConfig) -> ApiResult<RuntimeProxies> {
        let client = self.runtime_client(config)?;
        let (version, mode, proxies) =
            tokio::join!(client.version(), client.mode(), client.proxies());
        let proxies = proxies.map_err(runtime_error)?;
        let version = version.ok().map(|value| value.version);
        let mode = mode.unwrap_or_else(|_| config.network.mode.clone());
        let order = self.runtime_group_order();
        Ok(build_proxy_view(version, mode, proxies, &order))
    }

    async fn preview_runtime_proxies(&self, config: &AppConfig) -> RuntimeProxies {
        let mode = config.network.mode.clone();
        let rendered = self
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await;
        match rendered {
            Ok(rendered) => preview_proxy_view(&rendered.yaml, mode, &config.proxy_selections),
            Err(error) => {
                tracing::debug!(%error, "cannot build offline runtime proxy preview");
                RuntimeProxies {
                    mode,
                    ..RuntimeProxies::default()
                }
            }
        }
    }

    pub async fn runtime_version(&self) -> ApiResult<RuntimeVersion> {
        let config = self.raw_config().await;
        self.runtime_client(&config)?
            .version()
            .await
            .map_err(runtime_error)
    }

    pub async fn runtime_health(&self) -> ApiResult<RuntimeHealth> {
        let config = self.raw_config().await;
        let client = match RuntimeClient::new(&config) {
            Ok(client) => client,
            Err(error) => return Ok(unavailable_health(error)),
        };
        match client.version().await {
            Ok(version) => {
                let mode = client.mode().await.ok();
                Ok(RuntimeHealth {
                    ready: true,
                    version: Some(version.version),
                    mode,
                    error: None,
                })
            }
            Err(error) => {
                let core = self.core_status().await;
                if core.state == CoreState::Running {
                    Ok(unavailable_health(error))
                } else {
                    Ok(unavailable_core_health(&core))
                }
            }
        }
    }

    pub async fn runtime_mode(&self) -> ApiResult<RuntimeMode> {
        let config = self.raw_config().await;
        let mode = self
            .runtime_client(&config)?
            .mode()
            .await
            .map_err(runtime_error)?;
        Ok(RuntimeMode { mode })
    }

    pub async fn set_runtime_mode(&self, mode: String) -> ApiResult<RuntimeMode> {
        if !matches!(mode.as_str(), "rule" | "global" | "direct") {
            return Err(ApiError::bad_request(format!(
                "unsupported mode: {mode}; expected rule, global or direct"
            )));
        }
        let config = self.raw_config().await;
        self.runtime_client(&config)?
            .set_mode(&mode)
            .await
            .map_err(runtime_error)?;
        let mut current = self.config.write().await;
        current.network.mode = mode.clone();
        self.store
            .save(&current)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        drop(current);
        self.emit("runtime.mode", serde_json::json!({"mode": mode}));
        Ok(RuntimeMode { mode })
    }

    pub async fn runtime_connections(&self) -> ApiResult<RuntimeConnections> {
        let config = self.raw_config().await;
        let mut connections = self
            .runtime_client(&config)?
            .connections()
            .await
            .map_err(runtime_error)?;
        connections.closed = self
            .connections
            .lock()
            .await
            .observe(&connections.connections);
        Ok(connections)
    }

    pub async fn runtime_delay(
        &self,
        request: RuntimeDelayRequest,
    ) -> ApiResult<RuntimeDelayResult> {
        if request.name.trim().is_empty() {
            return Err(ApiError::bad_request("proxy name must not be empty"));
        }
        let config = self.raw_config().await;
        let client = self.runtime_client(&config)?;
        let url = request.url.as_deref().unwrap_or_default();
        let timeout = request.timeout_ms.unwrap_or(5_000);
        let result = if request.group {
            client.group_delay(&request.name, url, timeout).await
        } else {
            client.proxy_delay(&request.name, url, timeout).await
        };
        Ok(match result {
            Ok(delay) => RuntimeDelayResult {
                name: request.name,
                delay,
                error: None,
            },
            Err(error) => RuntimeDelayResult {
                name: request.name,
                delay: 0,
                error: Some(error.to_string()),
            },
        })
    }

    pub async fn runtime_providers(&self) -> ApiResult<RuntimeProviders> {
        let config = self.raw_config().await;
        self.runtime_client(&config)?
            .providers()
            .await
            .map_err(runtime_error)
    }

    pub async fn refresh_runtime_provider(
        &self,
        request: RuntimeProviderRefreshRequest,
    ) -> ApiResult<RuntimeProviders> {
        if !matches!(request.kind.as_str(), "proxy" | "rule") {
            return Err(ApiError::bad_request("provider kind must be proxy or rule"));
        }
        if request.name.trim().is_empty() {
            return Err(ApiError::bad_request("provider name must not be empty"));
        }
        let config = self.raw_config().await;
        let client = self.runtime_client(&config)?;
        client
            .refresh_provider(&request.kind, &request.name)
            .await
            .map_err(runtime_error)?;
        client.providers().await.map_err(runtime_error)
    }

    pub async fn close_runtime_connection(&self, id: &str) -> ApiResult<RuntimeCloseResult> {
        let config = self.raw_config().await;
        self.runtime_client(&config)?
            .close_connection(id)
            .await
            .map_err(runtime_error)?;
        self.emit("runtime.connection_closed", serde_json::json!({"id": id}));
        Ok(RuntimeCloseResult { closed: 1 })
    }

    pub async fn close_all_runtime_connections(&self) -> ApiResult<RuntimeCloseResult> {
        let config = self.raw_config().await;
        let client = self.runtime_client(&config)?;
        let closed = client
            .connections()
            .await
            .map(|snapshot| snapshot.connections.len())
            .unwrap_or(0);
        client
            .close_all_connections()
            .await
            .map_err(runtime_error)?;
        self.emit(
            "runtime.connections_closed",
            serde_json::json!({"closed": closed}),
        );
        Ok(RuntimeCloseResult { closed })
    }

    pub async fn select_runtime_proxy(
        &self,
        request: RuntimeSelectRequest,
    ) -> ApiResult<RuntimeSelectionResult> {
        if request.group.trim().is_empty() || request.name.trim().is_empty() {
            return Err(ApiError::bad_request("group and name must not be empty"));
        }
        let config = self.raw_config().await;
        let client = self.runtime_client(&config)?;
        let before = client.proxies().await.map_err(runtime_error)?;
        let group = before
            .get(&request.group)
            .ok_or_else(|| ApiError::not_found(format!("proxy group {}", request.group)))?;
        if !group.kind.eq_ignore_ascii_case("selector") {
            return Err(ApiError::bad_request(format!(
                "{} is not a Selector group",
                request.group
            )));
        }
        if !group.all.iter().any(|member| member == &request.name) {
            return Err(ApiError::bad_request(format!(
                "{} is not a member of {}",
                request.name, request.group
            )));
        }
        let previous = group.now.clone().filter(|name| name != &request.name);
        client
            .select_proxy(&request.group, &request.name)
            .await
            .map_err(runtime_error)?;
        let persisted = self
            .persist_proxy_selection(&request.group, Some(&request.name))
            .await?;

        let mut followed_group = None;
        if config.core.auto_switch_selector_group && config.network.mode == "rule" {
            followed_group = self.follow_parent_selector(&client, &request.group).await?;
        }

        let mut closed_connections = 0;
        if config.core.auto_close_connection {
            let mut stale = Vec::new();
            stale.extend(previous);
            if let Some(group) = &followed_group {
                stale.push(group.clone());
            }
            if !stale.is_empty() {
                closed_connections = close_stale_connections(&client, &stale).await;
            }
        }
        self.emit(
            "runtime.proxy_selected",
            serde_json::json!({
                "group": request.group,
                "name": request.name,
                "followed_group": followed_group,
                "closed_connections": closed_connections
            }),
        );
        Ok(RuntimeSelectionResult {
            group: request.group,
            name: request.name,
            followed_group,
            closed_connections,
            persisted,
        })
    }

    pub(crate) async fn replay_proxy_selections(&self) {
        let config = self.raw_config().await;
        if config.proxy_selections.is_empty() {
            return;
        }
        let Ok(client) = self.runtime_client(&config) else {
            return;
        };
        let mut proxies = None;
        for _ in 0..30 {
            match client.proxies().await {
                Ok(snapshot) => {
                    proxies = Some(snapshot);
                    break;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            }
        }
        let Some(proxies) = proxies else {
            tracing::warn!(
                "runtime controller did not become ready; proxy selections were not replayed"
            );
            return;
        };
        for (group, name) in &config.proxy_selections {
            let Some(node) = proxies.get(group) else {
                tracing::warn!(%group, "saved proxy group is missing from the running core");
                continue;
            };
            if !node.all.iter().any(|member| member == name) {
                tracing::warn!(%group, %name, "saved proxy choice is no longer a group member");
                continue;
            }
            if node.now.as_deref() == Some(name.as_str()) {
                continue;
            }
            if let Err(error) = client.select_proxy(group, name).await {
                tracing::warn!(%group, %name, %error, "failed to replay proxy selection");
            }
        }
    }

    async fn persist_proxy_selection(&self, group: &str, name: Option<&str>) -> ApiResult<bool> {
        let mut config = self.config.write().await;
        let changed = match name {
            Some(name) => {
                config
                    .proxy_selections
                    .insert(group.to_string(), name.to_string())
                    != Some(name.to_string())
            }
            None => config.proxy_selections.remove(group).is_some(),
        };
        if !changed {
            return Ok(true);
        }
        match self.store.save(&config) {
            Ok(()) => Ok(true),
            Err(error) => {
                tracing::warn!(%group, %error, "proxy selection persisted only in memory");
                Ok(false)
            }
        }
    }

    async fn follow_parent_selector(
        &self,
        client: &RuntimeClient,
        group_name: &str,
    ) -> ApiResult<Option<String>> {
        let order = self.runtime_group_order();
        let proxies = match client.proxies().await {
            Ok(proxies) => proxies,
            Err(error) => {
                tracing::warn!(%error, "cannot read runtime groups for selector follow");
                return Ok(None);
            }
        };
        let Some(parent) = parent_selector(&proxies, &order, group_name) else {
            return Ok(None);
        };
        let rules = match client.rules().await {
            Ok(rules) => rules,
            Err(error) => {
                tracing::warn!(%error, "cannot read runtime rules for selector follow");
                return Ok(None);
            }
        };
        if rules_reach(&proxies, &rules, group_name) {
            return Ok(None);
        }
        if let Err(error) = client.select_proxy(&parent, group_name).await {
            tracing::warn!(%parent, %group_name, %error, "failed to follow parent selector");
            return Ok(None);
        }
        let _ = self
            .persist_proxy_selection(&parent, Some(group_name))
            .await?;
        Ok(Some(parent))
    }

    fn runtime_group_order(&self) -> Vec<String> {
        let Ok(content) = std::fs::read_to_string(&self.paths.runtime_config) else {
            return Vec::new();
        };
        let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&content) else {
            return Vec::new();
        };
        value
            .get("proxy-groups")
            .and_then(|groups| groups.as_sequence())
            .map(|groups| {
                groups
                    .iter()
                    .filter_map(|group| group.get("name")?.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn parent_selector(
    proxies: &BTreeMap<String, RuntimeProxyNode>,
    order: &[String],
    group_name: &str,
) -> Option<String> {
    let mut names: Vec<&String> = order.iter().collect();
    for name in proxies.keys() {
        if !order.iter().any(|candidate| candidate == name) {
            names.push(name);
        }
    }
    names.into_iter().find_map(|name| {
        if name == "GLOBAL" || name == group_name {
            return None;
        }
        let candidate = proxies.get(name)?;
        (candidate.kind.eq_ignore_ascii_case("selector")
            && candidate.all.iter().any(|member| member == group_name))
        .then(|| name.clone())
    })
}

fn rules_reach(
    proxies: &BTreeMap<String, RuntimeProxyNode>,
    rules: &[RuntimeRule],
    group_name: &str,
) -> bool {
    for rule in rules {
        let mut current = rule.proxy.as_str();
        let mut seen = BTreeSet::new();
        loop {
            if current == group_name {
                return true;
            }
            if !seen.insert(current.to_string()) {
                break;
            }
            let Some(node) = proxies.get(current) else {
                break;
            };
            let Some(next) = node.now.as_deref() else {
                break;
            };
            current = next;
        }
    }
    false
}

async fn close_stale_connections(client: &RuntimeClient, stale: &[String]) -> usize {
    let Ok(snapshot) = client.connections().await else {
        return 0;
    };
    let mut closed = 0;
    for connection in snapshot.connections {
        if connection
            .chains
            .iter()
            .any(|chain| stale.iter().any(|name| name == chain))
            && client.close_connection(&connection.id).await.is_ok()
        {
            closed += 1;
        }
    }
    closed
}

fn unavailable_health(error: RuntimeError) -> RuntimeHealth {
    RuntimeHealth {
        ready: false,
        version: None,
        mode: None,
        error: Some(error.to_string()),
    }
}

fn unavailable_core_health(status: &CoreStatus) -> RuntimeHealth {
    let error = match status.state {
        CoreState::Stopped => "mihomo core is stopped; start it in Settings".to_string(),
        CoreState::Starting => "mihomo core is starting".to_string(),
        CoreState::Stopping => "mihomo core is stopping".to_string(),
        CoreState::Failed => status
            .last_error
            .as_deref()
            .map(|error| format!("mihomo core failed: {error}"))
            .unwrap_or_else(|| "mihomo core failed".to_string()),
        CoreState::Running => "mihomo core is running".to_string(),
    };
    RuntimeHealth {
        ready: false,
        version: None,
        mode: None,
        error: Some(error),
    }
}

fn preview_proxy_view(
    yaml: &str,
    mode: String,
    selections: &BTreeMap<String, String>,
) -> RuntimeProxies {
    let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) else {
        return RuntimeProxies {
            mode,
            ..RuntimeProxies::default()
        };
    };
    let mut nodes = BTreeMap::new();
    for (name, kind) in [("DIRECT", "Direct"), ("REJECT", "Reject")] {
        nodes.insert(
            name.to_string(),
            RuntimeProxyNode {
                name: name.to_string(),
                kind: kind.to_string(),
                ..RuntimeProxyNode::default()
            },
        );
    }
    if let Some(proxies) = value.get("proxies").and_then(|value| value.as_sequence()) {
        for proxy in proxies {
            let Some(name) = proxy.get("name").and_then(|value| value.as_str()) else {
                continue;
            };
            nodes.insert(
                name.to_string(),
                RuntimeProxyNode {
                    name: name.to_string(),
                    kind: yaml_string(proxy, "type"),
                    hidden: yaml_bool(proxy, "hidden"),
                    test_url: yaml_optional_string(proxy, "url"),
                    udp: yaml_bool(proxy, "udp"),
                    xudp: yaml_bool(proxy, "xudp"),
                    tfo: yaml_bool(proxy, "tfo"),
                    icon: yaml_optional_string(proxy, "icon"),
                    ..RuntimeProxyNode::default()
                },
            );
        }
    }

    let mut group_order = Vec::new();
    if let Some(groups) = value
        .get("proxy-groups")
        .and_then(|value| value.as_sequence())
    {
        for group in groups {
            let Some(name) = group.get("name").and_then(|value| value.as_str()) else {
                continue;
            };
            let members = group
                .get("proxies")
                .and_then(|value| value.as_sequence())
                .map(|members| {
                    members
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let now = selections
                .get(name)
                .filter(|selected| members.iter().any(|member| member == *selected))
                .cloned()
                .or_else(|| members.first().cloned());
            nodes.insert(
                name.to_string(),
                RuntimeProxyNode {
                    name: name.to_string(),
                    kind: yaml_string(group, "type"),
                    now,
                    all: members,
                    hidden: yaml_bool(group, "hidden"),
                    ..RuntimeProxyNode::default()
                },
            );
            group_order.push(name.to_string());
        }
    }

    build_proxy_view(None, mode, nodes, &group_order)
}

fn yaml_string(value: &serde_yaml_ng::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string()
}

fn yaml_optional_string(value: &serde_yaml_ng::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

fn yaml_bool(value: &serde_yaml_ng::Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

fn runtime_error(error: RuntimeError) -> ApiError {
    match error {
        RuntimeError::Disabled | RuntimeError::Unsupported => {
            ApiError::new(ErrorCode::Unavailable, error.to_string())
        }
        RuntimeError::Protocol(message) => ApiError::new(ErrorCode::Core, message),
        RuntimeError::Http { status, body } => ApiError::new(
            ErrorCode::Core,
            format!("mihomo returned HTTP {status}: {}", body.trim()),
        ),
        other => ApiError::new(ErrorCode::Core, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use relaydeck_config::Paths;

    fn node(name: &str, kind: &str, now: Option<&str>, all: &[&str]) -> RuntimeProxyNode {
        RuntimeProxyNode {
            name: name.into(),
            kind: kind.into(),
            now: now.map(str::to_string),
            all: all.iter().map(|value| value.to_string()).collect(),
            ..RuntimeProxyNode::default()
        }
    }

    #[test]
    fn parent_selector_skips_global_and_follows_runtime_order() {
        let proxies = BTreeMap::from([
            (
                "GLOBAL".into(),
                node("GLOBAL", "Selector", Some("Auto"), &["Auto"]),
            ),
            (
                "Auto".into(),
                node("Auto", "URLTest", Some("Node"), &["Node"]),
            ),
            (
                "Proxy".into(),
                node("Proxy", "Selector", Some("Auto"), &["Auto", "Node"]),
            ),
            ("Node".into(), node("Node", "Shadowsocks", None, &[])),
        ]);
        let order = ["GLOBAL".into(), "Proxy".into(), "Auto".into()];
        assert_eq!(
            parent_selector(&proxies, &order, "Auto").as_deref(),
            Some("Proxy")
        );
    }

    #[test]
    fn rules_reach_follows_selector_chain() {
        let proxies = BTreeMap::from([
            (
                "Proxy".into(),
                node("Proxy", "Selector", Some("Auto"), &["Auto"]),
            ),
            (
                "Auto".into(),
                node("Auto", "URLTest", Some("Node"), &["Node"]),
            ),
            (
                "Spare".into(),
                node("Spare", "Selector", Some("Node"), &["Node"]),
            ),
            ("Node".into(), node("Node", "Shadowsocks", None, &[])),
        ]);
        let rules = vec![
            RuntimeRule {
                kind: "Match".into(),
                payload: String::new(),
                proxy: "DIRECT".into(),
            },
            RuntimeRule {
                kind: "Match".into(),
                payload: String::new(),
                proxy: "Proxy".into(),
            },
        ];
        assert!(rules_reach(&proxies, &rules, "Auto"));
        assert!(!rules_reach(&proxies, &rules, "Spare"));
    }

    #[test]
    fn preview_proxy_view_reads_groups_and_saved_selection() {
        let yaml = r#"
proxies:
  - name: node-a
    type: ss
    server: a.example.com
    port: 443
  - name: node-b
    type: trojan
    server: b.example.com
    port: 443
proxy-groups:
  - name: Proxy
    type: select
    proxies:
      - node-a
      - node-b
  - name: Auto
    type: url-test
    proxies:
      - node-a
      - node-b
    url: https://www.gstatic.com/generate_204
"#;
        let selections = BTreeMap::from([("Proxy".to_string(), "node-b".to_string())]);
        let view = preview_proxy_view(yaml, "rule".to_string(), &selections);

        assert_eq!(view.mode, "rule");
        assert_eq!(view.groups.len(), 2);
        assert_eq!(view.groups[0].name, "Proxy");
        assert_eq!(view.groups[0].now.as_deref(), Some("node-b"));
        assert_eq!(view.groups[1].name, "Auto");
        assert_eq!(view.groups[1].now.as_deref(), Some("node-a"));
        assert!(view.nodes.contains_key("node-a"));
        assert!(view.nodes.contains_key("node-b"));
        assert!(view.nodes.contains_key("DIRECT"));
    }

    #[test]
    fn unavailable_health_explains_unsupported_core() {
        let health = unavailable_health(RuntimeError::Unsupported);
        assert!(!health.ready);
        assert!(
            health
                .error
                .as_deref()
                .is_some_and(|error| error.contains("core.kind=mihomo"))
        );
    }

    #[tokio::test]
    async fn health_reports_stopped_core_instead_of_a_controller_connection_error() {
        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");

        let health = daemon.runtime_health().await.expect("runtime health");
        assert!(!health.ready);
        assert!(
            health
                .error
                .as_deref()
                .is_some_and(|error| error.contains("core is stopped"))
        );
    }
}
