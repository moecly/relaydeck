use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub const CURRENT_CONFIG_VERSION: u32 = 3;

pub const DEFAULT_ALLOWED_ORIGINS: &[&str] = &["*"];
pub const LEGACY_DEFAULT_ALLOWED_ORIGINS: &[&str] = &[
    "http://127.0.0.1:6170",
    "http://localhost:6170",
    "http://127.0.0.1:5173",
    "http://localhost:5173",
    "tauri://localhost",
    "http://tauri.localhost",
];

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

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

fn default_allowed_origins() -> Vec<String> {
    DEFAULT_ALLOWED_ORIGINS
        .iter()
        .map(|origin| (*origin).to_string())
        .collect()
}

fn default_interval() -> u64 {
    360
}

fn default_version() -> u32 {
    CURRENT_CONFIG_VERSION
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

fn default_tun_mtu() -> u16 {
    1500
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

fn default_core_managed() -> bool {
    true
}

fn default_core_auto_install() -> bool {
    true
}

fn default_manifest_url() -> String {
    String::new()
}

fn default_pac_content() -> String {
    "function FindProxyForURL(url, host) {\n  return \"PROXY 127.0.0.1:%mixed-port%; SOCKS5 127.0.0.1:%mixed-port%; DIRECT;\";\n}\n"
        .to_string()
}

fn default_guard_interval_secs() -> u64 {
    30
}

fn default_backup_interval_hours() -> u64 {
    24
}

fn default_backup_keep() -> usize {
    20
}

fn default_backup_iterations() -> u32 {
    200_000
}

fn default_dns_listen() -> String {
    ":53".to_string()
}

fn default_dns_enhanced_mode() -> String {
    "fake-ip".to_string()
}

fn default_dns_fake_ip_range() -> String {
    "198.18.0.1/16".to_string()
}

fn default_dns_fake_ip_range6() -> String {
    "fdfe:dcba:9876::1/64".to_string()
}

fn default_dns_fake_ip_filter_mode() -> String {
    "blacklist".to_string()
}

fn default_dns_fake_ip_filter() -> Vec<String> {
    vec![
        "*.lan".to_string(),
        "*.local".to_string(),
        "*.arpa".to_string(),
        "time.*.com".to_string(),
        "ntp.*.com".to_string(),
        "+.market.xiaomi.com".to_string(),
        "localhost.ptlogin2.qq.com".to_string(),
        "*.msftncsi.com".to_string(),
        "www.msftconnecttest.com".to_string(),
    ]
}

fn default_dns_default_nameserver() -> Vec<String> {
    vec![
        "system".to_string(),
        "223.6.6.6".to_string(),
        "8.8.8.8".to_string(),
        "2001:4860:4860::8888".to_string(),
    ]
}

fn default_dns_nameserver() -> Vec<String> {
    vec![
        "8.8.8.8".to_string(),
        "https://doh.pub/dns-query".to_string(),
        "https://dns.alidns.com/dns-query".to_string(),
    ]
}

fn default_geoip_url() -> String {
    "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geoip.dat".to_string()
}

fn default_geosite_url() -> String {
    "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geosite.dat".to_string()
}

fn default_mmdb_url() -> String {
    "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/country.mmdb".to_string()
}

fn default_asn_url() -> String {
    "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/GeoLite2-ASN.mmdb"
        .to_string()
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
    #[serde(default = "default_core_managed")]
    pub managed: bool,
    #[serde(default = "default_update_channel")]
    pub channel: String,
    #[serde(default = "default_manifest_url")]
    pub manifest_url: String,
    #[serde(default = "default_core_auto_install")]
    pub auto_install: bool,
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
    #[serde(default = "default_true")]
    pub auto_close_connection: bool,
    #[serde(default = "default_true")]
    pub auto_switch_selector_group: bool,
    #[serde(default = "default_true")]
    pub validate_config: bool,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            kind: default_core_kind(),
            managed: default_core_managed(),
            channel: default_update_channel(),
            manifest_url: default_manifest_url(),
            auto_install: default_core_auto_install(),
            binary: "mihomo".to_string(),
            api_port: default_api_port(),
            api_host: "127.0.0.1".to_string(),
            api_secret: String::new(),
            unix_socket: None,
            auto_start: true,
            auto_restart: true,
            auto_close_connection: true,
            auto_switch_selector_group: true,
            validate_config: true,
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
    #[serde(default = "default_true")]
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
            ipv6: true,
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
    pub auto_redirect: bool,
    #[serde(default = "default_true")]
    pub auto_detect_interface: bool,
    #[serde(default)]
    pub route_exclude_address: Vec<String>,
    #[serde(default = "default_tun_mtu")]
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
            auto_redirect: false,
            auto_detect_interface: true,
            route_exclude_address: Vec::new(),
            mtu: default_tun_mtu(),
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
    #[serde(default = "default_pac_content")]
    pub pac_content: String,
    #[serde(default)]
    pub guard_enabled: bool,
    #[serde(default = "default_guard_interval_secs")]
    pub guard_interval_secs: u64,
    #[serde(default = "default_true")]
    pub use_default_bypass: bool,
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
            pac_content: default_pac_content(),
            guard_enabled: false,
            guard_interval_secs: default_guard_interval_secs(),
            use_default_bypass: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebConfig {
    #[serde(default = "default_web_bind")]
    pub bind: String,
    #[serde(default = "default_web_port")]
    pub port: u16,
    #[serde(default = "default_allowed_origins")]
    pub allowed_origins: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            bind: default_web_bind(),
            port: default_web_port(),
            allowed_origins: default_allowed_origins(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthStatus {
    pub configured: bool,
    pub authenticated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthSetupRequest {
    pub password: String,
    #[serde(default)]
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthLoginRequest {
    pub password: String,
    #[serde(default)]
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthPasswordChangeRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthSessionInfo {
    pub id: String,
    pub device_name: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthSessions {
    pub sessions: Vec<AuthSessionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthLoginResult {
    pub token: String,
    pub session: AuthSessionInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthRevokeRequest {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthRevokeResult {
    pub revoked: usize,
    pub current: bool,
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
    #[serde(default = "default_backup_interval_hours")]
    pub auto_backup_interval_hours: u64,
    #[serde(default = "default_true")]
    pub auto_backup_on_change: bool,
    #[serde(default = "default_backup_keep")]
    pub auto_backup_keep: usize,
    #[serde(default)]
    pub backup_passphrase: String,
    #[serde(default = "default_backup_iterations")]
    pub backup_kdf_iterations: u32,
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
            auto_backup_interval_hours: default_backup_interval_hours(),
            auto_backup_on_change: true,
            auto_backup_keep: default_backup_keep(),
            backup_passphrase: String::new(),
            backup_kdf_iterations: default_backup_iterations(),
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
    #[serde(default = "default_true")]
    pub auto_restart: bool,
    #[serde(default)]
    pub public_key: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            channel: default_update_channel(),
            manifest_url: default_manifest_url(),
            auto_check: true,
            auto_install: false,
            auto_restart: true,
            public_key: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsFallbackFilter {
    #[serde(default)]
    pub geoip: bool,
    #[serde(default)]
    pub geoip_code: String,
    #[serde(default)]
    pub ipcidr: Vec<String>,
    #[serde(default)]
    pub domain: Vec<String>,
}

impl Default for DnsFallbackFilter {
    fn default() -> Self {
        Self {
            geoip: true,
            geoip_code: "CN".to_string(),
            ipcidr: vec!["240.0.0.0/4".to_string(), "0.0.0.0/32".to_string()],
            domain: vec![
                "+.google.com".to_string(),
                "+.facebook.com".to_string(),
                "+.youtube.com".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_dns_listen")]
    pub listen: String,
    #[serde(default = "default_true")]
    pub ipv6: bool,
    #[serde(default = "default_dns_enhanced_mode")]
    pub enhanced_mode: String,
    #[serde(default = "default_dns_fake_ip_range")]
    pub fake_ip_range: String,
    #[serde(default = "default_dns_fake_ip_range6")]
    pub fake_ip_range6: String,
    #[serde(default = "default_dns_fake_ip_filter_mode")]
    pub fake_ip_filter_mode: String,
    #[serde(default)]
    pub prefer_h3: bool,
    #[serde(default = "default_dns_fake_ip_filter")]
    pub fake_ip_filter: Vec<String>,
    #[serde(default = "default_dns_default_nameserver")]
    pub default_nameserver: Vec<String>,
    #[serde(default = "default_dns_nameserver")]
    pub nameserver: Vec<String>,
    #[serde(default)]
    pub fallback: Vec<String>,
    #[serde(default)]
    pub fallback_filter: DnsFallbackFilter,
    #[serde(default)]
    pub nameserver_policy: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub use_hosts: bool,
    #[serde(default)]
    pub use_system_hosts: bool,
    #[serde(default)]
    pub respect_rules: bool,
    #[serde(default)]
    pub proxy_server_nameserver: Vec<String>,
    #[serde(default)]
    pub direct_nameserver: Vec<String>,
    #[serde(default)]
    pub direct_nameserver_follow_policy: bool,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: default_dns_listen(),
            ipv6: true,
            enhanced_mode: default_dns_enhanced_mode(),
            fake_ip_range: default_dns_fake_ip_range(),
            fake_ip_range6: default_dns_fake_ip_range6(),
            fake_ip_filter_mode: default_dns_fake_ip_filter_mode(),
            prefer_h3: false,
            fake_ip_filter: default_dns_fake_ip_filter(),
            default_nameserver: default_dns_default_nameserver(),
            nameserver: default_dns_nameserver(),
            fallback: Vec::new(),
            fallback_filter: DnsFallbackFilter::default(),
            nameserver_policy: BTreeMap::new(),
            use_hosts: false,
            use_system_hosts: false,
            respect_rules: false,
            proxy_server_nameserver: Vec::new(),
            direct_nameserver: Vec::new(),
            direct_nameserver_follow_policy: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeoConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_geoip_url")]
    pub geoip_url: String,
    #[serde(default = "default_geosite_url")]
    pub geosite_url: String,
    #[serde(default = "default_mmdb_url")]
    pub mmdb_url: String,
    #[serde(default = "default_asn_url")]
    pub asn_url: String,
}

impl Default for GeoConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            geoip_url: default_geoip_url(),
            geosite_url: default_geosite_url(),
            mmdb_url: default_mmdb_url(),
            asn_url: default_asn_url(),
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
    #[serde(default)]
    pub subscription_userinfo: Option<String>,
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
            subscription_userinfo: None,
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
            subscription_userinfo: None,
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
    #[serde(default)]
    pub prepend: Vec<Rule>,
    #[serde(default)]
    pub append: Vec<Rule>,
    #[serde(default)]
    pub delete: Vec<String>,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            mode: "rule".to_string(),
            rules: Vec::new(),
            prepend: Vec::new(),
            append: Vec::new(),
            delete: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub core: CoreConfig,
    pub network: NetworkConfig,
    pub dns: DnsConfig,
    pub tun: TunConfig,
    pub geo: GeoConfig,
    pub system_proxy: SystemProxyConfig,
    pub web: WebConfig,
    pub webdav: WebDavConfig,
    pub updates: UpdateConfig,
    pub rules: RulesConfig,
    #[serde(default)]
    pub proxy_selections: BTreeMap<String, String>,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<String>,
    pub last_subscription_update: Option<DateTime<Utc>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: default_version(),
            core: CoreConfig::default(),
            network: NetworkConfig::default(),
            dns: DnsConfig::default(),
            tun: TunConfig::default(),
            geo: GeoConfig::default(),
            system_proxy: SystemProxyConfig::default(),
            web: WebConfig::default(),
            webdav: WebDavConfig::default(),
            updates: UpdateConfig::default(),
            rules: RulesConfig::default(),
            proxy_selections: BTreeMap::new(),
            profiles: Vec::new(),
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
        redacted.webdav.password = redact(&redacted.webdav.password);
        redacted.webdav.backup_passphrase = redact(&redacted.webdav.backup_passphrase);
        redacted
    }

    pub fn preserve_local_secrets(&mut self, current: &Self) {
        if self.core.api_secret.is_empty() || self.core.api_secret == "***redacted***" {
            self.core.api_secret = current.core.api_secret.clone();
        }
        if self.webdav.password == "***redacted***" {
            self.webdav.password = current.webdav.password.clone();
        }
        if self.webdav.backup_passphrase == "***redacted***" {
            self.webdav.backup_passphrase = current.webdav.backup_passphrase.clone();
        }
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
        config.webdav.password = "dav-password".into();
        config.webdav.backup_passphrase = "backup-passphrase".into();
        let redacted = config.redacted();
        assert_eq!(redacted.core.api_secret, "***redacted***");
        assert_eq!(redacted.webdav.password, "***redacted***");
        assert_eq!(redacted.webdav.backup_passphrase, "***redacted***");
    }

    #[test]
    fn select_profile_updates_flags() {
        let mut config = AppConfig::default();
        let profile = Profile::local("local", "local.yaml");
        let id = profile.id.clone();
        config.profiles.push(profile);
        assert!(config.select_profile(&id));
        assert_eq!(config.active_profile.as_deref(), Some(id.as_str()));
        assert!(config.profiles[0].selected);
    }

    #[test]
    fn default_config_has_no_profiles_or_implicit_rules() {
        let config = AppConfig::default();
        assert!(config.profiles.is_empty());
        assert!(config.active_profile.is_none());
        assert!(config.rules.rules.is_empty());
        assert!(config.rules.prepend.is_empty());
        assert!(config.rules.append.is_empty());
        assert!(config.rules.delete.is_empty());
        assert_eq!(config.version, CURRENT_CONFIG_VERSION);
    }

    #[test]
    fn web_config_defaults_allowed_origins_when_field_is_omitted() {
        let config: WebConfig = serde_json::from_str(r#"{"port":6170}"#).expect("deserialize");
        assert_eq!(config.allowed_origins, vec!["*".to_string()]);
        assert_eq!(config.bind, "127.0.0.1");
        assert!(config.enabled);
    }

    #[test]
    fn default_network_tun_and_dns_match_cvr() {
        let config = AppConfig::default();
        assert!(config.network.ipv6);
        assert_eq!(config.tun.mtu, 1500);
        let dns = &config.dns;
        assert!(!dns.enabled);
        assert_eq!(dns.listen, ":53");
        assert!(dns.ipv6);
        assert_eq!(dns.enhanced_mode, "fake-ip");
        assert_eq!(dns.fake_ip_range, "198.18.0.1/16");
        assert_eq!(dns.fake_ip_range6, "fdfe:dcba:9876::1/64");
        assert_eq!(dns.fake_ip_filter_mode, "blacklist");
        assert!(!dns.prefer_h3);
        assert!(!dns.use_hosts);
        assert!(!dns.use_system_hosts);
        assert_eq!(
            dns.fake_ip_filter,
            vec![
                "*.lan",
                "*.local",
                "*.arpa",
                "time.*.com",
                "ntp.*.com",
                "+.market.xiaomi.com",
                "localhost.ptlogin2.qq.com",
                "*.msftncsi.com",
                "www.msftconnecttest.com",
            ]
        );
        assert_eq!(
            dns.default_nameserver,
            vec!["system", "223.6.6.6", "8.8.8.8", "2001:4860:4860::8888",]
        );
        assert_eq!(
            dns.nameserver,
            vec![
                "8.8.8.8",
                "https://doh.pub/dns-query",
                "https://dns.alidns.com/dns-query",
            ]
        );
        assert_eq!(
            dns.fallback_filter.ipcidr,
            vec!["240.0.0.0/4", "0.0.0.0/32"]
        );
        assert_eq!(
            dns.fallback_filter.domain,
            vec!["+.google.com", "+.facebook.com", "+.youtube.com"]
        );
        assert!(!dns.direct_nameserver_follow_policy);
    }

    #[test]
    fn preserves_redacted_and_missing_control_plane_secrets() {
        let mut current = AppConfig::default();
        current.core.api_secret = "api".into();
        current.webdav.password = "dav".into();
        current.webdav.backup_passphrase = "backup".into();
        let mut incoming = current.redacted();
        incoming.core.api_secret.clear();
        incoming.preserve_local_secrets(&current);
        assert_eq!(incoming.core.api_secret, "api");
        assert_eq!(incoming.webdav.password, "dav");
        assert_eq!(incoming.webdav.backup_passphrase, "backup");
    }

    #[test]
    fn update_manifest_url_starts_unconfigured() {
        assert!(UpdateConfig::default().manifest_url.is_empty());
    }

    #[test]
    fn null_connection_lists_are_empty() {
        let value = serde_json::json!({
            "downloadTotal": 0,
            "uploadTotal": 0,
            "connections": null,
            "memory": 0,
            "closed": null
        });
        let connections: RuntimeConnections =
            serde_json::from_value(value).expect("null connection lists");
        assert!(connections.connections.is_empty());
        assert!(connections.closed.is_empty());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreStatus {
    #[serde(default)]
    pub state: CoreState,
    #[serde(default)]
    pub kind: CoreKind,
    #[serde(default)]
    pub binary: Option<String>,
    #[serde(default = "default_core_managed")]
    pub managed: bool,
    #[serde(default = "default_update_channel")]
    pub channel: String,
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
            binary: None,
            managed: default_core_managed(),
            channel: default_update_channel(),
            pid: None,
            version: None,
            message: "core is stopped".to_string(),
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoreVersionInfo {
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CoreUpdateStatus {
    #[serde(default)]
    pub state: UpdateState,
    #[serde(default)]
    pub managed: bool,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub binary: Option<String>,
    #[serde(default)]
    pub current_version: Option<String>,
    #[serde(default)]
    pub available_version: Option<String>,
    #[serde(default)]
    pub last_checked: Option<DateTime<Utc>>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub versions: Vec<CoreVersionInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CoreInstallRequest {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CoreRollbackRequest {
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TunPermissionStatus {
    #[serde(default)]
    pub binary: Option<String>,
    #[serde(default)]
    pub root: bool,
    #[serde(default)]
    pub cap_net_admin: bool,
    #[serde(default)]
    pub cap_net_raw: bool,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OnboardingStep {
    pub id: String,
    pub title: String,
    pub done: bool,
    #[serde(default)]
    pub hint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OnboardingStatus {
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub steps: Vec<OnboardingStep>,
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
    #[serde(default)]
    pub last_apply: Option<ApplyReport>,
    #[serde(default)]
    pub onboarding: OnboardingStatus,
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
    #[serde(default)]
    pub package_kind: String,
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
            package_kind: "binary".to_string(),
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
    pub package_kind: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub package_url: String,
    #[serde(default)]
    pub package_sha256: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub signature: String,
}

impl UpdateManifest {
    pub fn signing_payload(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Payload<'a> {
            version: &'a str,
            channel: &'a str,
            package_kind: &'a str,
            download_url: &'a str,
            sha256: &'a str,
            package_url: &'a str,
            package_sha256: &'a str,
            notes: &'a str,
        }
        serde_json::to_vec(&Payload {
            version: &self.version,
            channel: &self.channel,
            package_kind: &self.package_kind,
            download_url: &self.download_url,
            sha256: &self.sha256,
            package_url: &self.package_url,
            package_sha256: &self.package_sha256,
            notes: &self.notes,
        })
        .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigEffectKind {
    Immediate,
    CoreReload,
    CoreRestart,
    DaemonRestart,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigEffect {
    pub field: String,
    pub effect: ConfigEffectKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigUpdateResult {
    pub config: AppConfig,
    #[serde(default)]
    pub effects: Vec<ConfigEffect>,
    #[serde(default)]
    pub applied: Vec<String>,
    #[serde(default)]
    pub restart_required: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyReport {
    pub operation: String,
    #[serde(default)]
    pub effects: Vec<ConfigEffect>,
    #[serde(default)]
    pub applied: Vec<String>,
    #[serde(default)]
    pub restart_required: Vec<String>,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeHealth {
    pub ready: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RuntimeIpInfo {
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub country_code: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub asn: String,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub asn_organization: String,
    #[serde(default)]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub timezone: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeProxyHistory {
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub delay: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeProxyNode {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub now: Option<String>,
    #[serde(default)]
    pub all: Vec<String>,
    #[serde(default)]
    pub history: Vec<RuntimeProxyHistory>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub test_url: Option<String>,
    #[serde(default)]
    pub udp: bool,
    #[serde(default)]
    pub xudp: bool,
    #[serde(default)]
    pub tfo: bool,
    #[serde(default)]
    pub icon: Option<String>,
}

impl RuntimeProxyNode {
    pub fn is_group(&self) -> bool {
        !self.all.is_empty()
            || matches!(
                self.kind.to_ascii_lowercase().as_str(),
                "selector" | "urltest" | "fallback" | "loadbalance" | "relay"
            )
    }

    pub fn last_delay(&self) -> Option<u64> {
        self.history
            .iter()
            .rev()
            .find(|entry| entry.delay > 0)
            .map(|entry| entry.delay)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeProxyGroup {
    pub name: String,
    pub kind: String,
    pub now: Option<String>,
    pub members: Vec<String>,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RuntimeProxies {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub groups: Vec<RuntimeProxyGroup>,
    #[serde(default)]
    pub nodes: BTreeMap<String, RuntimeProxyNode>,
    #[serde(default)]
    pub global: Option<RuntimeProxyGroup>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeConnectionMetadata {
    #[serde(default)]
    pub network: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub source_ip: String,
    #[serde(default)]
    pub destination_ip: String,
    #[serde(default)]
    pub source_port: String,
    #[serde(default)]
    pub destination_port: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub dns_mode: String,
    #[serde(default)]
    pub process_path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeConnection {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub metadata: RuntimeConnectionMetadata,
    #[serde(default)]
    pub upload: u64,
    #[serde(default)]
    pub download: u64,
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(default)]
    pub rule: String,
    #[serde(default)]
    pub rule_payload: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeConnections {
    #[serde(default)]
    pub download_total: u64,
    #[serde(default)]
    pub upload_total: u64,
    #[serde(default)]
    pub memory: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub connections: Vec<RuntimeConnection>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub closed: Vec<RuntimeConnection>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeDelayRequest {
    pub name: String,
    #[serde(default)]
    pub group: bool,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeDelayNode {
    pub name: String,
    #[serde(default)]
    pub delay: u64,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeDelayResult {
    pub name: String,
    #[serde(default)]
    pub delay: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub results: Vec<RuntimeDelayNode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeProvider {
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub vehicle_type: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub item_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeProviders {
    #[serde(default)]
    pub proxies: Vec<RuntimeProvider>,
    #[serde(default)]
    pub rules: Vec<RuntimeProvider>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeProviderRefreshRequest {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeMode {
    #[serde(default)]
    pub mode: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeVersion {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub meta: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeRule {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub payload: String,
    #[serde(default)]
    pub proxy: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeRules {
    #[serde(default)]
    pub rules: Vec<RuntimeRule>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeTraffic {
    #[serde(default)]
    pub up: u64,
    #[serde(default)]
    pub down: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeLogEntry {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub payload: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeSelectRequest {
    pub group: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeSelectionResult {
    pub group: String,
    pub name: String,
    #[serde(default)]
    pub followed_group: Option<String>,
    #[serde(default)]
    pub closed_connections: usize,
    #[serde(default)]
    pub persisted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeCloseResult {
    pub closed: usize,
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
pub struct ProfileImportRequest {
    #[serde(default)]
    pub name: Option<String>,
    pub url: String,
    #[serde(default)]
    pub interval_minutes: Option<u64>,
    #[serde(default = "default_true")]
    pub select: bool,
    #[serde(default)]
    pub start_core: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileImportResult {
    pub profile: Profile,
    pub update: SubscriptionUpdateResult,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub core_started: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RulesUpdateRequest {
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub prepend: Vec<Rule>,
    #[serde(default)]
    pub append: Vec<Rule>,
    #[serde(default)]
    pub delete: Vec<String>,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyControlState {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub applied: bool,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyControlsStatus {
    #[serde(default)]
    pub system_proxy: ProxyControlState,
    #[serde(default)]
    pub tun: ProxyControlState,
    #[serde(default)]
    pub core_running: bool,
    #[serde(default)]
    pub profile_selected: bool,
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
pub struct EncryptedBackupBundle {
    pub version: u32,
    pub encrypted: bool,
    pub kdf: String,
    pub iterations: u32,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BackupEnvelope {
    Legacy(Box<BackupBundle>),
    Encrypted(EncryptedBackupBundle),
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeoFileInfo {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub present: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub backup: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeoStatus {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub all_present: bool,
    #[serde(default)]
    pub files: Vec<GeoFileInfo>,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeoUpdateResult {
    pub status: GeoStatus,
    #[serde(default)]
    pub updated: Vec<String>,
}
