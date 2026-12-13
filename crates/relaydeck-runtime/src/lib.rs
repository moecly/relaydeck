//! Narrow client for the mihomo external-controller API.
//!
//! The daemon owns configuration and lifecycle; this crate only translates
//! runtime operations into mihomo HTTP/WebSocket calls. It never stores proxy
//! state and never exposes the controller secret to callers.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::time::Duration;

use relaydeck_protocol::{
    AppConfig, CoreKind, RuntimeConnections, RuntimeLogEntry, RuntimeMode, RuntimeProvider,
    RuntimeProviders, RuntimeProxies, RuntimeProxyGroup, RuntimeProxyHistory, RuntimeProxyNode,
    RuntimeRule, RuntimeRules, RuntimeTraffic, RuntimeVersion,
};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio_stream::{Stream, StreamExt};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RUNTIME_MESSAGE: usize = 8 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("mihomo external-controller is disabled")]
    Disabled,
    #[error("runtime control requires core.kind=mihomo")]
    Unsupported,
    #[error("mihomo request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("mihomo returned HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("invalid mihomo response: {0}")]
    Protocol(String),
    #[error("mihomo websocket failed: {0}")]
    WebSocket(String),
}

pub type RuntimeResult<T> = Result<T, RuntimeError>;
pub type RuntimeStream<T> = Pin<Box<dyn Stream<Item = Result<T, RuntimeError>> + Send + 'static>>;

#[derive(Clone)]
pub struct RuntimeClient {
    base_url: String,
    secret: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for RuntimeClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl RuntimeClient {
    pub fn new(app: &AppConfig) -> RuntimeResult<Self> {
        let core = &app.core;
        if core.kind != CoreKind::Mihomo {
            return Err(RuntimeError::Unsupported);
        }
        if !app.network.external_controller {
            return Err(RuntimeError::Disabled);
        }
        let host = core.api_host.trim();
        if host.is_empty() || core.api_port == 0 {
            return Err(RuntimeError::Protocol(
                "core.api_host and core.api_port must be configured".into(),
            ));
        }
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Self {
            base_url: format!("http://{host}:{}", core.api_port),
            secret: core.api_secret.clone(),
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn version(&self) -> RuntimeResult<RuntimeVersion> {
        self.get("/version").await
    }

    pub async fn proxies(&self) -> RuntimeResult<BTreeMap<String, RuntimeProxyNode>> {
        #[derive(serde::Deserialize)]
        struct Response {
            #[serde(default)]
            proxies: BTreeMap<String, RuntimeProxyNode>,
        }
        let mut response: Response = self.get("/proxies").await?;
        for (name, proxy) in &mut response.proxies {
            if proxy.name.is_empty() {
                proxy.name = name.clone();
            }
        }
        Ok(response.proxies)
    }

    pub async fn rules(&self) -> RuntimeResult<Vec<RuntimeRule>> {
        let response: RuntimeRules = self.get("/rules").await?;
        Ok(response.rules)
    }

    pub async fn mode(&self) -> RuntimeResult<String> {
        let response: RuntimeMode = self.get("/configs").await?;
        Ok(response.mode)
    }

    pub async fn set_mode(&self, mode: &str) -> RuntimeResult<()> {
        if !matches!(mode, "rule" | "global" | "direct") {
            return Err(RuntimeError::Protocol(format!(
                "unsupported mihomo mode: {mode}"
            )));
        }
        self.send(
            reqwest::Method::PATCH,
            "/configs",
            Some(serde_json::json!({"mode": mode})),
        )
        .await
    }

    pub async fn select_proxy(&self, group: &str, name: &str) -> RuntimeResult<()> {
        self.send(
            reqwest::Method::PUT,
            &format!("/proxies/{}", encode_segment(group)),
            Some(serde_json::json!({"name": name})),
        )
        .await
    }

    pub async fn connections(&self) -> RuntimeResult<RuntimeConnections> {
        self.get("/connections").await
    }

    pub async fn close_connection(&self, id: &str) -> RuntimeResult<()> {
        self.send(
            reqwest::Method::DELETE,
            &format!("/connections/{}", encode_segment(id)),
            None,
        )
        .await
    }

    pub async fn close_all_connections(&self) -> RuntimeResult<()> {
        self.send(reqwest::Method::DELETE, "/connections", None)
            .await
    }

    pub async fn proxy_delay(&self, name: &str, url: &str, timeout_ms: u64) -> RuntimeResult<u64> {
        let value = self
            .delay_value(
                &format!("/proxies/{}/delay", encode_segment(name)),
                url,
                timeout_ms,
            )
            .await?;
        value
            .get("delay")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| RuntimeError::Protocol("delay response has no delay".into()))
    }

    pub async fn group_delay(&self, name: &str, url: &str, timeout_ms: u64) -> RuntimeResult<u64> {
        let value = self
            .delay_value(
                &format!("/group/{}/delay", encode_segment(name)),
                url,
                timeout_ms,
            )
            .await?;
        if let Some(delay) = value.get("delay").and_then(serde_json::Value::as_u64) {
            return Ok(delay);
        }
        let delays = value
            .as_object()
            .map(|object| {
                object
                    .values()
                    .filter_map(serde_json::Value::as_u64)
                    .filter(|delay| *delay > 0)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if delays.is_empty() {
            return Err(RuntimeError::Protocol(
                "group delay response has no delays".into(),
            ));
        }
        Ok(delays.iter().sum::<u64>() / delays.len() as u64)
    }

    pub async fn providers(&self) -> RuntimeResult<RuntimeProviders> {
        #[derive(serde::Deserialize)]
        struct Response {
            #[serde(default)]
            providers: BTreeMap<String, ProviderEntry>,
        }
        #[derive(serde::Deserialize)]
        struct ProviderEntry {
            #[serde(default)]
            name: String,
            #[serde(rename = "type", default)]
            kind: String,
            #[serde(rename = "vehicleType", default)]
            vehicle_type: String,
            #[serde(rename = "updatedAt", default)]
            updated_at: Option<String>,
            #[serde(default)]
            proxies: Vec<serde_json::Value>,
            #[serde(rename = "ruleCount", default)]
            rule_count: usize,
        }
        let proxies: Response = self.get("/providers/proxies").await?;
        let rules: Response = self.get("/providers/rules").await?;
        let convert = |providers: BTreeMap<String, ProviderEntry>, kind: &str| {
            providers
                .into_iter()
                .map(|(name, provider)| RuntimeProvider {
                    name: if provider.name.is_empty() {
                        name
                    } else {
                        provider.name
                    },
                    kind: kind.to_string(),
                    vehicle_type: if provider.vehicle_type.is_empty() {
                        provider.kind
                    } else {
                        provider.vehicle_type
                    },
                    updated_at: provider.updated_at,
                    item_count: provider.proxies.len().max(provider.rule_count),
                })
                .collect::<Vec<_>>()
        };
        Ok(RuntimeProviders {
            proxies: convert(proxies.providers, "proxy"),
            rules: convert(rules.providers, "rule"),
        })
    }

    pub async fn refresh_provider(&self, kind: &str, name: &str) -> RuntimeResult<()> {
        let collection = match kind {
            "proxy" => "proxies",
            "rule" => "rules",
            _ => {
                return Err(RuntimeError::Protocol(format!(
                    "unsupported provider kind: {kind}"
                )));
            }
        };
        self.send(
            reqwest::Method::PUT,
            &format!("/providers/{collection}/{}", encode_segment(name)),
            None,
        )
        .await
    }

    pub async fn reload_config(&self, path: &str) -> RuntimeResult<()> {
        self.send(
            reqwest::Method::PUT,
            "/configs?force=true",
            Some(serde_json::json!({"path": path})),
        )
        .await
    }

    pub async fn traffic_stream(&self) -> RuntimeResult<RuntimeStream<RuntimeTraffic>> {
        self.websocket_stream("/traffic").await
    }

    pub async fn log_stream(&self, level: &str) -> RuntimeResult<RuntimeStream<RuntimeLogEntry>> {
        let level = match level {
            "debug" | "info" | "warning" | "error" | "silent" => level,
            _ => "info",
        };
        self.websocket_stream(&format!("/logs?level={level}")).await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> RuntimeResult<T> {
        let mut request = self.http.get(self.url(path));
        if !self.secret.is_empty() {
            request = request.header(AUTHORIZATION, format!("Bearer {}", self.secret));
        }
        let response = request.send().await?;
        self.decode(response).await
    }

    async fn delay_value(
        &self,
        path: &str,
        url: &str,
        timeout_ms: u64,
    ) -> RuntimeResult<serde_json::Value> {
        let timeout = timeout_ms.clamp(1_000, 30_000);
        let url = if url.trim().is_empty() {
            "https://www.gstatic.com/generate_204"
        } else {
            url.trim()
        };
        let mut request = self
            .http
            .get(self.url(path))
            .query(&[("timeout", timeout.to_string()), ("url", url.to_string())]);
        if !self.secret.is_empty() {
            request = request.header(AUTHORIZATION, format!("Bearer {}", self.secret));
        }
        let response = request.send().await?;
        self.decode(response).await
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> RuntimeResult<()> {
        let mut request = self.http.request(method, self.url(path));
        if !self.secret.is_empty() {
            request = request.header(AUTHORIZATION, format!("Bearer {}", self.secret));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        Err(RuntimeError::Http { status, body })
    }

    async fn decode<T: DeserializeOwned>(&self, response: reqwest::Response) -> RuntimeResult<T> {
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(RuntimeError::Http {
                status: status.as_u16(),
                body,
            });
        }
        serde_json::from_str(&body).map_err(|error| {
            RuntimeError::Protocol(format!(
                "cannot decode mihomo response: {error}; body={}",
                truncate(&body, 512)
            ))
        })
    }

    async fn websocket_stream<T: DeserializeOwned + Send + 'static>(
        &self,
        path: &str,
    ) -> RuntimeResult<RuntimeStream<T>> {
        let url = format!(
            "ws://{}{}",
            self.base_url.trim_start_matches("http://"),
            path
        );
        let mut request = url
            .into_client_request()
            .map_err(|error| RuntimeError::WebSocket(error.to_string()))?;
        if !self.secret.is_empty() {
            let value = HeaderValue::from_str(&format!("Bearer {}", self.secret))
                .map_err(|error| RuntimeError::WebSocket(error.to_string()))?;
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_RUNTIME_MESSAGE))
            .max_frame_size(Some(MAX_RUNTIME_MESSAGE));
        let (socket, _) = connect_async_with_config(request, Some(config), false)
            .await
            .map_err(|error| RuntimeError::WebSocket(error.to_string()))?;
        let stream = socket.filter_map(|message| match message {
            Ok(Message::Text(text)) => Some(
                serde_json::from_str::<T>(text.as_str())
                    .map_err(|error| RuntimeError::Protocol(error.to_string())),
            ),
            Ok(Message::Binary(bytes)) => Some(
                serde_json::from_slice::<T>(&bytes)
                    .map_err(|error| RuntimeError::Protocol(error.to_string())),
            ),
            Ok(Message::Close(_)) => None,
            Ok(_) => None,
            Err(error) => Some(Err(RuntimeError::WebSocket(error.to_string()))),
        });
        Ok(Box::pin(stream))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }
}

pub fn build_proxy_view(
    version: Option<String>,
    mode: String,
    mut proxies: BTreeMap<String, RuntimeProxyNode>,
    group_order: &[String],
) -> RuntimeProxies {
    let mut global = None;
    if let Some(proxy) = proxies.remove("GLOBAL") {
        global = Some(RuntimeProxyGroup {
            name: proxy.name.clone(),
            kind: proxy.kind.clone(),
            now: proxy.now.clone(),
            members: proxy.all.clone(),
            hidden: proxy.hidden,
        });
    }

    let mut groups = Vec::new();
    let mut emitted = std::collections::BTreeSet::new();
    for name in group_order {
        let Some(proxy) = proxies.get(name) else {
            continue;
        };
        if !proxy.is_group() {
            continue;
        }
        emitted.insert(name.clone());
        groups.push(RuntimeProxyGroup {
            name: proxy.name.clone(),
            kind: proxy.kind.clone(),
            now: proxy.now.clone(),
            members: proxy.all.clone(),
            hidden: proxy.hidden,
        });
    }
    for (name, proxy) in &proxies {
        if proxy.is_group() && emitted.insert(name.clone()) {
            groups.push(RuntimeProxyGroup {
                name: proxy.name.clone(),
                kind: proxy.kind.clone(),
                now: proxy.now.clone(),
                members: proxy.all.clone(),
                hidden: proxy.hidden,
            });
        }
    }
    groups.sort_by(|left, right| {
        let left_index = group_order.iter().position(|name| name == &left.name);
        let right_index = group_order.iter().position(|name| name == &right.name);
        left_index
            .unwrap_or(usize::MAX)
            .cmp(&right_index.unwrap_or(usize::MAX))
            .then_with(|| left.name.cmp(&right.name))
    });

    RuntimeProxies {
        version,
        mode,
        groups,
        nodes: proxies,
        global,
    }
}

pub fn last_delay(proxy: &RuntimeProxyNode) -> Option<u64> {
    proxy
        .history
        .iter()
        .rev()
        .find(|entry| entry.delay > 0)
        .map(|entry| entry.delay)
}

pub fn history_entry(time: impl Into<String>, delay: u64) -> RuntimeProxyHistory {
    RuntimeProxyHistory {
        time: time.into(),
        delay,
    }
}

fn encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn truncate(value: &str, limit: usize) -> &str {
    if value.len() <= limit {
        return value;
    }
    let mut end = limit;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{delete, get, put};
    use axum::{Json, Router};
    use relaydeck_protocol::CoreConfig;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    fn core(port: u16) -> CoreConfig {
        CoreConfig {
            api_host: "127.0.0.1".into(),
            api_port: port,
            api_secret: "secret".into(),
            ..CoreConfig::default()
        }
    }

    #[test]
    fn rejects_fake_and_disabled_controllers() {
        let fake = CoreConfig {
            kind: CoreKind::Fake,
            ..CoreConfig::default()
        };
        assert!(matches!(
            RuntimeClient::new(&AppConfig {
                core: fake,
                ..AppConfig::default()
            }),
            Err(RuntimeError::Unsupported)
        ));
        let disabled = CoreConfig {
            api_port: 0,
            ..CoreConfig::default()
        };
        let mut disabled_app = AppConfig {
            core: disabled,
            ..AppConfig::default()
        };
        disabled_app.network.external_controller = false;
        assert!(matches!(
            RuntimeClient::new(&disabled_app),
            Err(RuntimeError::Disabled)
        ));
    }

    #[test]
    fn encodes_group_names_as_path_segments() {
        assert_eq!(
            encode_segment("Auto Select/香港"),
            "Auto%20Select%2F%E9%A6%99%E6%B8%AF"
        );
    }

    #[test]
    fn builds_group_view_in_runtime_order() {
        let mut proxies = BTreeMap::new();
        for (name, kind, members) in [
            ("Zeta", "Selector", vec!["Node"]),
            ("Alpha", "Selector", vec!["Node"]),
        ] {
            proxies.insert(
                name.to_string(),
                RuntimeProxyNode {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    all: members.into_iter().map(str::to_string).collect(),
                    ..RuntimeProxyNode::default()
                },
            );
        }
        proxies.insert(
            "Node".into(),
            RuntimeProxyNode {
                name: "Node".into(),
                kind: "Shadowsocks".into(),
                history: vec![history_entry("2026-12-12T00:00:00Z", 42)],
                ..RuntimeProxyNode::default()
            },
        );
        let view = build_proxy_view(
            Some("1.19".into()),
            "rule".into(),
            proxies,
            &["Alpha".into(), "Zeta".into()],
        );
        assert_eq!(view.groups[0].name, "Alpha");
        assert_eq!(view.groups[1].name, "Zeta");
        assert_eq!(view.nodes["Node"].last_delay(), Some(42));
    }

    #[derive(Clone)]
    struct Fixture;

    fn auth(headers: &HeaderMap) -> Result<(), StatusCode> {
        if headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            == Some("Bearer secret")
        {
            Ok(())
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    }

    async fn fixture_version(headers: HeaderMap) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(serde_json::json!({"version": "1.19.0", "meta": true})))
    }

    async fn fixture_proxies(headers: HeaderMap) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(serde_json::json!({
            "proxies": {
                "GLOBAL": {"type": "Selector", "all": ["Auto"], "now": "Auto"},
                "Auto": {"type": "Selector", "all": ["Node"], "now": "Node"},
                "Node": {"type": "Shadowsocks", "history": [{"time": "2026-12-12T00:00:00Z", "delay": 23}]}
            }
        })))
    }

    async fn fixture_connections(
        headers: HeaderMap,
    ) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(serde_json::json!({
            "downloadTotal": 10,
            "uploadTotal": 20,
            "memory": 30,
            "connections": [{
                "id": "conn-1",
                "metadata": {"network": "tcp", "host": "example.com", "destinationPort": "443"},
                "upload": 1,
                "download": 2,
                "start": "2026-12-12T00:00:00Z",
                "chains": ["Auto", "Node"],
                "rule": "MATCH",
                "rulePayload": ""
            }]
        })))
    }

    async fn fixture_mode(headers: HeaderMap) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(serde_json::json!({"mode": "rule"})))
    }

    async fn fixture_ok(
        State(_state): State<Arc<Fixture>>,
        headers: HeaderMap,
    ) -> Result<StatusCode, StatusCode> {
        auth(&headers)?;
        Ok(StatusCode::NO_CONTENT)
    }

    async fn fixture_proxy_delay(
        headers: HeaderMap,
        Path(name): Path<String>,
        Query(params): Query<std::collections::HashMap<String, String>>,
    ) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        assert_eq!(params.get("timeout").map(String::as_str), Some("5000"));
        assert!(params.contains_key("url"));
        Ok(Json(
            serde_json::json!({"delay": if name == "Node" { 42 } else { 7 }}),
        ))
    }

    async fn fixture_group_delay(
        headers: HeaderMap,
        Path(_name): Path<String>,
    ) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(
            serde_json::json!({"Node": 40, "Other": 60, "Dead": 0}),
        ))
    }

    async fn fixture_proxy_providers(
        headers: HeaderMap,
    ) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(serde_json::json!({
            "providers": {
                "remote": {
                    "name": "remote",
                    "type": "Proxy",
                    "vehicleType": "HTTP",
                    "updatedAt": "2026-12-13T00:00:00Z",
                    "proxies": [{"name": "Node"}, {"name": "Other"}]
                }
            }
        })))
    }

    async fn fixture_rule_providers(
        headers: HeaderMap,
    ) -> Result<Json<serde_json::Value>, StatusCode> {
        auth(&headers)?;
        Ok(Json(serde_json::json!({
            "providers": {
                "ruleset": {
                    "name": "ruleset",
                    "type": "Rule",
                    "vehicleType": "File",
                    "updatedAt": "2026-12-13T00:00:00Z",
                    "ruleCount": 12
                }
            }
        })))
    }

    async fn fixture_listener() -> Option<TcpListener> {
        match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => Some(listener),
            Err(error) => {
                eprintln!("skipping loopback fixture: {error}");
                None
            }
        }
    }

    #[tokio::test]
    async fn reads_and_writes_through_the_controller() {
        let Some(listener) = fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let app = Router::new()
            .route("/version", get(fixture_version))
            .route("/proxies", get(fixture_proxies))
            .route("/proxies/{name}", put(fixture_ok))
            .route("/proxies/{name}/delay", get(fixture_proxy_delay))
            .route("/group/{name}/delay", get(fixture_group_delay))
            .route("/providers/proxies", get(fixture_proxy_providers))
            .route("/providers/rules", get(fixture_rule_providers))
            .route("/providers/proxies/{name}", put(fixture_ok))
            .route("/providers/rules/{name}", put(fixture_ok))
            .route("/connections", get(fixture_connections).delete(fixture_ok))
            .route("/connections/{id}", delete(fixture_ok))
            .route("/configs", get(fixture_mode).patch(fixture_ok))
            .with_state(Arc::new(Fixture));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let client = RuntimeClient::new(&AppConfig {
            core: core(port),
            ..AppConfig::default()
        })
        .expect("client");
        assert_eq!(client.version().await.expect("version").version, "1.19.0");
        let proxies = client.proxies().await.expect("proxies");
        assert_eq!(proxies["Auto"].name, "Auto");
        assert_eq!(last_delay(&proxies["Node"]), Some(23));
        assert_eq!(client.mode().await.expect("mode"), "rule");
        client.set_mode("global").await.expect("set mode");
        client.select_proxy("Auto", "Node").await.expect("select");
        let connections = client.connections().await.expect("connections");
        assert_eq!(connections.download_total, 10);
        assert_eq!(connections.connections[0].metadata.host, "example.com");
        client.close_connection("conn-1").await.expect("close one");
        client.close_all_connections().await.expect("close all");
        assert_eq!(
            client.proxy_delay("Node", "", 5_000).await.expect("delay"),
            42
        );
        assert_eq!(
            client
                .group_delay("Auto", "https://example.test", 5_000)
                .await
                .expect("group delay"),
            50
        );
        let providers = client.providers().await.expect("providers");
        assert_eq!(providers.proxies[0].name, "remote");
        assert_eq!(providers.proxies[0].vehicle_type, "HTTP");
        assert_eq!(providers.proxies[0].item_count, 2);
        assert_eq!(providers.rules[0].name, "ruleset");
        assert_eq!(providers.rules[0].item_count, 12);
        client
            .refresh_provider("proxy", "remote")
            .await
            .expect("refresh provider");

        server.abort();
    }

    #[tokio::test]
    async fn surfaces_http_errors() {
        let Some(listener) = fixture_listener().await else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let app = Router::new().route(
            "/version",
            get(|| async { (StatusCode::UNAUTHORIZED, "bad secret") }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        let mut config = core(port);
        config.api_secret = "wrong".into();
        let error = RuntimeClient::new(&AppConfig {
            core: config,
            ..AppConfig::default()
        })
        .expect("client")
        .version()
        .await
        .expect_err("must fail");
        assert!(matches!(error, RuntimeError::Http { status: 401, .. }));
        server.abort();
    }
}
