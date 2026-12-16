export type CoreKind = "mihomo" | "fake";
export type CoreState = "stopped" | "starting" | "running" | "stopping" | "failed";
export type ProfileKind = "local" | "subscription" | "merge" | "script";
export type SystemProxyMode = "manual" | "auto";
export type SystemProxyBackend = "auto" | "gnome" | "kde";
export type UpdateState =
  | "idle"
  | "checking"
  | "available"
  | "downloading"
  | "ready"
  | "up_to_date"
  | "failed";
export type ErrorCode =
  | "bad_request"
  | "unauthorized"
  | "forbidden"
  | "not_found"
  | "conflict"
  | "unavailable"
  | "internal"
  | "core"
  | "privileged"
  | "update";

export interface ApiErrorBody {
  code: ErrorCode;
  message: string;
  details?: unknown;
}

export interface CoreConfig {
  kind: CoreKind;
  managed: boolean;
  channel: string;
  manifest_url: string;
  auto_install: boolean;
  binary: string;
  api_port: number;
  api_host: string;
  api_secret: string;
  unix_socket: string | null;
  auto_start: boolean;
  auto_restart: boolean;
  auto_close_connection: boolean;
  auto_switch_selector_group: boolean;
  validate_config: boolean;
  args: string[];
}

export interface DnsFallbackFilter {
  geoip: boolean;
  geoip_code: string;
  ipcidr: string[];
  domain: string[];
}

export interface DnsConfig {
  enabled: boolean;
  listen: string;
  ipv6: boolean;
  enhanced_mode: string;
  fake_ip_range: string;
  fake_ip_range6: string;
  fake_ip_filter_mode: string;
  prefer_h3: boolean;
  fake_ip_filter: string[];
  default_nameserver: string[];
  nameserver: string[];
  fallback: string[];
  fallback_filter: DnsFallbackFilter;
  nameserver_policy: Record<string, string[]>;
  use_hosts: boolean;
  use_system_hosts: boolean;
  respect_rules: boolean;
  proxy_server_nameserver: string[];
  direct_nameserver: string[];
  direct_nameserver_follow_policy: boolean;
}

export interface GeoConfig {
  enabled: boolean;
  geoip_url: string;
  geosite_url: string;
  mmdb_url: string;
  asn_url: string;
}

export interface NetworkConfig {
  mixed_port: number;
  socks_port: number;
  http_port: number;
  allow_lan: boolean;
  ipv6: boolean;
  mode: string;
  log_level: string;
  unified_delay: boolean;
  external_controller: boolean;
}

export interface TunConfig {
  enabled: boolean;
  stack: string;
  device: string;
  auto_route: boolean;
  strict_route: boolean;
  dns_hijack: boolean;
  auto_redirect: boolean;
  auto_detect_interface: boolean;
  route_exclude_address: string[];
  mtu: number;
}

export interface SystemProxyConfig {
  enabled: boolean;
  mode: SystemProxyMode;
  backend: SystemProxyBackend;
  bypass: string[];
  http_proxy: string;
  https_proxy: string;
  pac_content: string;
  guard_enabled: boolean;
  guard_interval_secs: number;
  use_default_bypass: boolean;
}

export interface ProxyControlState {
  configured: boolean;
  applied: boolean;
  last_error: string | null;
}

export interface ProxyControlsStatus {
  system_proxy: ProxyControlState;
  tun: ProxyControlState;
  core_running: boolean;
  profile_selected: boolean;
}

export interface WebConfig {
  bind: string;
  port: number;
  allowed_origins: string[];
  enabled: boolean;
}

export interface AuthStatus {
  configured: boolean;
  authenticated: boolean;
}

export interface AuthSetupRequest {
  password: string;
  device_name?: string | null;
}

export interface AuthLoginRequest {
  password: string;
  device_name?: string | null;
}

export interface AuthPasswordChangeRequest {
  current_password: string;
  new_password: string;
}

export interface AuthSessionInfo {
  id: string;
  device_name: string;
  created_at: string;
  last_seen_at: string;
  expires_at: string;
  current: boolean;
}

export interface AuthSessions {
  sessions: AuthSessionInfo[];
}

export interface AuthLoginResult {
  token: string;
  session: AuthSessionInfo;
}

export interface AuthRevokeRequest {
  id: string;
}

export interface AuthRevokeResult {
  revoked: number;
  current: boolean;
}

export interface WebDavConfig {
  enabled: boolean;
  url: string;
  username: string;
  password: string;
  remote_dir: string;
  auto_backup: boolean;
  auto_backup_interval_hours: number;
  auto_backup_on_change: boolean;
  auto_backup_keep: number;
  backup_passphrase: string;
  backup_kdf_iterations: number;
}

export interface UpdateConfig {
  enabled: boolean;
  channel: string;
  manifest_url: string;
  auto_check: boolean;
  auto_install: boolean;
  auto_restart: boolean;
  public_key: string;
}

export interface Rule {
  id: string;
  value: string;
  enabled: boolean;
}

export interface RulesConfig {
  mode: string;
  rules: Rule[];
  prepend: Rule[];
  append: Rule[];
  delete: string[];
}

export interface RulesUpdateRequest {
  rules: Rule[];
  prepend: Rule[];
  append: Rule[];
  delete: string[];
}

export interface Profile {
  id: string;
  name: string;
  kind: ProfileKind;
  url: string | null;
  file: string | null;
  updated_at: string | null;
  etag: string | null;
  last_modified: string | null;
  interval_minutes: number;
  auto_update: boolean;
  selected: boolean;
  subscription_userinfo: string | null;
}

export interface AppConfig {
  version: number;
  core: CoreConfig;
  network: NetworkConfig;
  dns: DnsConfig;
  tun: TunConfig;
  geo: GeoConfig;
  system_proxy: SystemProxyConfig;
  web: WebConfig;
  webdav: WebDavConfig;
  updates: UpdateConfig;
  rules: RulesConfig;
  profiles: Profile[];
  active_profile: string | null;
  last_subscription_update: string | null;
  [key: string]: unknown;
}

export interface CoreStatus {
  state: CoreState;
  kind: CoreKind;
  binary: string | null;
  managed: boolean;
  channel: string;
  pid: number | null;
  version: string | null;
  message: string;
  last_error: string | null;
}

export interface CoreVersionInfo {
  version: string;
  path: string;
  active: boolean;
  size: number;
}

export interface CoreUpdateStatus {
  state: UpdateState;
  managed: boolean;
  channel: string;
  source: string;
  binary: string | null;
  current_version: string | null;
  available_version: string | null;
  last_checked: string | null;
  error: string | null;
  versions: CoreVersionInfo[];
}

export interface CoreInstallRequest {
  version?: string | null;
  force: boolean;
}

export interface CoreRollbackRequest {
  version?: string | null;
}

export interface TunPermissionStatus {
  binary: string | null;
  root: boolean;
  cap_net_admin: boolean;
  cap_net_raw: boolean;
  supported: boolean;
  command: string | null;
  message: string;
}

export interface OnboardingStep {
  id: string;
  title: string;
  done: boolean;
  hint: string;
}

export interface OnboardingStatus {
  completed: boolean;
  steps: OnboardingStep[];
}

export interface WebRuntimeStatus {
  enabled: boolean;
  bind: string;
  port: number;
  url: string;
}

export interface DaemonStatus {
  daemon_version: string;
  protocol: number;
  pid: number;
  uptime_secs: number;
  config_path: string;
  data_dir: string;
  socket_path: string;
  web: WebRuntimeStatus;
  core: CoreStatus;
  profile_count: number;
  active_profile: string | null;
  last_error: string | null;
  last_apply: ApplyReport | null;
  onboarding: OnboardingStatus;
}

export type ConfigEffectKind =
  | "immediate"
  | "core_reload"
  | "core_restart"
  | "daemon_restart";

export interface ConfigEffect {
  field: string;
  effect: ConfigEffectKind;
}

export interface ConfigUpdateResult {
  config: AppConfig;
  effects: ConfigEffect[];
  applied: string[];
  restart_required: string[];
}

export interface ApplyReport {
  operation: string;
  effects: ConfigEffect[];
  applied: string[];
  restart_required: string[];
  at: string;
}

export interface RuntimeHealth {
  ready: boolean;
  version: string | null;
  mode: string | null;
  error: string | null;
}

export interface RuntimeIpInfo {
  ip: string;
  country_code: string;
  country: string;
  region: string;
  city: string;
  asn: string;
  organization: string;
  asn_organization: string;
  longitude: number | null;
  latitude: number | null;
  timezone: string;
}

export interface HelperStatus {
  available: boolean;
  socket_path: string;
  tun_supported: boolean;
  system_proxy_supported: boolean;
  message: string;
}

export interface UpdateStatus {
  state: UpdateState;
  current_version: string;
  available_version: string | null;
  channel: string;
  download_url: string | null;
  package_kind: string;
  sha256: string | null;
  notes: string | null;
  last_checked: string | null;
  error: string | null;
  staged_path: string | null;
  backup_path: string | null;
  restart_required: boolean;
}

export interface ProfileContent {
  id: string;
  content: string;
}

export interface RenderResult {
  profile_id: string;
  profile_name: string;
  yaml: string;
  warnings: string[];
}

export interface SubscriptionUpdateResult {
  profile_id: string;
  profile_name: string;
  bytes: number;
  updated_at: string;
  subscription_userinfo: string | null;
}

export interface DaemonEvent {
  sequence: number;
  kind: string;
  timestamp: string;
  payload: unknown;
}

export interface ProfileCreateRequest {
  name: string;
  kind: ProfileKind;
  url?: string;
  content?: string;
  interval_minutes?: number;
}

export interface ProfileImportRequest {
  name?: string | null;
  url: string;
  interval_minutes?: number | null;
  select: boolean;
  start_core: boolean;
}

export interface ProfileImportResult {
  profile: Profile;
  update: SubscriptionUpdateResult;
  selected: boolean;
  core_started: boolean;
  warnings: string[];
}

export interface ProfileUpdateRequest {
  id: string;
  name?: string;
  url?: string;
  interval_minutes?: number;
  auto_update?: boolean;
}

export interface RuntimeProxyHistory {
  time: string;
  delay: number;
}

export interface RuntimeProxyNode {
  name: string;
  type: string;
  now: string | null;
  all: string[];
  history: RuntimeProxyHistory[];
  hidden: boolean;
  test_url: string | null;
  udp: boolean;
  xudp: boolean;
  tfo: boolean;
  icon: string | null;
}

export interface RuntimeProxyGroup {
  name: string;
  kind: string;
  now: string | null;
  members: string[];
  hidden: boolean;
}

export interface RuntimeProxies {
  version: string | null;
  mode: string;
  groups: RuntimeProxyGroup[];
  nodes: Record<string, RuntimeProxyNode>;
  global: RuntimeProxyGroup | null;
}

export interface RuntimeRule {
  type: string;
  payload: string;
  proxy: string;
}

export interface RuntimeRules {
  rules: RuntimeRule[];
}

export interface RuntimeConnectionMetadata {
  network: string;
  type: string;
  sourceIp: string;
  destinationIp: string;
  sourcePort: string;
  destinationPort: string;
  host: string;
  dnsMode: string;
  processPath: string;
}

export interface RuntimeConnection {
  id: string;
  metadata: RuntimeConnectionMetadata;
  upload: number;
  download: number;
  start: string;
  chains: string[];
  rule: string;
  rulePayload: string;
}

export interface RuntimeConnections {
  downloadTotal: number;
  uploadTotal: number;
  memory: number;
  connections: RuntimeConnection[];
  closed: RuntimeConnection[];
}

export interface RuntimeDelayRequest {
  name: string;
  group: boolean;
  url?: string | null;
  timeout_ms?: number | null;
}

export interface RuntimeDelayNode {
  name: string;
  delay: number;
  error: string | null;
}

export interface RuntimeDelayResult {
  name: string;
  delay: number;
  error: string | null;
  results: RuntimeDelayNode[];
}

export interface RuntimeProvider {
  name: string;
  kind: string;
  vehicle_type: string;
  updated_at: string | null;
  item_count: number;
}

export interface RuntimeProviders {
  proxies: RuntimeProvider[];
  rules: RuntimeProvider[];
}

export interface RuntimeProviderRefreshRequest {
  kind: string;
  name: string;
}

export interface RuntimeMode {
  mode: string;
}

export interface RuntimeVersion {
  version: string;
  meta: boolean;
}

export interface RuntimeTraffic {
  up: number;
  down: number;
}

export interface RuntimeLogEntry {
  type: string;
  payload: string;
}

export interface RuntimeSelectRequest {
  group: string;
  name: string;
}

export interface RuntimeSelectionResult {
  group: string;
  name: string;
  followed_group: string | null;
  closed_connections: number;
  persisted: boolean;
}

export interface RuntimeCloseResult {
  closed: number;
}

export interface GeoFileInfo {
  name: string;
  path: string;
  present: boolean;
  size: number;
  updated_at: string | null;
  backup: boolean;
}

export interface GeoStatus {
  enabled: boolean;
  all_present: boolean;
  files: GeoFileInfo[];
  message: string;
}

export interface GeoUpdateResult {
  status: GeoStatus;
  updated: string[];
}
