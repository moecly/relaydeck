import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api/client";
import { notify } from "./notifications";
import type {
  AppConfig,
  DaemonEvent,
  DaemonStatus,
  HelperStatus,
  Profile,
  UpdateStatus,
} from "./api/types";
import { LoginScreen } from "./components/LoginScreen";
import { ConfirmDialog } from "./components/Modal";
import { ProfilesPage } from "./components/ProfilesPage";
import { RulesPage } from "./components/RulesPage";
import { RuntimePage } from "./components/RuntimePage";
import { SettingsPage } from "./components/SettingsPage";
import { StatusPage } from "./components/StatusPage";
import { Icon } from "./components/icons";
import type { IconName } from "./components/icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  EmptyState,
  Spinner,
  ThemeToggle,
} from "./components/primitives";
import { coreTone, errorMessage } from "./format";

type Page = "overview" | "runtime" | "profiles" | "rules" | "settings";

const PAGE_ITEMS: Array<{
  key: Page;
  label: string;
  hint: string;
  icon: IconName;
}> = [
  { key: "overview", label: "概览", hint: "daemon 与 core 状态", icon: "overview" },
  { key: "runtime", label: "运行", hint: "代理组、连接、流量与日志", icon: "activity" },
  { key: "profiles", label: "Profiles", hint: "订阅与本地配置", icon: "profiles" },
  { key: "rules", label: "规则", hint: "规则顺序与启用状态", icon: "rules" },
  { key: "settings", label: "设置", hint: "TUN / 代理 / WebDAV / 更新", icon: "settings" },
];

const EMPTY_DIRTY: Record<Page, boolean> = {
  overview: false,
  runtime: false,
  profiles: false,
  rules: false,
  settings: false,
};

type ConfirmState =
  | { kind: "navigate"; page: Page }
  | { kind: "logout" }
  | null;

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
  const [refreshing, setRefreshing] = useState(false);
  const [page, setPage] = useState<Page>("overview");
  const [dirtyByPage, setDirtyByPage] = useState<Record<Page, boolean>>(EMPTY_DIRTY);
  const [confirm, setConfirm] = useState<ConfirmState>(null);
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
    const results = await Promise.allSettled([
      api.status(),
      api.config(),
      api.profiles(),
      api.helper(),
      api.updateStatus(),
    ]);
    const [nextStatus, nextConfig, nextProfiles, nextHelper, nextUpdate] = results;
    if (nextStatus.status === "fulfilled") setStatus(nextStatus.value);
    if (nextConfig.status === "fulfilled") setConfig(nextConfig.value);
    if (nextProfiles.status === "fulfilled") setProfiles(nextProfiles.value);
    if (nextHelper.status === "fulfilled") setHelper(nextHelper.value);
    if (nextUpdate.status === "fulfilled") setUpdateStatus(nextUpdate.value);
    const failed = results.find(
      (result): result is PromiseRejectedResult => result.status === "rejected",
    );
    setLoadError(failed ? errorMessage(failed.reason) : null);
  }, []);

  const manualRefresh = useCallback(async () => {
    setRefreshing(true);
    try {
      await refresh();
    } finally {
      setRefreshing(false);
    }
  }, [refresh]);

  useEffect(() => {
    api.onUnauthorized = () => {
      api.clearToken();
      setToken(null);
      setLoginError("访问 token 已失效，请重新输入。");
      setDirtyByPage({ ...EMPTY_DIRTY });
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
        switch (event.kind) {
          case "update.checked":
            if (
              event.payload &&
              typeof event.payload === "object" &&
              (event.payload as Record<string, unknown>).state === "available"
            ) {
              notify("RelayDeck 有可用更新", "打开设置页检查并下载更新。", "update-available");
            }
            break;
          case "update.ready":
            notify("RelayDeck 更新已下载", "更新已暂存，可在设置页安装。", "update-ready");
            break;
          case "update.installed":
            notify("RelayDeck 更新已安装", "重启 daemon 后生效。", "update-installed");
            break;
          case "core.start_failed":
            notify("RelayDeck 核心启动失败", "打开概览页查看错误详情。", "core-start-failed");
            break;
          case "core.restart_exhausted":
            notify("RelayDeck 核心反复退出", "自动重启已达上限，请检查 mihomo 日志。", "core-restart");
            break;
          case "config.apply_failed":
            notify("RelayDeck 配置应用失败", "配置已保存但内核拒绝应用。", "config-apply");
            break;
          case "system_proxy.guard_failed":
            notify("RelayDeck 系统代理守卫失败", "系统代理可能已被其他程序修改。", "proxy-guard");
            break;
          default:
            break;
        }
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
    } catch (error) {
      api.clearToken();
      setLoginError(errorMessage(error));
    } finally {
      setLoginBusy(false);
    }
  }

  function logout() {
    api.clearToken();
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
    setDirtyByPage({ ...EMPTY_DIRTY });
    setPage("overview");
  }

  async function runCore(action: "start" | "stop" | "reload") {
    setBusy(action);
    try {
      if (action === "start") await api.coreStart();
      if (action === "stop") await api.coreStop();
      if (action === "reload") await api.coreReload();
      await refresh();
      showNotice(
        action === "start" ? "core 已启动" : action === "stop" ? "core 已停止" : "core 已重载",
      );
    } catch (error) {
      showError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  const markDirty = useCallback((target: Page, dirty: boolean) => {
    setDirtyByPage((current) =>
      current[target] === dirty ? current : { ...current, [target]: dirty },
    );
  }, []);

  const dirtyHandlers = useMemo(
    () => ({
      overview: (dirty: boolean) => markDirty("overview", dirty),
      runtime: (dirty: boolean) => markDirty("runtime", dirty),
      profiles: (dirty: boolean) => markDirty("profiles", dirty),
      rules: (dirty: boolean) => markDirty("rules", dirty),
      settings: (dirty: boolean) => markDirty("settings", dirty),
    }),
    [markDirty],
  );

  function navigate(next: Page) {
    if (next === page) return;
    if (dirtyByPage[page]) {
      setConfirm({ kind: "navigate", page: next });
      return;
    }
    setPage(next);
  }

  function requestLogout() {
    if (dirtyByPage[page]) {
      setConfirm({ kind: "logout" });
      return;
    }
    logout();
  }

  function resolveConfirm() {
    if (!confirm) return;
    if (confirm.kind === "navigate") {
      markDirty(page, false);
      setPage(confirm.page);
    } else {
      logout();
    }
    setConfirm(null);
  }

  useEffect(() => {
    function onBeforeUnload(event: BeforeUnloadEvent) {
      if (!Object.values(dirtyByPage).some(Boolean)) return;
      event.preventDefault();
      event.returnValue = "";
    }
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [dirtyByPage]);

  if (!token) {
    return (
      <LoginScreen
        busy={loginBusy}
        error={loginError}
        onSubmit={login}
      />
    );
  }

  const current = PAGE_ITEMS.find((item) => item.key === page) ?? PAGE_ITEMS[0];

  return (
    <div className="app-shell">
      <a className="skip-link" href="#main-content">
        跳到主要内容
      </a>
      <aside className="sidebar">
        <div className="sidebar-brand">
          <span aria-hidden="true" className="brand-mark">
            RD
          </span>
          <span className="brand-copy">
            <strong>RelayDeck</strong>
            <span>control plane</span>
          </span>
        </div>

        <nav aria-label="主导航" className="nav">
          {PAGE_ITEMS.map((item) => (
            <button
              aria-current={page === item.key ? "page" : undefined}
              className="nav-item"
              key={item.key}
              onClick={() => navigate(item.key)}
              type="button"
            >
              <Icon className="nav-icon" name={item.icon} size={17} />
              <span className="nav-copy">
                <span className="nav-label">{item.label}</span>
                <span className="nav-hint">{item.hint}</span>
              </span>
            </button>
          ))}
        </nav>

        <div className="sidebar-footer">
          <div className="connection-row">
            <span className={`live-state ${sseConnected ? "is-on" : ""}`}>
              <span aria-hidden="true" className="live-dot" />
              {sseConnected ? "SSE live" : "SSE offline"}
            </span>
            {status && (
              <span className="core-state">
                <Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>
                <span className="mono">v{status.daemon_version}</span>
              </span>
            )}
          </div>
          <div className="sidebar-actions">
            <ThemeToggle />
            <Button
              aria-label="断开 token"
              icon={<Icon name="logout" size={15} />}
              onClick={requestLogout}
              size="sm"
              variant="ghost"
            >
              <span className="logout-label">断开 token</span>
            </Button>
          </div>
        </div>
      </aside>

      <div className="workspace">
        <header className="topbar">
          <div className="topbar-context">
            <span className="topbar-crumb">控制面 / {current.label}</span>
            <span className="topbar-hint">{current.hint}</span>
          </div>
          <div className="topbar-actions">
            {loadError && (
              <span className="topbar-error" role="status">
                <Icon name="alert" size={14} />
                数据不完整
              </span>
            )}
            <Button
              icon={<Icon name="refresh" size={15} />}
              loading={refreshing}
              onClick={() => void manualRefresh()}
              size="sm"
              variant="secondary"
            >
              刷新
            </Button>
          </div>
        </header>

        <main className="main" id="main-content" tabIndex={-1}>
          <div className="notice-stack">
            {notice?.kind === "error" && (
              <Banner onDismiss={() => setNotice(null)} title="操作失败" tone="danger">
                {notice.text}
              </Banner>
            )}
            {notice?.kind === "ok" && (
              <Banner onDismiss={() => setNotice(null)} tone="success">
                {notice.text}
              </Banner>
            )}
            {loadError && (
              <Banner
                onDismiss={() => setLoadError(null)}
                title={status ? "部分数据刷新失败" : "无法连接 daemon"}
                tone={status ? "warning" : "danger"}
              >
                {loadError}
              </Banner>
            )}
          </div>

          {!status && !loadError && <Spinner label="连接 daemon…" />}
          {!status && loadError && (
            <Card>
              <EmptyState
                action={
                  <Button onClick={() => void manualRefresh()} variant="secondary">
                    重试
                  </Button>
                }
                hint="确认 daemon 正在运行，token 仍然有效，然后重试。"
                icon="server"
                title="控制面暂不可用"
              />
            </Card>
          )}
          {status && (
            <>
              {page === "overview" && (
                <StatusPage
                  busy={busy !== null}
                  config={config}
                  events={events}
                  helper={helper}
                  onCore={runCore}
                  profiles={profiles}
                  status={status}
                  updateStatus={updateStatus}
                />
              )}
              {page === "profiles" && (
                <ProfilesPage
                  config={config}
                  onDirtyChange={dirtyHandlers.profiles}
                  onError={showError}
                  onNotice={showNotice}
                  onRefresh={refresh}
                  profiles={profiles}
                />
              )}
              {page === "runtime" &&
                (config ? (
                  <RuntimePage config={config} onNotice={showNotice} />
                ) : (
                  <Card>
                    <EmptyState
                      action={
                        <Button onClick={() => void manualRefresh()} variant="secondary">
                          重试
                        </Button>
                      }
                      hint="运行时代理数据需要 daemon 返回当前配置。"
                      icon="activity"
                      title="配置尚未加载"
                    />
                  </Card>
                ))}
              {page === "rules" &&
                (config ? (
                  <RulesPage
                    config={config}
                    onDirtyChange={dirtyHandlers.rules}
                    onError={showError}
                    onNotice={showNotice}
                    onRefresh={refresh}
                  />
                ) : (
                  <Card>
                    <EmptyState
                      action={
                        <Button onClick={() => void manualRefresh()} variant="secondary">
                          重试
                        </Button>
                      }
                      hint="规则需要 daemon 返回当前配置。"
                      icon="rules"
                      title="配置尚未加载"
                    />
                  </Card>
                ))}
              {page === "settings" &&
                (config ? (
                  <SettingsPage
                    config={config}
                    helper={helper}
                    onDirtyChange={dirtyHandlers.settings}
                    onError={showError}
                    onNotice={showNotice}
                    onRefresh={refresh}
                    updateStatus={updateStatus}
                  />
                ) : (
                  <Card>
                    <EmptyState
                      action={
                        <Button onClick={() => void manualRefresh()} variant="secondary">
                          重试
                        </Button>
                      }
                      hint="设置需要 daemon 返回当前配置。"
                      icon="settings"
                      title="配置尚未加载"
                    />
                  </Card>
                ))}
            </>
          )}
        </main>
      </div>

      <ConfirmDialog
        confirmLabel={confirm?.kind === "logout" ? "断开" : "放弃并离开"}
        description={
          confirm?.kind === "logout"
            ? "当前页面有未保存的更改。断开 token 会立即丢弃这些内容。"
            : "当前页面有未保存的更改，离开后会丢失。"
        }
        onCancel={() => setConfirm(null)}
        onConfirm={resolveConfirm}
        open={confirm !== null}
        title={confirm?.kind === "logout" ? "断开 token？" : "离开当前页面？"}
      />
    </div>
  );
}
