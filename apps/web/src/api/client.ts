import type {
  ApiErrorBody,
  AppConfig,
  AuthLoginRequest,
  AuthLoginResult,
  AuthPasswordChangeRequest,
  AuthRevokeResult,
  AuthSessions,
  AuthSetupRequest,
  AuthStatus,
  ConfigUpdateResult,
  CoreInstallRequest,
  CoreRollbackRequest,
  CoreStatus,
  CoreUpdateStatus,
  DaemonEvent,
  DaemonStatus,
  HelperStatus,
  GeoStatus,
  GeoUpdateResult,
  Profile,
  ProfileContent,
  ProfileCreateRequest,
  ProfileImportRequest,
  ProfileImportResult,
  ProfileUpdateRequest,
  ProxyControlsStatus,
  RenderResult,
  Rule,
  RulesUpdateRequest,
  RuntimeCloseResult,
  RuntimeConnections,
  RuntimeDelayNode,
  RuntimeDelayRequest,
  RuntimeDelayResult,
  RuntimeHealth,
  RuntimeIpInfo,
  RuntimeLogEntry,
  RuntimeMode,
  RuntimeProxies,
  RuntimeProviderRefreshRequest,
  RuntimeProviders,
  RuntimeRules,
  RuntimeSelectionResult,
  RuntimeTraffic,
  RuntimeVersion,
  SubscriptionUpdateResult,
  SystemProxyConfig,
  TunConfig,
  TunPermissionStatus,
  UpdateStatus,
  WebDavConfig,
} from "./types";

export const SESSION_KEY = "relaydeck.session";

export class ApiError extends Error {
  readonly code: ApiErrorBody["code"] | "network";
  readonly status: number;
  readonly details?: unknown;

  constructor(
    code: ApiErrorBody["code"] | "network",
    message: string,
    status = 0,
    details?: unknown,
  ) {
    super(message);
    this.name = "ApiError";
    this.code = code;
    this.status = status;
    this.details = details;
  }
}

function isTauri() {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>)
  );
}

function apiBase() {
  const configured = import.meta.env.VITE_DAEMON_URL as string | undefined;
  if (configured) return configured.replace(/\/$/, "");
  return isTauri() ? "http://127.0.0.1:6170" : "";
}

function sleep(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    if (signal.aborted) {
      resolve();
      return;
    }
    const timer = window.setTimeout(resolve, ms);
    signal.addEventListener(
      "abort",
      () => {
        window.clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
  });
}

class ApiClient {
  onUnauthorized: (() => void) | null = null;

  getSession() {
    return localStorage.getItem(SESSION_KEY);
  }

  setSession(token: string) {
    localStorage.setItem(SESSION_KEY, token);
  }

  clearSession() {
    localStorage.removeItem(SESSION_KEY);
  }

  private headers(extra?: HeadersInit) {
    const headers = new Headers(extra);
    const token = this.getSession();
    if (token) headers.set("Authorization", `Bearer ${token}`);
    if (!headers.has("Content-Type")) headers.set("Content-Type", "application/json");
    return headers;
  }

  private async request<T>(
    path: string,
    init: RequestInit = {},
    options: { handleUnauthorized?: boolean } = {},
  ): Promise<T> {
    let response: Response;
    try {
      response = await fetch(`${apiBase()}${path}`, {
        ...init,
        headers: this.headers(init.headers),
      });
    } catch (error) {
      throw new ApiError(
        "network",
        error instanceof Error ? error.message : "daemon unreachable",
      );
    }
    if (response.status === 401 && options.handleUnauthorized !== false) {
      this.onUnauthorized?.();
      throw new ApiError("unauthorized", "session is missing or expired", 401);
    }
    if (!response.ok) {
      const body = (await response.json().catch(() => null)) as ApiErrorBody | null;
      throw new ApiError(
        body?.code ?? "internal",
        body?.message ?? `request failed with HTTP ${response.status}`,
        response.status,
        body?.details,
      );
    }
    if (response.status === 204) return undefined as T;
    const text = await response.text();
    if (!text) return undefined as T;
    return JSON.parse(text) as T;
  }

  status() {
    return this.request<DaemonStatus>("/api/v1/status");
  }

  authStatus() {
    return this.request<AuthStatus>("/api/v1/auth/status", {}, {
      handleUnauthorized: false,
    });
  }

  setup(request: AuthSetupRequest) {
    return this.request<AuthLoginResult>(
      "/api/v1/auth/setup",
      {
        method: "POST",
        body: JSON.stringify(request),
      },
      { handleUnauthorized: false },
    );
  }

  login(request: AuthLoginRequest) {
    return this.request<AuthLoginResult>(
      "/api/v1/auth/login",
      {
        method: "POST",
        body: JSON.stringify(request),
      },
      { handleUnauthorized: false },
    );
  }

  logout() {
    return this.request<AuthRevokeResult>("/api/v1/auth/logout", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  changePassword(request: AuthPasswordChangeRequest) {
    return this.request<AuthStatus>("/api/v1/auth/password", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  authSessions() {
    return this.request<AuthSessions>("/api/v1/auth/sessions");
  }

  revokeSession(id: string) {
    return this.request<AuthRevokeResult>(
      `/api/v1/auth/sessions/${encodeURIComponent(id)}`,
      { method: "DELETE" },
    );
  }

  revokeOtherSessions() {
    return this.request<AuthRevokeResult>("/api/v1/auth/sessions/revoke-others", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  config() {
    return this.request<AppConfig>("/api/v1/config");
  }

  updateConfig(config: AppConfig) {
    return this.request<ConfigUpdateResult>("/api/v1/config", {
      method: "PUT",
      body: JSON.stringify(config),
    });
  }

  renderConfig(profileId?: string) {
    return this.request<RenderResult>("/api/v1/config/render", {
      method: "POST",
      body: JSON.stringify({ profile_id: profileId ?? null, include_content: true }),
    });
  }

  profiles() {
    return this.request<Profile[]>("/api/v1/profiles");
  }

  createProfile(request: ProfileCreateRequest) {
    return this.request<Profile>("/api/v1/profiles", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  importProfile(request: ProfileImportRequest) {
    return this.request<ProfileImportResult>("/api/v1/profiles/import", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  deleteProfile(id: string) {
    return this.request<void>(`/api/v1/profiles/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  }

  selectProfile(id: string) {
    return this.request<{ selected: string }>(
      `/api/v1/profiles/${encodeURIComponent(id)}/select`,
      { method: "POST", body: JSON.stringify({}) },
    );
  }

  profileContent(id: string) {
    return this.request<ProfileContent>(
      `/api/v1/profiles/${encodeURIComponent(id)}/content`,
    );
  }

  updateProfileContent(id: string, content: string) {
    return this.request<ProfileContent>(
      `/api/v1/profiles/${encodeURIComponent(id)}/content`,
      { method: "PUT", body: JSON.stringify({ content }) },
    );
  }

  updateProfile(request: ProfileUpdateRequest) {
    return this.request<Profile>(
      `/api/v1/profiles/${encodeURIComponent(request.id)}/update`,
      { method: "PUT", body: JSON.stringify(request) },
    );
  }

  updateSubscription(id: string) {
    return this.request<SubscriptionUpdateResult>(
      `/api/v1/subscriptions/${encodeURIComponent(id)}/update`,
      { method: "POST", body: JSON.stringify({}) },
    );
  }

  updateAllSubscriptions() {
    return this.request<SubscriptionUpdateResult[]>("/api/v1/subscriptions/update", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  rules() {
    return this.request<Rule[]>("/api/v1/rules");
  }

  updateRules(request: RulesUpdateRequest) {
    return this.request<Rule[]>("/api/v1/rules", {
      method: "PUT",
      body: JSON.stringify(request),
    });
  }

  coreStart() {
    return this.request<CoreStatus>("/api/v1/core/start", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  coreStop() {
    return this.request<CoreStatus>("/api/v1/core/stop", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  coreReload() {
    return this.request<CoreStatus>("/api/v1/core/reload", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  coreUpdateStatus() {
    return this.request<CoreUpdateStatus>("/api/v1/core/update");
  }

  checkCoreUpdate() {
    return this.request<CoreUpdateStatus>("/api/v1/core/update/check", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  installCore(request: CoreInstallRequest) {
    return this.request<CoreUpdateStatus>("/api/v1/core/install", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  rollbackCore(request: CoreRollbackRequest) {
    return this.request<CoreUpdateStatus>("/api/v1/core/rollback", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  tunPermission() {
    return this.request<TunPermissionStatus>("/api/v1/core/tun-permission");
  }

  runtimeVersion() {
    return this.request<RuntimeVersion>("/api/v1/runtime/version");
  }

  runtimeHealth() {
    return this.request<RuntimeHealth>("/api/v1/runtime/health");
  }

  runtimeIpInfo() {
    return this.request<RuntimeIpInfo>("/api/v1/runtime/ip-info");
  }

  runtimeProxies() {
    return this.request<RuntimeProxies>("/api/v1/runtime/proxies");
  }

  runtimeRules() {
    return this.request<RuntimeRules>("/api/v1/runtime/rules");
  }

  selectRuntimeProxy(group: string, name: string) {
    return this.request<RuntimeSelectionResult>("/api/v1/runtime/proxies/select", {
      method: "POST",
      body: JSON.stringify({ group, name }),
    });
  }

  runtimeDelay(request: RuntimeDelayRequest) {
    return this.request<RuntimeDelayResult>("/api/v1/runtime/delay", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  async runtimeDelayStream(
    request: RuntimeDelayRequest,
    onNode: (node: RuntimeDelayNode) => void,
    signal: AbortSignal,
  ): Promise<RuntimeDelayResult> {
    let response: Response;
    try {
      response = await fetch(`${apiBase()}/api/v1/runtime/delay/stream`, {
        method: "POST",
        headers: this.headers(),
        body: JSON.stringify(request),
        signal,
      });
    } catch (error) {
      if (signal.aborted) throw error;
      throw new ApiError(
        "network",
        error instanceof Error ? error.message : "daemon unreachable",
      );
    }
    if (response.status === 401) {
      this.onUnauthorized?.();
      throw new ApiError("unauthorized", "session is missing or expired", 401);
    }
    if (!response.ok) {
      const body = (await response.json().catch(() => null)) as ApiErrorBody | null;
      throw new ApiError(
        body?.code ?? "internal",
        body?.message ?? `request failed with HTTP ${response.status}`,
        response.status,
        body?.details,
      );
    }
    if (!response.body) {
      throw new ApiError(
        "internal",
        "delay stream returned no body",
        response.status,
      );
    }

    const outcome: {
      result: RuntimeDelayResult | null;
      error: ApiError | null;
    } = { result: null, error: null };
    const handleChunk = (chunk: string) => {
      this.parseSseChunk(chunk, (event, data) => {
        if (event === "delay") {
          onNode(JSON.parse(data) as RuntimeDelayNode);
          return;
        }
        if (event === "done") {
          outcome.result = JSON.parse(data) as RuntimeDelayResult;
          return;
        }
        if (event === "error") {
          const body = JSON.parse(data) as ApiErrorBody;
          outcome.error = new ApiError(
            body.code ?? "internal",
            body.message ?? "delay stream failed",
            response.status,
            body.details,
          );
        }
      });
    };

    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        buffer = buffer.replace(/\r\n/g, "\n");
        let index = buffer.indexOf("\n\n");
        while (index >= 0) {
          const chunk = buffer.slice(0, index);
          buffer = buffer.slice(index + 2);
          handleChunk(chunk);
          index = buffer.indexOf("\n\n");
        }
        if (outcome.result || outcome.error) {
          await reader.cancel().catch(() => undefined);
          break;
        }
      }
      if (buffer.trim() && !outcome.result && !outcome.error) {
        handleChunk(buffer);
      }
    } catch (error) {
      if (signal.aborted) throw error;
      throw new ApiError(
        "network",
        error instanceof Error ? error.message : "delay stream interrupted",
      );
    }
    if (outcome.error) throw outcome.error;
    if (!outcome.result) {
      throw new ApiError(
        "internal",
        "delay stream ended without a final result",
      );
    }
    return outcome.result;
  }

  runtimeProviders() {
    return this.request<RuntimeProviders>("/api/v1/runtime/providers");
  }

  refreshRuntimeProvider(request: RuntimeProviderRefreshRequest) {
    return this.request<RuntimeProviders>("/api/v1/runtime/providers/refresh", {
      method: "POST",
      body: JSON.stringify(request),
    });
  }

  runtimeMode() {
    return this.request<RuntimeMode>("/api/v1/runtime/mode");
  }

  setRuntimeMode(mode: string) {
    return this.request<RuntimeMode>("/api/v1/runtime/mode", {
      method: "PUT",
      body: JSON.stringify({ mode }),
    });
  }

  runtimeConnections() {
    return this.request<RuntimeConnections>("/api/v1/runtime/connections");
  }

  closeRuntimeConnection(id: string) {
    return this.request<RuntimeCloseResult>(
      `/api/v1/runtime/connections/${encodeURIComponent(id)}`,
      { method: "DELETE" },
    );
  }

  closeAllRuntimeConnections() {
    return this.request<RuntimeCloseResult>("/api/v1/runtime/connections", {
      method: "DELETE",
    });
  }

  tun() {
    return this.request<TunConfig>("/api/v1/tun");
  }

  updateTun(enabled: boolean, config: TunConfig) {
    return this.request<TunConfig>("/api/v1/tun", {
      method: "PUT",
      body: JSON.stringify({ enabled, config }),
    });
  }

  systemProxy() {
    return this.request<SystemProxyConfig>("/api/v1/system-proxy");
  }

  updateSystemProxy(enabled: boolean, config: SystemProxyConfig) {
    return this.request<SystemProxyConfig>("/api/v1/system-proxy", {
      method: "PUT",
      body: JSON.stringify({ enabled, config }),
    });
  }

  proxyControls() {
    return this.request<ProxyControlsStatus>("/api/v1/proxy-controls");
  }

  webdav() {
    return this.request<WebDavConfig>("/api/v1/webdav");
  }

  updateWebdav(config: WebDavConfig) {
    return this.request<WebDavConfig>("/api/v1/webdav", {
      method: "PUT",
      body: JSON.stringify(config),
    });
  }

  webdavBackup(dryRun = false) {
    return this.request<Record<string, unknown>>("/api/v1/webdav/backup", {
      method: "POST",
      body: JSON.stringify({ dry_run: dryRun }),
    });
  }

  webdavRestore(dryRun = false) {
    return this.request<Record<string, unknown>>("/api/v1/webdav/restore", {
      method: "POST",
      body: JSON.stringify({ dry_run: dryRun }),
    });
  }

  updateStatus() {
    return this.request<UpdateStatus>("/api/v1/updates");
  }

  checkUpdate() {
    return this.request<UpdateStatus>("/api/v1/updates/check", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  applyUpdate() {
    return this.request<UpdateStatus>("/api/v1/updates/apply", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  installUpdate() {
    return this.request<UpdateStatus>("/api/v1/updates/install", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  rollbackUpdate() {
    return this.request<UpdateStatus>("/api/v1/updates/rollback", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  geoStatus() {
    return this.request<GeoStatus>("/api/v1/geo");
  }

  updateGeo() {
    return this.request<GeoUpdateResult>("/api/v1/geo/update", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  rollbackGeo() {
    return this.request<GeoStatus>("/api/v1/geo/rollback", {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  helper() {
    return this.request<HelperStatus>("/api/v1/helper");
  }

  async streamEvents(
    onEvent: (event: DaemonEvent) => void,
    signal: AbortSignal,
    onConnection: (connected: boolean) => void,
  ) {
    let delay = 1000;
    while (!signal.aborted) {
      try {
        const token = this.getSession();
        const response = await fetch(`${apiBase()}/api/v1/events`, {
          headers: token ? { Authorization: `Bearer ${token}` } : undefined,
          signal,
        });
        if (response.status === 401) {
          this.onUnauthorized?.();
          return;
        }
        if (!response.ok || !response.body) {
          throw new Error(`SSE failed with HTTP ${response.status}`);
        }
        onConnection(true);
        delay = 1000;
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (!signal.aborted) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          buffer = buffer.replace(/\r\n/g, "\n");
          let index = buffer.indexOf("\n\n");
          while (index >= 0) {
            const chunk = buffer.slice(0, index);
            buffer = buffer.slice(index + 2);
            this.parseEventChunk(chunk, onEvent);
            index = buffer.indexOf("\n\n");
          }
        }
      } catch (error) {
        if (signal.aborted) return;
        onConnection(false);
        if (error instanceof ApiError && error.code === "unauthorized") return;
        await sleep(delay, signal);
        delay = Math.min(delay * 2, 15000);
      }
    }
  }

  async streamRuntimeTraffic(
    onTraffic: (traffic: RuntimeTraffic) => void,
    signal: AbortSignal,
    onConnection: (connected: boolean) => void,
  ) {
    await this.streamJsonSse(
      "/api/v1/runtime/traffic",
      (event, data) => {
        if (event === "traffic") onTraffic(JSON.parse(data) as RuntimeTraffic);
      },
      signal,
      onConnection,
    );
  }

  async streamRuntimeLogs(
    level: string,
    onLog: (entry: RuntimeLogEntry) => void,
    signal: AbortSignal,
    onConnection: (connected: boolean) => void,
  ) {
    await this.streamJsonSse(
      `/api/v1/runtime/logs?level=${encodeURIComponent(level)}`,
      (event, data) => {
        if (event === "log") onLog(JSON.parse(data) as RuntimeLogEntry);
      },
      signal,
      onConnection,
    );
  }

  private async streamJsonSse(
    path: string,
    onData: (event: string, data: string) => void,
    signal: AbortSignal,
    onConnection: (connected: boolean) => void,
  ) {
    let delay = 1000;
    while (!signal.aborted) {
      try {
        const token = this.getSession();
        const response = await fetch(`${apiBase()}${path}`, {
          headers: token ? { Authorization: `Bearer ${token}` } : undefined,
          signal,
        });
        if (response.status === 401) {
          this.onUnauthorized?.();
          return;
        }
        if (!response.ok || !response.body) {
          throw new Error(`SSE failed with HTTP ${response.status}`);
        }
        onConnection(true);
        delay = 1000;
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (!signal.aborted) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          buffer = buffer.replace(/\r\n/g, "\n");
          let index = buffer.indexOf("\n\n");
          while (index >= 0) {
            const chunk = buffer.slice(0, index);
            buffer = buffer.slice(index + 2);
            this.parseSseChunk(chunk, onData);
            index = buffer.indexOf("\n\n");
          }
        }
      } catch (error) {
        if (signal.aborted) return;
        onConnection(false);
        if (error instanceof ApiError && error.code === "unauthorized") return;
        await sleep(delay, signal);
        delay = Math.min(delay * 2, 15000);
      }
    }
  }

  private parseSseChunk(chunk: string, onData: (event: string, data: string) => void) {
    let kind = "message";
    const data: string[] = [];
    for (const line of chunk.split("\n")) {
      if (line.startsWith("event:")) {
        kind = line.slice(6).trim();
      } else if (line.startsWith("data:")) {
        data.push(line.slice(5).trimStart());
      }
    }
    if (data.length) onData(kind, data.join("\n"));
  }

  private parseEventChunk(chunk: string, onEvent: (event: DaemonEvent) => void) {
    let kind = "message";
    const data: string[] = [];
    for (const line of chunk.split("\n")) {
      if (line.startsWith("event:")) {
        kind = line.slice(6).trim();
      } else if (line.startsWith("data:")) {
        data.push(line.slice(5).trimStart());
      }
    }
    if (!data.length) return;
    try {
      const parsed = JSON.parse(data.join("\n")) as Omit<DaemonEvent, "kind">;
      onEvent({ ...parsed, kind });
    } catch {
      onEvent({
        sequence: 0,
        kind,
        timestamp: new Date().toISOString(),
        payload: data.join("\n"),
      });
    }
  }
}

export const api = new ApiClient();
