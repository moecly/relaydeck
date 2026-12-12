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

export interface WebConfig {
  bind: string;
  port: number;
  token: string;
  allowed_origins: string[];
  enabled: boolean;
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
}

export interface AppConfig {
  version: number;
  core: CoreConfig;
  network: NetworkConfig;
  tun: TunConfig;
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
  pid: number | null;
  version: string | null;
  message: string;
  last_error: string | null;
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
