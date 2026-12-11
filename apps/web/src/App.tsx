import { useCallback, useEffect, useRef, useState } from "react";
import { api, ApiError } from "./api/client";
import type {
  AppConfig,
  DaemonEvent,
  DaemonStatus,
  HelperStatus,
  Profile,
  UpdateStatus,
} from "./api/types";
import { LoginScreen } from "./components/LoginScreen";
import { ProfilesPage } from "./components/ProfilesPage";
import { RulesPage } from "./components/RulesPage";
import { SettingsPage } from "./components/SettingsPage";
import { StatusPage } from "./components/StatusPage";
import {
  Badge,
  ErrorBanner,
  NoticeBanner,
  Spinner,
  coreTone,
} from "./components/ui";

type Page = "overview" | "profiles" | "rules" | "settings";

const pageTitles: Record<Page, { label: string; hint: string }> = {
  overview: { label: "概览", hint: "daemon 与 core 状态" },
  profiles: { label: "Profiles", hint: "订阅与本地配置" },
  rules: { label: "规则", hint: "规则顺序与启用状态" },
  settings: { label: "设置", hint: "TUN / 代理 / WebDAV / 更新" },
};

function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error ? error.message : "操作失败";
}

export default function App() {
  const [token, setToken] = useState<string | null>(
    () => api.bootstrapFromUrl() ?? api.getToken(),
  );
  const [loginBusy, setLoginBusy] = useState(false);
  const [loginError, setLoginError] = useState<string | null>(null);
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [helper, setHelper] = useState<HelperStatus | null>(null);
  const [updateStatus, setUpdateStatus] = useState<UpdateStatus | null>(null);
  const [events, setEvents] = useState<DaemonEvent[]>([]);
  const [sseConnected, setSseConnected] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [page, setPage] = useState<Page>("overview");
  const [notice, setNotice] = useState<{ kind: "ok" | "error"; text: string } | null>(
    null,
  );
  const noticeTimer = useRef<number | null>(null);

  const showNotice = useCallback((text: string) => {
    setNotice({ kind: "ok", text });
  }, []);

  const showError = useCallback((text: string) => {
    setNotice({ kind: "error", text });
  }, []);

  useEffect(() => {
    if (!notice) return;
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 5000);
    return () => {
      if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    };
  }, [notice]);

  const refresh = useCallback(async () => {
    try {
      const [nextStatus, nextConfig, nextProfiles, nextHelper, nextUpdate] =
        await Promise.all([
          api.status(),
          api.config(),
          api.profiles(),
          api.helper(),
          api.updateStatus(),
        ]);
      setStatus(nextStatus);
      setConfig(nextConfig);
      setProfiles(nextProfiles);
      setHelper(nextHelper);
      setUpdateStatus(nextUpdate);
      setLoadError(null);
    } catch (error) {
      setLoadError(errorMessage(error));
    }
  }, []);

  useEffect(() => {
    api.onUnauthorized = () => {
      api.clearToken();
      setToken(null);
      setLoginError("访问 token 已失效，请重新输入。");
    };
    return () => {
      api.onUnauthorized = null;
    };
  }, []);

  useEffect(() => {
    if (!token) return;
    void refresh();
  }, [token, refresh]);

  useEffect(() => {
    if (!token) return;
    const controller = new AbortController();
    let refreshTimer: number | null = null;
    setSseConnected(false);
    void api.streamEvents(
      (event) => {
        setEvents((current) => [...current.slice(-49), event]);
        if (refreshTimer) window.clearTimeout(refreshTimer);
        refreshTimer = window.setTimeout(() => {
          void refresh();
        }, 200);
      },
      controller.signal,
      setSseConnected,
    );
    return () => {
      controller.abort();
      if (refreshTimer) window.clearTimeout(refreshTimer);
    };
  }, [token, refresh]);

  async function login(nextToken: string) {
    setLoginBusy(true);
    setLoginError(null);
    api.setToken(nextToken);
    try {
      await api.status();
      setToken(nextToken);
      setLoadError(null);
      await refresh();
    } catch (error) {
      api.clearToken();
      setLoginError(errorMessage(error));
    } finally {
      setLoginBusy(false);
    }
  }

  function logout() {
    api.clearToken();
    api.onUnauthorized = null;
    setToken(null);
    setStatus(null);
    setConfig(null);
    setProfiles([]);
    setHelper(null);
    setUpdateStatus(null);
    setEvents([]);
    setSseConnected(false);
    setLoadError(null);
    setNotice(null);
  }

  async function runCore(action: "start" | "stop" | "reload") {
    setBusy(action);
    try {
      if (action === "start") await api.coreStart();
      if (action === "stop") await api.coreStop();
      if (action === "reload") await api.coreReload();
      await refresh();
      showNotice(`core ${action} 完成`);
    } catch (error) {
      showError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  if (!token) {
    return (
      <LoginScreen
        onSubmit={login}
        error={loginError}
        busy={loginBusy}
      />
    );
  }

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <span className="brand-mark">RD</span>
          <div>
            <strong>RelayDeck</strong>
            <span className="muted">control plane</span>
          </div>
        </div>
        <nav className="nav">
          {(Object.keys(pageTitles) as Page[]).map((key) => (
            <button
              key={key}
              className={`nav-item ${page === key ? "active" : ""}`}
              onClick={() => setPage(key)}
            >
              <span>{pageTitles[key].label}</span>
              <small>{pageTitles[key].hint}</small>
            </button>
          ))}
        </nav>
        <div className="sidebar-foot">
          <div className={`live ${sseConnected ? "on" : "off"}`}>
            <span className="dot" />
            {sseConnected ? "SSE live" : "SSE offline"}
          </div>
          {status && (
            <div className="sidebar-status">
              <Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>
              <span className="mono muted">v{status.daemon_version}</span>
            </div>
          )}
          <button className="btn btn-small btn-ghost" onClick={logout}>
            断开 token
          </button>
        </div>
      </aside>

      <main className="main">
        <header className="topbar">
          <div>
            <span className="eyebrow">RELAYDECK</span>
            <h1>{pageTitles[page].label}</h1>
          </div>
          <div className="topbar-actions">
            {loadError && <span className="error-text">{loadError}</span>}
            <button className="btn btn-small" onClick={() => void refresh()}>
              刷新
            </button>
          </div>
        </header>

        {notice?.kind === "error" && <ErrorBanner message={notice.text} />}
        {notice?.kind === "ok" && <NoticeBanner message={notice.text} />}
        {loadError && !status && <ErrorBanner message={loadError} />}
        {!status && !loadError && <Spinner label="连接 daemon…" />}

        {status && (
          <>
            {page === "overview" && (
              <StatusPage
                status={status}
                config={config}
                profiles={profiles}
                helper={helper}
                updateStatus={updateStatus}
                events={events}
                busy={busy !== null}
                onRefresh={() => void refresh()}
                onCore={runCore}
              />
            )}
            {page === "profiles" && (
              <ProfilesPage
                profiles={profiles}
                config={config}
                onRefresh={refresh}
                onError={showError}
                onNotice={showNotice}
              />
            )}
            {page === "rules" && (
              <RulesPage
                config={config}
                onRefresh={refresh}
                onError={showError}
                onNotice={showNotice}
              />
            )}
            {page === "settings" && config && (
              <SettingsPage
                config={config}
                helper={helper}
                updateStatus={updateStatus}
                onRefresh={refresh}
                onError={showError}
                onNotice={showNotice}
              />
            )}
          </>
        )}
      </main>
    </div>
  );
}
