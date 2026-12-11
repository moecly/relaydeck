use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

fn default_mixed_port() -> u16 {
    7890
}

fn default_api_port() -> u16 {
    9090
}

fn default_web_port() -> u16 {
    6170
}

fn default_interval() -> u64 {
    360
}

fn default_version() -> u32 {
    1
}

fn default_core_kind() -> CoreKind {
    CoreKind::Mihomo
}

fn default_network_mode() -> String {
    "rule".to_string()
}

fn default_log_level() -> String {
    "info".to_string()
}

fn default_tun_stack() -> String {
    "system".to_string()
}

fn default_tun_device() -> String {
    "utun".to_string()
}

fn default_web_bind() -> String {
    "127.0.0.1".to_string()
}

fn default_remote_dir() -> String {
    "/relaydeck".to_string()
}

fn default_update_channel() -> String {
    "stable".to_string()
}

fn default_manifest_url() -> String {
    "https://updates.example.invalid/relaydeck/manifest.json".to_string()
}

fn default_profile_name() -> String {
    "Default".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CoreKind {
    Mihomo,
    Fake,
}

impl Default for CoreKind {
    fn default() -> Self {
        default_core_kind()
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    #[default]
    Local,
    Subscription,
    Merge,
    Script,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CoreState {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available,
    Downloading,
    Ready,
    UpToDate,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyMode {
    #[default]
    Manual,
    Auto,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyBackend {
    #[default]
    Auto,
    Gnome,
    Kde,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoreConfig {
    #[serde(default)]
    pub kind: CoreKind,
    #[serde(default)]
    pub binary: String,
    #[serde(default = "default_api_port")]
    pub api_port: u16,
    #[serde(default)]
    pub api_host: String,
    #[serde(default)]
    pub api_secret: String,
    #[serde(default)]
    pub unix_socket: Option<String>,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub auto_restart: bool,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            kind: default_core_kind(),
            binary: "mihomo".to_string(),
            api_port: default_api_port(),
            api_host: "127.0.0.1".to_string(),
            api_secret: String::new(),
            unix_socket: None,
            auto_start: false,
            auto_restart: true,
            args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkConfig {
    #[serde(default = "default_mixed_port")]
    pub mixed_port: u16,
    #[serde(default)]
    pub socks_port: u16,
    #[serde(default)]
    pub http_port: u16,
    #[serde(default)]
    pub allow_lan: bool,
    #[serde(default)]
    pub ipv6: bool,
    #[serde(default = "default_network_mode")]
    pub mode: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_true")]
    pub unified_delay: bool,
    #[serde(default)]
    pub external_controller: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            mixed_port: default_mixed_port(),
            socks_port: 0,
            http_port: 0,
            allow_lan: false,
            ipv6: false,
            mode: default_network_mode(),
            log_level: default_log_level(),
            unified_delay: true,
            external_controller: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TunConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_tun_stack")]
    pub stack: String,
    #[serde(default = "default_tun_device")]
    pub device: String,
    #[serde(default)]
    pub auto_route: bool,
    #[serde(default)]
    pub strict_route: bool,
    #[serde(default = "default_true")]
    pub dns_hijack: bool,
    #[serde(default)]
    pub mtu: u16,
}

impl Default for TunConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            stack: default_tun_stack(),
            device: default_tun_device(),
            auto_route: true,
            strict_route: false,
            dns_hijack: true,
            mtu: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemProxyConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub mode: SystemProxyMode,
    #[serde(default)]
    pub backend: SystemProxyBackend,
    #[serde(default)]
    pub bypass: Vec<String>,
    #[serde(default)]
    pub http_proxy: String,
    #[serde(default)]
    pub https_proxy: String,
}

impl Default for SystemProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: SystemProxyMode::Manual,
            backend: SystemProxyBackend::Auto,
            bypass: vec!["localhost".to_string(), "127.0.0.1".to_string()],
            http_proxy: "http://127.0.0.1:7890".to_string(),
            https_proxy: "http://127.0.0.1:7890".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebConfig {
    #[serde(default = "default_web_bind")]
    pub bind: String,
    #[serde(default = "default_web_port")]
    pub port: u16,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            bind: default_web_bind(),
            port: default_web_port(),
            token: String::new(),
            allowed_origins: vec![
                "http://127.0.0.1:6170".to_string(),
                "http://localhost:6170".to_string(),
                "http://127.0.0.1:5173".to_string(),
                "http://localhost:5173".to_string(),
                "tauri://localhost".to_string(),
                "http://tauri.localhost".to_string(),
            ],
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebDavConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_remote_dir")]
    pub remote_dir: String,
    #[serde(default)]
    pub auto_backup: bool,
}

impl Default for WebDavConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            username: String::new(),
            password: String::new(),
            remote_dir: default_remote_dir(),
            auto_backup: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_update_channel")]
    pub channel: String,
    #[serde(default = "default_manifest_url")]
    pub manifest_url: String,
    #[serde(default = "default_true")]
    pub auto_check: bool,
    #[serde(default = "default_false")]
    pub auto_install: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            channel: default_update_channel(),
            manifest_url: default_manifest_url(),
            auto_check: true,
            auto_install: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: ProfileKind,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default = "default_interval")]
    pub interval_minutes: u64,
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default)]
    pub selected: bool,
}

impl Profile {
    pub fn local(name: impl Into<String>, file: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            kind: ProfileKind::Local,
            url: None,
            file: Some(file.into()),
            updated_at: None,
            etag: None,
            last_modified: None,
            interval_minutes: default_interval(),
            auto_update: false,
            selected: false,
        }
    }

    pub fn subscription(
        name: impl Into<String>,
        url: impl Into<String>,
        file: impl Into<String>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            kind: ProfileKind::Subscription,
            url: Some(url.into()),
            file: Some(file.into()),
            updated_at: None,
            etag: None,
            last_modified: None,
            interval_minutes: default_interval(),
            auto_update: true,
            selected: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Rule {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            value: value.into(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RulesConfig {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            mode: "rule".to_string(),
            rules: vec![Rule::new("MATCH,DIRECT")],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub core: CoreConfig,
    pub network: NetworkConfig,
    pub tun: TunConfig,
    pub system_proxy: SystemProxyConfig,
    pub web: WebConfig,
    pub webdav: WebDavConfig,
    pub updates: UpdateConfig,
    pub rules: RulesConfig,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<String>,
    pub last_subscription_update: Option<DateTime<Utc>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let default_profile = Profile {
            id: uuid::Uuid::new_v4().to_string(),
            name: default_profile_name(),
            kind: ProfileKind::Local,
            url: None,
            file: Some("default.yaml".to_string()),
            updated_at: None,
            etag: None,
            last_modified: None,
            interval_minutes: default_interval(),
            auto_update: false,
            selected: true,
        };
        let merge = Profile {
            id: uuid::Uuid::new_v4().to_string(),
            name: "Merge".to_string(),
            kind: ProfileKind::Merge,
            url: None,
            file: Some("merge.yaml".to_string()),
            updated_at: None,
            etag: None,
            last_modified: None,
            interval_minutes: 0,
            auto_update: false,
            selected: false,
        };
        let script = Profile {
            id: uuid::Uuid::new_v4().to_string(),
            name: "Script".to_string(),
            kind: ProfileKind::Script,
            url: None,
            file: Some("script.rhai".to_string()),
            updated_at: None,
            etag: None,
            last_modified: None,
            interval_minutes: 0,
            auto_update: false,
            selected: false,
        };
        Self {
            version: default_version(),
            core: CoreConfig::default(),
            network: NetworkConfig::default(),
            tun: TunConfig::default(),
            system_proxy: SystemProxyConfig::default(),
            web: WebConfig::default(),
            webdav: WebDavConfig::default(),
            updates: UpdateConfig::default(),
            rules: RulesConfig::default(),
            profiles: vec![default_profile, merge, script],
            active_profile: None,
            last_subscription_update: None,
            extra: BTreeMap::new(),
        }
    }
}

impl AppConfig {
    pub fn selected_profile(&self) -> Option<&Profile> {
        self.active_profile
            .as_ref()
            .and_then(|id| self.profiles.iter().find(|profile| &profile.id == id))
            .or_else(|| self.profiles.iter().find(|profile| profile.selected))
    }

    pub fn select_profile(&mut self, id: &str) -> bool {
        if !self.profiles.iter().any(|profile| profile.id == id) {
            return false;
        }
        for profile in &mut self.profiles {
            profile.selected = profile.id == id;
        }
        self.active_profile = Some(id.to_string());
        true
    }

    pub fn merge_profile(&self) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|profile| profile.kind == ProfileKind::Merge)
    }

    pub fn script_profile(&self) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|profile| profile.kind == ProfileKind::Script)
    }

    pub fn redacted(&self) -> Self {
        let mut redacted = self.clone();
        redacted.core.api_secret = redact(&redacted.core.api_secret);
        redacted.web.token = redact(&redacted.web.token);
        redacted.webdav.password = redact(&redacted.webdav.password);
        redacted
    }
}

fn redact(value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        "***redacted***".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secret_fields() {
        let mut config = AppConfig::default();
        config.core.api_secret = "api-secret".into();
        config.web.token = "web-token".into();
        config.webdav.password = "dav-password".into();
        let redacted = config.redacted();
        assert_eq!(redacted.core.api_secret, "***redacted***");
        assert_eq!(redacted.web.token, "***redacted***");
        assert_eq!(redacted.webdav.password, "***redacted***");
    }

    #[test]
    fn select_profile_updates_flags() {
        let mut config = AppConfig::default();
        let id = config.profiles[0].id.clone();
        assert!(config.select_profile(&id));
        assert_eq!(config.active_profile.as_deref(), Some(id.as_str()));
        assert!(config.profiles[0].selected);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreStatus {
    #[serde(default)]
    pub state: CoreState,
    #[serde(default)]
    pub kind: CoreKind,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl Default for CoreStatus {
    fn default() -> Self {
        Self {
            state: CoreState::Stopped,
            kind: default_core_kind(),
            pid: None,
            version: None,
            message: "core is stopped".to_string(),
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub daemon_version: String,
    pub protocol: u32,
    pub pid: u32,
    pub uptime_secs: u64,
    pub config_path: String,
    pub data_dir: String,
    pub socket_path: String,
    pub web: WebRuntimeStatus,
    pub core: CoreStatus,
    pub profile_count: usize,
    pub active_profile: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebRuntimeStatus {
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderRequest {
    pub profile_id: Option<String>,
    #[serde(default)]
    pub include_content: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderResult {
    pub profile_id: String,
    pub profile_name: String,
    pub yaml: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStatus {
    #[serde(default)]
    pub state: UpdateState,
    pub current_version: String,
    pub available_version: Option<String>,
    pub channel: String,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
    pub notes: Option<String>,
    pub last_checked: Option<DateTime<Utc>>,
    pub error: Option<String>,
    #[serde(default)]
    pub staged_path: Option<String>,
    #[serde(default)]
    pub backup_path: Option<String>,
    #[serde(default)]
    pub restart_required: bool,
}

impl Default for UpdateStatus {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            available_version: None,
            channel: default_update_channel(),
            download_url: None,
            sha256: None,
            notes: None,
            last_checked: None,
            error: None,
            staged_path: None,
            backup_path: None,
            restart_required: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileCreateRequest {
    pub name: String,
    #[serde(default)]
    pub kind: ProfileKind,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub interval_minutes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileUpdateRequest {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub interval_minutes: Option<u64>,
    #[serde(default)]
    pub auto_update: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileContent {
    pub id: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulesUpdateRequest {
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunUpdateRequest {
    pub enabled: bool,
    #[serde(default)]
    pub config: Option<TunConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxyUpdateRequest {
    pub enabled: bool,
    #[serde(default)]
    pub config: Option<SystemProxyConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebDavBackupRequest {
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebDavRestoreRequest {
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionUpdateResult {
    pub profile_id: String,
    pub profile_name: String,
    pub bytes: usize,
    pub updated_at: DateTime<Utc>,
    pub subscription_userinfo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupBundle {
    pub version: u32,
    pub created_at: DateTime<Utc>,
    pub config: AppConfig,
    pub profiles: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub installed: bool,
    pub unit_path: Option<String>,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperStatus {
    pub available: bool,
    pub socket_path: String,
    pub tun_supported: bool,
    pub system_proxy_supported: bool,
    pub message: String,
}
