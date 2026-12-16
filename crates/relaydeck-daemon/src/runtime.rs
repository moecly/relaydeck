use std::collections::{BTreeMap, BTreeSet};

use relaydeck_protocol::{
    ApiError, ApiResult, AppConfig, CoreKind, CoreState, CoreStatus, ErrorCode, RenderRequest,
    RuntimeCloseResult, RuntimeConnections, RuntimeDelayNode, RuntimeDelayRequest,
    RuntimeDelayResult, RuntimeHealth, RuntimeIpInfo, RuntimeMode, RuntimeProviderRefreshRequest,
    RuntimeProviders, RuntimeProxies, RuntimeProxyNode, RuntimeRule, RuntimeRules,
    RuntimeSelectRequest, RuntimeSelectionResult, RuntimeVersion,
};
use relaydeck_runtime::{DEFAULT_DELAY_TIMEOUT_MS, RuntimeClient, RuntimeError, build_proxy_view};

use crate::Daemon;

const MAX_GROUP_DELAY_CONCURRENCY: usize = 10;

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

    pub async fn runtime_rules(&self) -> ApiResult<RuntimeRules> {
        let config = self.raw_config().await;
        let rules = self
            .runtime_client(&config)?
            .rules()
            .await
            .map_err(runtime_error)?;
        Ok(RuntimeRules { rules })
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

    pub async fn runtime_ip_info(&self) -> ApiResult<RuntimeIpInfo> {
        let config = self.raw_config().await;
        let direct = crate::ip_info::direct_enabled();
        if !direct {
            let health = self.runtime_health().await?;
            if !health.ready {
                return Err(ApiError::unavailable(
                    "core is not running; start the core to query the exit IP",
                ));
            }
        }
        crate::ip_info::lookup(&config, direct).await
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
        self.ensure_core_for_runtime("changing mode").await?;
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
        self.runtime_delay_inner(request, None).await
    }

    pub async fn runtime_delay_stream(
        &self,
        request: RuntimeDelayRequest,
        progress: tokio::sync::mpsc::Sender<RuntimeDelayNode>,
    ) -> ApiResult<RuntimeDelayResult> {
        self.runtime_delay_inner(request, Some(progress)).await
    }

    async fn runtime_delay_inner(
        &self,
        request: RuntimeDelayRequest,
        progress: Option<tokio::sync::mpsc::Sender<RuntimeDelayNode>>,
    ) -> ApiResult<RuntimeDelayResult> {
        if request.name.trim().is_empty() {
            return Err(ApiError::bad_request("proxy name must not be empty"));
        }
        self.ensure_core_for_runtime("testing delay").await?;
        let config = self.raw_config().await;
        let client = self.runtime_client(&config)?;
        let url = request.url.as_deref().unwrap_or_default();
        let timeout = request.timeout_ms.unwrap_or(DEFAULT_DELAY_TIMEOUT_MS);
        if request.group {
            return Ok(measure_group_delay_with_progress(
                &client,
                &request.name,
                url,
                timeout,
                progress,
            )
            .await);
        }
        let result = proxy_delay_with_retry(&client, &request.name, url, timeout).await;
        let node_result = match result {
            Ok(delay) => RuntimeDelayResult {
                name: request.name.clone(),
                delay,
                error: None,
                results: Vec::new(),
            },
            Err(error) => RuntimeDelayResult {
                name: request.name.clone(),
                delay: 0,
                error: Some(delay_error_message(&error)),
                results: Vec::new(),
            },
        };
        if let Some(sender) = progress {
            let _ = sender
                .send(RuntimeDelayNode {
                    name: node_result.name.clone(),
                    delay: node_result.delay,
                    error: node_result.error.clone(),
                })
                .await;
        }
        Ok(node_result)
    }

    async fn ensure_core_for_runtime(&self, action: &str) -> ApiResult<()> {
        let config = self.raw_config().await;
        if config.core.kind != CoreKind::Mihomo || !config.core.auto_start {
            return Ok(());
        }
        let client = self.runtime_client(&config)?;
        if matches!(
            client.version().await,
            Ok(_) | Err(RuntimeError::Http { .. })
        ) {
            return Ok(());
        }
        let status = self.core_status().await;
        match status.state {
            CoreState::Running => return Ok(()),
            CoreState::Stopping => {
                return Err(ApiError::new(
                    ErrorCode::Core,
                    "mihomo core is stopping; retry after it settles",
                ));
            }
            CoreState::Starting => {
                for _ in 0..100 {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    match self.core_status().await.state {
                        CoreState::Running => return Ok(()),
                        CoreState::Starting => continue,
                        CoreState::Stopped | CoreState::Failed => break,
                        CoreState::Stopping => {
                            return Err(ApiError::new(
                                ErrorCode::Core,
                                "mihomo core is stopping; retry after it settles",
                            ));
                        }
                    }
                }
            }
            CoreState::Stopped | CoreState::Failed => {}
        }
        if config.selected_profile().is_none() {
            return Err(ApiError::bad_request(format!(
                "select a profile before {action}"
            )));
        }
        self.start_core().await.map(|_| ())?;
        let _ = self.wait_for_controller_ready().await;
        Ok(())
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
        self.ensure_core_for_runtime("selecting a proxy").await?;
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

#[cfg(test)]
async fn measure_group_delay(
    client: &RuntimeClient,
    name: &str,
    url: &str,
    timeout_ms: u64,
) -> RuntimeDelayResult {
    measure_group_delay_with_progress(client, name, url, timeout_ms, None).await
}

async fn measure_group_delay_with_progress(
    client: &RuntimeClient,
    name: &str,
    url: &str,
    timeout_ms: u64,
    progress: Option<tokio::sync::mpsc::Sender<RuntimeDelayNode>>,
) -> RuntimeDelayResult {
    let proxies = match client.proxies().await {
        Ok(proxies) => proxies,
        Err(error) => return group_delay_error(name, delay_error_message(&error)),
    };
    let Some(group) = proxies.get(name) else {
        return group_delay_error(name, format!("proxy group {name} not found"));
    };
    if !group.is_group() {
        return group_delay_error(name, format!("{name} is not a proxy group"));
    }
    let mut seen = BTreeSet::new();
    let members = group
        .all
        .iter()
        .filter(|member| !member.trim().is_empty())
        .filter(|member| seen.insert((*member).clone()))
        .cloned()
        .collect::<Vec<_>>();
    if members.is_empty() {
        return group_delay_error(name, format!("proxy group {name} has no members"));
    }
    let results = match measure_group_members(client, &members, url, timeout_ms, progress).await {
        Ok(results) => results,
        Err(error) => return group_delay_error(name, error),
    };
    let mut total = 0u64;
    let mut succeeded = 0u64;
    for item in &results {
        if item.error.is_none() && item.delay > 0 {
            total = total.saturating_add(item.delay);
            succeeded += 1;
        }
    }
    if succeeded == 0 {
        return RuntimeDelayResult {
            name: name.to_string(),
            delay: 0,
            error: Some(format!("all {} proxies failed", results.len())),
            results,
        };
    }
    RuntimeDelayResult {
        name: name.to_string(),
        delay: total / succeeded,
        error: None,
        results,
    }
}

fn group_delay_error(name: &str, error: impl Into<String>) -> RuntimeDelayResult {
    RuntimeDelayResult {
        name: name.to_string(),
        delay: 0,
        error: Some(error.into()),
        results: Vec::new(),
    }
}

async fn measure_group_members(
    client: &RuntimeClient,
    members: &[String],
    url: &str,
    timeout_ms: u64,
    progress: Option<tokio::sync::mpsc::Sender<RuntimeDelayNode>>,
) -> std::result::Result<Vec<RuntimeDelayNode>, String> {
    let mut results = vec![RuntimeDelayNode::default(); members.len()];
    let mut tasks = tokio::task::JoinSet::new();
    let mut next = 0usize;
    let mut completed = 0usize;
    while completed < members.len() {
        while next < members.len() && tasks.len() < MAX_GROUP_DELAY_CONCURRENCY {
            let index = next;
            let member = members[index].clone();
            let client = client.clone();
            let url = url.to_string();
            next += 1;
            tasks.spawn(async move {
                let outcome = proxy_delay_with_retry(&client, &member, &url, timeout_ms).await;
                (index, member, outcome)
            });
        }
        let Some(joined) = tasks.join_next().await else {
            break;
        };
        match joined {
            Ok((index, member, Ok(delay))) => {
                let node_result = RuntimeDelayNode {
                    name: member,
                    delay,
                    error: None,
                };
                if let Some(sender) = &progress {
                    let _ = sender.send(node_result.clone()).await;
                }
                results[index] = node_result;
                completed += 1;
            }
            Ok((index, member, Err(error))) => {
                let node_result = RuntimeDelayNode {
                    name: member,
                    delay: 0,
                    error: Some(delay_error_message(&error)),
                };
                if let Some(sender) = &progress {
                    let _ = sender.send(node_result.clone()).await;
                }
                results[index] = node_result;
                completed += 1;
            }
            Err(error) => {
                tasks.abort_all();
                return Err(format!("delay task failed: {error}"));
            }
        }
    }
    if completed != members.len() {
        return Err("group delay did not complete all members".into());
    }
    Ok(results)
}

async fn proxy_delay_with_retry(
    client: &RuntimeClient,
    name: &str,
    url: &str,
    timeout_ms: u64,
) -> std::result::Result<u64, RuntimeError> {
    match client.proxy_delay(name, url, timeout_ms).await {
        Err(error) if is_delay_timeout(&error) => client.proxy_delay(name, url, timeout_ms).await,
        result => result,
    }
}

fn is_delay_timeout(error: &RuntimeError) -> bool {
    match error {
        RuntimeError::Request(error) => {
            error.is_timeout() || is_timeout_message(&error.to_string())
        }
        RuntimeError::Http { status, body } => *status == 504 || is_timeout_message(body),
        other => is_timeout_message(&other.to_string()),
    }
}

fn is_timeout_message(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("timeout") || message.contains("timed out")
}

fn delay_error_message(error: &RuntimeError) -> String {
    if is_delay_timeout(error) {
        "delay test timed out".to_string()
    } else {
        error.to_string()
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
                    kind: normalize_group_kind(&yaml_string(group, "type")),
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

fn normalize_group_kind(kind: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "select" | "selector" => "Selector".to_string(),
        "url-test" | "urltest" => "URLTest".to_string(),
        "fallback" => "Fallback".to_string(),
        "load-balance" | "loadbalance" => "LoadBalance".to_string(),
        "relay" => "Relay".to_string(),
        _ => kind.to_string(),
    }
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
    use axum::extract::{Path, Query, State};
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::{Json, Router};
    use relaydeck_config::Paths;
    use relaydeck_protocol::CoreConfig;
    use relaydeck_runtime::DEFAULT_DELAY_URL;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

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
        assert_eq!(view.groups[0].kind, "Selector");
        assert_eq!(view.groups[0].now.as_deref(), Some("node-b"));
        assert_eq!(view.groups[1].name, "Auto");
        assert_eq!(view.groups[1].kind, "URLTest");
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

    #[derive(Default)]
    struct DelayFixture {
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        attempts: std::sync::Mutex<HashMap<String, usize>>,
    }

    async fn delay_fixture_proxies(
        State(_state): State<Arc<DelayFixture>>,
    ) -> Json<serde_json::Value> {
        let live = (0..10)
            .map(|index| format!("node-{index}"))
            .collect::<Vec<_>>();
        let mut all = live.clone();
        all.extend([
            "dead-0".to_string(),
            "dead-1".to_string(),
            "Nested".to_string(),
        ]);
        all.push("node-0".to_string());
        let mut proxies = serde_json::Map::new();
        proxies.insert(
            "Auto".into(),
            serde_json::json!({"type": "Selector", "all": all, "now": "node-0"}),
        );
        proxies.insert(
            "DeadGroup".into(),
            serde_json::json!({
                "type": "Selector",
                "all": ["dead-0", "dead-1"],
                "now": "dead-0"
            }),
        );
        proxies.insert(
            "Nested".into(),
            serde_json::json!({
                "type": "Selector",
                "all": ["node-0", "node-1"],
                "now": "node-0"
            }),
        );
        for name in live
            .into_iter()
            .chain(["dead-0".to_string(), "dead-1".to_string()])
        {
            proxies.insert(
                name.clone(),
                serde_json::json!({"type": "Shadowsocks", "name": name, "history": []}),
            );
        }
        Json(serde_json::json!({"proxies": proxies}))
    }

    async fn delay_fixture_proxy_delay(
        State(state): State<Arc<DelayFixture>>,
        Path(name): Path<String>,
        Query(params): Query<HashMap<String, String>>,
    ) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
        if params.get("url").map(String::as_str) != Some(DEFAULT_DELAY_URL) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"message": "unexpected url"})),
            ));
        }
        if params.get("timeout").map(String::as_str) != Some("10000") {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"message": "unexpected timeout"})),
            ));
        }
        {
            let mut attempts = state.attempts.lock().expect("attempts lock");
            *attempts.entry(name.clone()).or_default() += 1;
        }
        if !(name.starts_with("node-")
            || name.starts_with("dead-")
            || matches!(name.as_str(), "Auto" | "DeadGroup" | "Nested"))
        {
            return Err((
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"message": "resource not found"})),
            ));
        }
        let in_flight = state.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        state.max_in_flight.fetch_max(in_flight, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        state.in_flight.fetch_sub(1, Ordering::SeqCst);
        if name.starts_with("dead-") {
            return Err((
                StatusCode::GATEWAY_TIMEOUT,
                Json(serde_json::json!({"message": "get delay: all proxies timeout"})),
            ));
        }
        Ok(Json(serde_json::json!({"delay": 100})))
    }

    fn attempts_for(state: &DelayFixture, name: &str) -> usize {
        state
            .attempts
            .lock()
            .expect("attempts lock")
            .get(name)
            .copied()
            .unwrap_or(0)
    }

    async fn delay_fixture_listener() -> Option<TcpListener> {
        match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => Some(listener),
            Err(error) => {
                eprintln!("skipping loopback fixture: {error}");
                None
            }
        }
    }

    fn delay_client(port: u16) -> RuntimeClient {
        RuntimeClient::new(&AppConfig {
            core: CoreConfig {
                api_host: "127.0.0.1".into(),
                api_port: port,
                api_secret: String::new(),
                ..CoreConfig::default()
            },
            ..AppConfig::default()
        })
        .expect("runtime client")
    }

    async fn rules_fixture() -> Json<serde_json::Value> {
        Json(serde_json::json!({
            "rules": [
                {"type": "DomainSuffix", "payload": "example.org", "proxy": "Proxy"},
                {"type": "Match", "payload": "", "proxy": "DIRECT"}
            ]
        }))
    }

    #[tokio::test]
    async fn runtime_rules_reads_effective_mihomo_rules() {
        let Some(listener) = delay_fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let app = Router::new().route("/rules", get(rules_fixture));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.auto_start = false;
        config.core.api_host = "127.0.0.1".into();
        config.core.api_port = port;
        config.core.api_secret = String::new();
        daemon.update_config(config).await.expect("update config");

        let result = daemon.runtime_rules().await.expect("runtime rules");
        assert_eq!(result.rules.len(), 2);
        assert_eq!(result.rules[0].kind, "DomainSuffix");
        assert_eq!(result.rules[0].payload, "example.org");
        assert_eq!(result.rules[0].proxy, "Proxy");
        assert_eq!(result.rules[1].kind, "Match");
        assert_eq!(result.rules[1].payload, "");
        assert_eq!(result.rules[1].proxy, "DIRECT");

        server.abort();
    }

    #[tokio::test]
    async fn runtime_rules_rejects_fake_core_without_fabricating_rules() {
        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        daemon.update_config(config).await.expect("update config");

        let error = daemon
            .runtime_rules()
            .await
            .expect_err("fake core has no runtime rules");
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert!(error.message.contains("core.kind=mihomo"));
    }

    #[test]
    fn delay_timeout_classification_only_retries_timeouts() {
        assert!(is_delay_timeout(&RuntimeError::Http {
            status: 504,
            body: String::new()
        }));
        assert!(is_delay_timeout(&RuntimeError::Http {
            status: 500,
            body: "request timeout".into()
        }));
        assert!(is_delay_timeout(&RuntimeError::Http {
            status: 500,
            body: "request timed out".into()
        }));
        assert!(!is_delay_timeout(&RuntimeError::Http {
            status: 404,
            body: "not found".into()
        }));
        assert_eq!(
            delay_error_message(&RuntimeError::Http {
                status: 504,
                body: "get delay: all proxies timeout".into()
            }),
            "delay test timed out"
        );
        assert_eq!(
            delay_error_message(&RuntimeError::Http {
                status: 404,
                body: "not found".into()
            }),
            "mihomo returned HTTP 404: not found"
        );
    }

    #[tokio::test]
    async fn group_delay_tests_members_individually_with_bounded_concurrency() {
        let Some(listener) = delay_fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(DelayFixture::default());
        let app = Router::new()
            .route("/proxies", get(delay_fixture_proxies))
            .route("/proxies/{name}/delay", get(delay_fixture_proxy_delay))
            .with_state(state.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        let client = delay_client(port);

        let result = measure_group_delay(&client, "Auto", "", DEFAULT_DELAY_TIMEOUT_MS).await;
        assert_eq!(result.name, "Auto");
        assert_eq!(result.delay, 100);
        assert_eq!(result.error, None);
        assert_eq!(result.results.len(), 13);
        assert_eq!(
            result
                .results
                .iter()
                .filter(|item| item.error.is_none() && item.delay == 100)
                .count(),
            11
        );
        let failed = result
            .results
            .iter()
            .filter(|item| item.error.is_some())
            .collect::<Vec<_>>();
        assert_eq!(failed.len(), 2);
        assert!(failed.iter().all(|item| {
            item.name.starts_with("dead-") && item.error.as_deref() == Some("delay test timed out")
        }));
        assert_eq!(result.results[0].name, "node-0");
        assert_eq!(result.results[10].name, "dead-0");
        assert_eq!(result.results[11].name, "dead-1");
        assert_eq!(result.results[12].name, "Nested");
        assert_eq!(result.results[12].delay, 100);
        assert_eq!(result.results[12].error, None);
        assert_eq!(attempts_for(&state, "node-0"), 1);
        assert_eq!(attempts_for(&state, "node-1"), 1);
        assert_eq!(attempts_for(&state, "Nested"), 1);
        assert_eq!(attempts_for(&state, "dead-0"), 2);
        assert_eq!(attempts_for(&state, "dead-1"), 2);
        let max = state.max_in_flight.load(Ordering::SeqCst);
        assert!(max <= MAX_GROUP_DELAY_CONCURRENCY, "max concurrency {max}");
        assert!(max >= 2, "requests were not concurrent: {max}");

        let all_failed =
            measure_group_delay(&client, "DeadGroup", "", DEFAULT_DELAY_TIMEOUT_MS).await;
        assert_eq!(all_failed.delay, 0);
        assert_eq!(all_failed.error.as_deref(), Some("all 2 proxies failed"));
        assert_eq!(all_failed.results.len(), 2);
        assert!(
            all_failed
                .results
                .iter()
                .all(|item| item.error.as_deref() == Some("delay test timed out"))
        );
        assert_eq!(attempts_for(&state, "dead-0"), 4);
        assert_eq!(attempts_for(&state, "dead-1"), 4);

        let missing = measure_group_delay(&client, "Missing", "", DEFAULT_DELAY_TIMEOUT_MS).await;
        assert!(
            missing
                .error
                .as_deref()
                .is_some_and(|error| error.contains("not found"))
        );
        let not_group = measure_group_delay(&client, "node-0", "", DEFAULT_DELAY_TIMEOUT_MS).await;
        assert!(
            not_group
                .error
                .as_deref()
                .is_some_and(|error| error.contains("not a proxy group"))
        );

        server.abort();
    }

    #[tokio::test]
    async fn runtime_delay_retries_timeouts_but_not_missing_proxies() {
        let Some(listener) = delay_fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(DelayFixture::default());
        let app = Router::new()
            .route("/proxies", get(delay_fixture_proxies))
            .route("/proxies/{name}/delay", get(delay_fixture_proxy_delay))
            .with_state(state.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.auto_start = false;
        config.core.api_host = "127.0.0.1".into();
        config.core.api_port = port;
        config.core.api_secret = String::new();
        daemon.update_config(config).await.expect("update config");

        let timeout = daemon
            .runtime_delay(RuntimeDelayRequest {
                name: "dead-0".into(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("timeout delay");
        assert_eq!(timeout.delay, 0);
        assert_eq!(timeout.error.as_deref(), Some("delay test timed out"));
        assert_eq!(attempts_for(&state, "dead-0"), 2);

        let ok = daemon
            .runtime_delay(RuntimeDelayRequest {
                name: "node-0".into(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("successful delay");
        assert_eq!(ok.delay, 100);
        assert_eq!(ok.error, None);
        assert_eq!(attempts_for(&state, "node-0"), 1);

        let missing = daemon
            .runtime_delay(RuntimeDelayRequest {
                name: "missing".into(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("missing proxy delay");
        assert_eq!(missing.delay, 0);
        assert!(
            missing
                .error
                .as_deref()
                .is_some_and(|error| error.contains("HTTP 404"))
        );
        assert_eq!(attempts_for(&state, "missing"), 1);

        server.abort();
    }

    #[tokio::test]
    async fn runtime_delay_stream_emits_progress_and_final_result() {
        let Some(listener) = delay_fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(DelayFixture::default());
        let app = Router::new()
            .route("/proxies", get(delay_fixture_proxies))
            .route("/proxies/{name}/delay", get(delay_fixture_proxy_delay))
            .with_state(state.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.auto_start = false;
        config.core.api_host = "127.0.0.1".into();
        config.core.api_port = port;
        config.core.api_secret = String::new();
        daemon.update_config(config).await.expect("update config");

        let (sender, mut receiver) = tokio::sync::mpsc::channel(32);
        let result = daemon
            .runtime_delay_stream(
                RuntimeDelayRequest {
                    name: "Auto".into(),
                    group: true,
                    url: None,
                    timeout_ms: None,
                },
                sender,
            )
            .await
            .expect("stream group delay");
        let mut progress = Vec::new();
        while let Some(node) = receiver.recv().await {
            progress.push(node);
        }
        assert_eq!(progress.len(), 13);
        let mut sorted_progress = progress;
        sorted_progress.sort_by(|left, right| left.name.cmp(&right.name));
        let mut sorted_results = result.results.clone();
        sorted_results.sort_by(|left, right| left.name.cmp(&right.name));
        assert_eq!(sorted_progress, sorted_results);
        assert_eq!(result.delay, 100);
        assert_eq!(result.error, None);

        let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
        let single = daemon
            .runtime_delay_stream(
                RuntimeDelayRequest {
                    name: "node-0".into(),
                    group: false,
                    url: None,
                    timeout_ms: None,
                },
                sender,
            )
            .await
            .expect("stream single delay");
        assert_eq!(
            receiver.recv().await,
            Some(RuntimeDelayNode {
                name: "node-0".into(),
                delay: 100,
                error: None,
            })
        );
        assert_eq!(single.delay, 100);
        assert_eq!(single.error, None);

        server.abort();
    }

    #[tokio::test]
    async fn runtime_delay_uses_reachable_controller_before_spawning_core() {
        let Some(listener) = delay_fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(DelayFixture::default());
        let app = Router::new()
            .route("/proxies", get(delay_fixture_proxies))
            .route("/proxies/{name}/delay", get(delay_fixture_proxy_delay))
            .with_state(state);
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.auto_start = true;
        config.core.api_host = "127.0.0.1".into();
        config.core.api_port = port;
        config.core.api_secret = String::new();
        daemon.update_config(config).await.expect("update config");

        let result = daemon
            .runtime_delay(RuntimeDelayRequest {
                name: "node-0".into(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("runtime delay");
        assert_eq!(result.delay, 100);
        assert_eq!(result.error, None);
        assert_ne!(daemon.core_status().await.state, CoreState::Running);

        server.abort();
    }

    #[tokio::test]
    async fn runtime_delay_wires_defaults_without_starting_core_when_disabled() {
        let Some(listener) = delay_fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(DelayFixture::default());
        let app = Router::new()
            .route("/proxies", get(delay_fixture_proxies))
            .route("/proxies/{name}/delay", get(delay_fixture_proxy_delay))
            .with_state(state);
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = crate::Daemon::load(paths, None).await.expect("load daemon");
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.auto_start = false;
        config.core.api_host = "127.0.0.1".into();
        config.core.api_port = port;
        config.core.api_secret = String::new();
        daemon.update_config(config).await.expect("update config");

        let result = daemon
            .runtime_delay(RuntimeDelayRequest {
                name: "node-0".into(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("runtime delay");
        assert_eq!(result.delay, 100);
        assert_eq!(result.error, None);
        assert!(result.results.is_empty());
        assert_ne!(daemon.core_status().await.state, CoreState::Running);

        server.abort();
    }
}
