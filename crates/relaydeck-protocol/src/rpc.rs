use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ApiError, ApiResult, PROTOCOL_VERSION};

pub mod method {
    pub const PING: &str = "daemon.ping";
    pub const STATUS: &str = "daemon.status";
    pub const SHUTDOWN: &str = "daemon.shutdown";
    pub const EVENTS: &str = "daemon.events";

    pub const CONFIG_GET: &str = "config.get";
    pub const CONFIG_UPDATE: &str = "config.update";
    pub const CONFIG_RENDER: &str = "config.render";

    pub const AUTH_STATUS: &str = "auth.status";
    pub const AUTH_SETUP: &str = "auth.setup";
    pub const AUTH_CHANGE_PASSWORD: &str = "auth.password.change";
    pub const AUTH_SESSIONS: &str = "auth.sessions";
    pub const AUTH_SESSION_REVOKE: &str = "auth.session.revoke";

    pub const PROFILES_LIST: &str = "profiles.list";
    pub const PROFILE_CREATE: &str = "profile.create";
    pub const PROFILE_UPDATE: &str = "profile.update";
    pub const PROFILE_DELETE: &str = "profile.delete";
    pub const PROFILE_SELECT: &str = "profile.select";
    pub const PROFILE_CONTENT_GET: &str = "profile.content.get";
    pub const PROFILE_CONTENT_UPDATE: &str = "profile.content.update";
    pub const PROFILE_IMPORT: &str = "profile.import";

    pub const SUBSCRIPTION_UPDATE: &str = "subscription.update";
    pub const SUBSCRIPTION_UPDATE_ALL: &str = "subscription.update_all";

    pub const RULES_GET: &str = "rules.get";
    pub const RULES_UPDATE: &str = "rules.update";

    pub const CORE_START: &str = "core.start";
    pub const CORE_STOP: &str = "core.stop";
    pub const CORE_RELOAD: &str = "core.reload";
    pub const CORE_STATUS: &str = "core.status";
    pub const CORE_UPDATE_CHECK: &str = "core.update.check";
    pub const CORE_INSTALL: &str = "core.install";
    pub const CORE_ROLLBACK: &str = "core.rollback";
    pub const CORE_UPDATE_STATUS: &str = "core.update.status";
    pub const CORE_TUN_PERMISSION: &str = "core.tun.permission";

    pub const TUN_GET: &str = "tun.get";
    pub const TUN_UPDATE: &str = "tun.update";
    pub const SYSTEM_PROXY_GET: &str = "system_proxy.get";
    pub const SYSTEM_PROXY_UPDATE: &str = "system_proxy.update";
    pub const PROXY_CONTROLS: &str = "proxy.controls";

    pub const WEBDAV_GET: &str = "webdav.get";
    pub const WEBDAV_UPDATE: &str = "webdav.update";
    pub const WEBDAV_BACKUP: &str = "webdav.backup";
    pub const WEBDAV_RESTORE: &str = "webdav.restore";

    pub const UPDATE_CHECK: &str = "update.check";
    pub const UPDATE_APPLY: &str = "update.apply";
    pub const UPDATE_INSTALL: &str = "update.install";
    pub const UPDATE_ROLLBACK: &str = "update.rollback";
    pub const UPDATE_STATUS: &str = "update.status";

    pub const RUNTIME_PROXIES: &str = "runtime.proxies";
    pub const RUNTIME_RULES: &str = "runtime.rules";
    pub const RUNTIME_PROXY_SELECT: &str = "runtime.proxy.select";
    pub const RUNTIME_MODE_GET: &str = "runtime.mode.get";
    pub const RUNTIME_MODE_SET: &str = "runtime.mode.set";
    pub const RUNTIME_CONNECTIONS: &str = "runtime.connections";
    pub const RUNTIME_CONNECTION_CLOSE: &str = "runtime.connection.close";
    pub const RUNTIME_CONNECTIONS_CLOSE_ALL: &str = "runtime.connections.close_all";
    pub const RUNTIME_VERSION: &str = "runtime.version";
    pub const RUNTIME_HEALTH: &str = "runtime.health";
    pub const RUNTIME_IP_INFO: &str = "runtime.ip_info";
    pub const RUNTIME_DELAY: &str = "runtime.delay";
    pub const RUNTIME_PROVIDERS: &str = "runtime.providers";
    pub const RUNTIME_PROVIDER_REFRESH: &str = "runtime.provider.refresh";

    pub const GEO_STATUS: &str = "geo.status";
    pub const GEO_UPDATE: &str = "geo.update";
    pub const GEO_ROLLBACK: &str = "geo.rollback";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcRequest {
    pub fn new(id: u64, method: impl Into<String>) -> Self {
        Self {
            id,
            method: method.into(),
            params: Value::Null,
        }
    }

    pub fn with_params<T: Serialize>(mut self, params: &T) -> ApiResult<Self> {
        self.params = serde_json::to_value(params)
            .map_err(|error| ApiError::bad_request(format!("invalid params: {error}")))?;
        Ok(self)
    }

    pub fn decode_params<T: for<'de> Deserialize<'de>>(&self) -> ApiResult<T> {
        if self.params.is_null() {
            return serde_json::from_value(Value::Object(Default::default())).map_err(|error| {
                ApiError::bad_request(format!("missing request parameters: {error}"))
            });
        }
        serde_json::from_value(self.params.clone())
            .map_err(|error| ApiError::bad_request(format!("invalid request parameters: {error}")))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

impl RpcResponse {
    pub fn success<T: Serialize>(id: u64, result: T) -> Self {
        Self {
            id,
            ok: true,
            result: serde_json::to_value(result).ok(),
            error: None,
        }
    }

    pub fn failure(id: u64, error: ApiError) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(error),
        }
    }

    pub fn into_result<T: for<'de> Deserialize<'de>>(self) -> ApiResult<T> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let value = self
            .result
            .ok_or_else(|| ApiError::internal("daemon returned an empty result"))?;
        serde_json::from_value(value)
            .map_err(|error| ApiError::internal(format!("invalid daemon result: {error}")))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PingResult {
    pub protocol: u32,
    pub daemon_version: String,
    pub pid: u32,
    pub uptime_secs: u64,
}

impl PingResult {
    pub fn new(pid: u32, uptime_secs: u64) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            daemon_version: crate::DAEMON_VERSION.to_string(),
            pid,
            uptime_secs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub sequence: u64,
    pub kind: String,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    pub payload: Value,
}
