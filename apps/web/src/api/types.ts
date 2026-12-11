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
  mtu: number;
}

export interface SystemProxyConfig {
  enabled: boolean;
  mode: SystemProxyMode;
  backend: SystemProxyBackend;
  bypass: string[];
  http_proxy: string;
  https_proxy: string;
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
}

export interface UpdateConfig {
  enabled: boolean;
  channel: string;
  manifest_url: string;
  auto_check: boolean;
  auto_install: boolean;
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
