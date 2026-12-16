import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { api } from "./api/client";
import { notify } from "./notifications";
import type {
  AppConfig,
  AuthStatus,
  DaemonEvent,
  DaemonStatus,
  HelperStatus,
  Profile,
  ProxyControlsStatus,
  SystemProxyConfig,
  TunConfig,
  UpdateStatus,
} from "./api/types";
import { AccountPage } from "./components/AccountPage";
import { AppearanceMenu } from "./components/AppearanceMenu";
import { BrandMark } from "./components/BrandMark";
import { LoginScreen } from "./components/LoginScreen";
import type { LoginSubmission } from "./components/LoginScreen";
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
  IconButton,
  LanguageToggle,
  Spinner,
} from "./components/primitives";
import { coreTone, errorMessage } from "./format";
import { useI18n } from "./i18n";

type Page = "overview" | "runtime" | "profiles" | "rules" | "settings" | "account";

const EMPTY_DIRTY: Record<Page, boolean> = {
  overview: false,
  runtime: false,
  profiles: false,
  rules: false,
  settings: false,
  account: false,
};

type ConfirmState =
  | { kind: "navigate"; page: Page }
  | { kind: "logout" }
  | null;

export default function App() {
  const { language, t } = useI18n();
  const [authStatus, setAuthStatus] = useState<AuthStatus | null>(null);
  const [authChecking, setAuthChecking] = useState(true);
  const [authError, setAuthError] = useState<string | null>(null);
  const [loginBusy, setLoginBusy] = useState(false);
  const [loginError, setLoginError] = useState<string | null>(null);
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [helper, setHelper] = useState<HelperStatus | null>(null);
  const [proxyControls, setProxyControls] = useState<ProxyControlsStatus | null>(
    null,
  );
  const [updateStatus, setUpdateStatus] = useState<UpdateStatus | null>(null);
  const [events, setEvents] = useState<DaemonEvent[]>([]);
  const [sseConnected, setSseConnected] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [lastRefreshedAt, setLastRefreshedAt] = useState<Date | null>(null);
  const [page, setPage] = useState<Page>("overview");
  const [dirtyByPage, setDirtyByPage] = useState<Record<Page, boolean>>(EMPTY_DIRTY);
  const [confirm, setConfirm] = useState<ConfirmState>(null);
  const [notice, setNotice] = useState<{ kind: "ok" | "error"; text: string } | null>(
    null,
  );
  const noticeTimer = useRef<number | null>(null);
  const mainRef = useRef<HTMLElement>(null);
  const focusPageRef = useRef(false);

  const pageItems = useMemo(
    () =>
      [
        {
          key: "overview" as const,
          label: t("Overview", "概览"),
          hint: t(
            "Daily proxy switches, mode, nodes and traffic",
            "日常代理开关、模式、节点与流量",
          ),
          icon: "overview" as IconName,
        },
        {
          key: "runtime" as const,
          label: t("Runtime", "运行"),
          hint: t("Proxy groups, connections, traffic and logs", "代理组、连接、流量与日志"),
          icon: "activity" as IconName,
        },
        {
          key: "profiles" as const,
          label: "Profiles",
          hint: t("Subscriptions and local profiles", "订阅与本地配置"),
          icon: "profiles" as IconName,
        },
        {
          key: "rules" as const,
          label: t("Rules", "规则"),
          hint: t("Rule order and enablement", "规则顺序与启用状态"),
          icon: "rules" as IconName,
        },
        {
          key: "settings" as const,
          label: t("Settings", "设置"),
          hint: t(
            "Appearance, diagnostics, network and updates",
            "外观、诊断、网络与更新",
          ),
          icon: "settings" as IconName,
        },
        {
          key: "account" as const,
          label: t("Account", "账户"),
          hint: t("Password and device sessions", "密码与设备会话"),
          icon: "shield" as IconName,
        },
      ],
    [t],
  );

  const showNotice = useCallback((text: string) => {
    setNotice({ kind: "ok", text });
  }, []);

  const showError = useCallback((text: string) => {
    setNotice({ kind: "error", text });
  }, []);

  useEffect(() => {
    if (!notice || notice.kind !== "ok") return;
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 5000);
    return () => {
      if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    };
  }, [notice]);

  const hasStatus = status !== null;

  useEffect(() => {
    if (!focusPageRef.current || !authStatus?.authenticated || !hasStatus) return;
    const frame = window.requestAnimationFrame(() => {
      focusPageRef.current = false;
      const heading = mainRef.current?.querySelector<HTMLElement>("h1");
      (heading ?? mainRef.current)?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [page, authStatus?.authenticated, hasStatus]);

  const checkAuth = useCallback(async () => {
    setAuthChecking(true);
    setAuthError(null);
    try {
      const next = await api.authStatus();
      if (!next.authenticated) api.clearSession();
      setAuthStatus(next);
    } catch (error) {
      setAuthError(errorMessage(error));
    } finally {
      setAuthChecking(false);
    }
  }, []);

  useEffect(() => {
    void checkAuth();
  }, [checkAuth]);

  const refresh = useCallback(async () => {
    const results = await Promise.allSettled([
      api.status(),
      api.config(),
      api.profiles(),
      api.helper(),
      api.updateStatus(),
      api.proxyControls(),
    ]);
    const [
      nextStatus,
      nextConfig,
      nextProfiles,
      nextHelper,
      nextUpdate,
      nextProxyControls,
    ] = results;
    if (nextStatus.status === "fulfilled") setStatus(nextStatus.value);
    if (nextConfig.status === "fulfilled") setConfig(nextConfig.value);
    if (nextProfiles.status === "fulfilled") setProfiles(nextProfiles.value);
    if (nextHelper.status === "fulfilled") setHelper(nextHelper.value);
    if (nextUpdate.status === "fulfilled") setUpdateStatus(nextUpdate.value);
    if (nextProxyControls.status === "fulfilled") {
      setProxyControls(nextProxyControls.value);
    }
    const failed = results.find(
      (result): result is PromiseRejectedResult => result.status === "rejected",
    );
    setLoadError(failed ? errorMessage(failed.reason) : null);
    setLastRefreshedAt(new Date());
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
      api.clearSession();
      setAuthStatus((current) =>
        current
          ? { ...current, authenticated: false }
          : { configured: true, authenticated: false },
      );
      setLoginError(
        t(
          "Your session expired. Sign in again to continue.",
          "会话已失效，请重新登录。",
        ),
      );
      setDirtyByPage({ ...EMPTY_DIRTY });
    };
    return () => {
      api.onUnauthorized = null;
    };
  }, [t]);

  useEffect(() => {
    if (!authStatus?.authenticated) return;
    void refresh();
  }, [authStatus?.authenticated, refresh]);

  useEffect(() => {
    if (!authStatus?.authenticated) return;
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
              notify(
                t("RelayDeck update available", "RelayDeck 有可用更新"),
                t(
                  "Open Settings to review and download it.",
                  "打开设置页检查并下载更新。",
                ),
                "update-available",
              );
            }
            break;
          case "update.ready":
            notify(
              t("RelayDeck update downloaded", "RelayDeck 更新已下载"),
              t(
                "The update is staged and can be installed from Settings.",
                "更新已暂存，可在设置页安装。",
              ),
              "update-ready",
            );
            break;
          case "update.installed":
            notify(
              t("RelayDeck update installed", "RelayDeck 更新已安装"),
              t(
                "Restart the daemon to activate it.",
                "重启 daemon 后生效。",
              ),
              "update-installed",
            );
            break;
          case "core.start_failed":
            notify(
              t("RelayDeck core failed to start", "RelayDeck 核心启动失败"),
              t(
                "Open Settings → Diagnostics to inspect the error.",
                "打开设置 → 诊断查看错误详情。",
              ),
              "core-start-failed",
            );
            break;
          case "core.restart_exhausted":
            notify(
              t("RelayDeck core keeps exiting", "RelayDeck 核心反复退出"),
              t(
                "The automatic restart limit was reached. Check the mihomo logs.",
                "自动重启已达上限，请检查 mihomo 日志。",
              ),
              "core-restart",
            );
            break;
          case "config.apply_failed":
            notify(
              t("RelayDeck config apply failed", "RelayDeck 配置应用失败"),
              t(
                "The configuration was saved but the core rejected it.",
                "配置已保存但内核拒绝应用。",
              ),
              "config-apply",
            );
            break;
          case "system_proxy.guard_failed":
            notify(
              t("RelayDeck system proxy guard failed", "RelayDeck 系统代理守卫失败"),
              t(
                "Another program may have changed the system proxy.",
                "系统代理可能已被其他程序修改。",
              ),
              "proxy-guard",
            );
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
  }, [authStatus?.authenticated, refresh, t]);

  async function login(submission: LoginSubmission) {
    setLoginBusy(true);
    setLoginError(null);
    try {
      const configured = authStatus?.configured ?? false;
      const result = configured
        ? await api.login({
            password: submission.password,
            device_name: submission.deviceName,
          })
        : await api.setup({
            password: submission.password,
            device_name: submission.deviceName,
          });
      api.setSession(result.token);
      setAuthStatus({ configured: true, authenticated: true });
      setAuthError(null);
      focusPageRef.current = true;
      setPage("overview");
      setLoadError(null);
    } catch (error) {
      api.clearSession();
      setLoginError(errorMessage(error));
    } finally {
      setLoginBusy(false);
    }
  }

  async function logout(callApi = true) {
    if (callApi) {
      try {
        await api.logout();
      } catch {
        // The local session is cleared even if the daemon is already gone.
      }
    }
    api.clearSession();
    setAuthStatus((current) => ({
      configured: current?.configured ?? true,
      authenticated: false,
    }));
    setStatus(null);
    setConfig(null);
    setProfiles([]);
    setHelper(null);
    setProxyControls(null);
    setUpdateStatus(null);
    setEvents([]);
    setSseConnected(false);
    setLoadError(null);
    setNotice(null);
    setLoginError(null);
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
        action === "start"
          ? t("Core started.", "内核已启动。")
          : action === "stop"
            ? t("Core stopped.", "内核已停止。")
            : t("Core reloaded.", "内核已重载。"),
      );
    } catch (error) {
      showError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function toggleSystemProxy(
    enabled: boolean,
    override?: SystemProxyConfig,
  ) {
    if (!config) {
      showError(
        t("Configuration not loaded.", "配置尚未加载。"),
      );
      return false;
    }
    setBusy("system-proxy");
    try {
      await api.updateSystemProxy(enabled, override ?? config.system_proxy);
      await refresh();
      showNotice(
        enabled
          ? t("System proxy enabled.", "系统代理已启用。")
          : t("System proxy disabled.", "系统代理已关闭。"),
      );
      return true;
    } catch (error) {
      showError(errorMessage(error));
      await refresh();
      return false;
    } finally {
      setBusy(null);
    }
  }

  async function toggleTun(enabled: boolean, override?: TunConfig) {
    if (!config) {
      showError(
        t("Configuration not loaded.", "配置尚未加载。"),
      );
      return false;
    }
    setBusy("tun");
    try {
      await api.updateTun(enabled, override ?? config.tun);
      await refresh();
      showNotice(
        enabled
          ? t("TUN enabled.", "TUN 已启用。")
          : t("TUN disabled.", "TUN 已关闭。"),
      );
      return true;
    } catch (error) {
      showError(errorMessage(error));
      await refresh();
      return false;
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
      account: (dirty: boolean) => markDirty("account", dirty),
    }),
    [markDirty],
  );

  function navigate(next: Page) {
    if (next === page) return;
    if (dirtyByPage[page]) {
      setConfirm({ kind: "navigate", page: next });
      return;
    }
    focusPageRef.current = true;
    setPage(next);
  }

  function requestLogout() {
    if (dirtyByPage[page]) {
      setConfirm({ kind: "logout" });
      return;
    }
    void logout();
  }

  function resolveConfirm() {
    if (!confirm) return;
    if (confirm.kind === "navigate") {
      markDirty(page, false);
      focusPageRef.current = true;
      setPage(confirm.page);
    } else {
      void logout();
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

  if (authChecking) {
    return (
      <div className="login-shell">
        <Spinner label={t("Connecting to daemon…", "正在连接 daemon…")} />
      </div>
    );
  }

  if (!authStatus && authError) {
    return (
      <div className="login-shell">
        <Card className="login-panel">
          <EmptyState
            action={
              <Button onClick={() => void checkAuth()} variant="secondary">
                {t("Retry", "重试")}
              </Button>
            }
            hint={t(
              "Confirm the daemon is running and reachable, then retry.",
              "请确认 daemon 正在运行且可访问，然后重试。",
            )}
            icon="server"
            title={t("Control plane unavailable", "控制面暂不可用")}
          />
          <Banner title={t("Connection failed", "连接失败")} tone="danger">
            {authError}
          </Banner>
        </Card>
      </div>
    );
  }

  if (!authStatus?.authenticated) {
    return (
      <LoginScreen
        busy={loginBusy}
        configured={authStatus?.configured ?? false}
        error={loginError}
        onSubmit={login}
      />
    );
  }

  const navIndex = Math.max(
    pageItems.findIndex((item) => item.key === page),
    0,
  );
  const refreshedTime = lastRefreshedAt
    ? new Intl.DateTimeFormat(language === "zh-CN" ? "zh-CN" : "en", {
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
        hour12: false,
      }).format(lastRefreshedAt)
    : null;

  return (
    <div className="app-shell">
      <a className="skip-link" href="#main-content">
        {t("Skip to main content", "跳到主要内容")}
      </a>
      <aside className="sidebar">
        <div className="sidebar-brand">
          <span aria-hidden="true" className="brand-mark">
            <BrandMark />
          </span>
          <span className="brand-copy">
            <strong>RelayDeck</strong>
            <span>{t("control plane", "控制面")}</span>
          </span>
        </div>

        <nav
          aria-label={t("Main navigation", "主导航")}
          className="nav"
          style={{ "--nav-index": navIndex } as CSSProperties}
        >
          <span aria-hidden="true" className="nav-indicator" />
          {pageItems.map((item) => (
            <button
              aria-label={item.label}
              aria-current={page === item.key ? "page" : undefined}
              className="nav-item"
              key={item.key}
              onClick={() => navigate(item.key)}
              title={`${item.label} — ${item.hint}`}
              type="button"
            >
              <Icon className="nav-icon" name={item.icon} size={18} />
              <span className="nav-label">{item.label}</span>
            </button>
          ))}
        </nav>

        <div className="sidebar-footer">
          <div className="connection-row">
            <span className={`live-state ${sseConnected ? "is-on" : ""}`}>
              <span aria-hidden="true" className="live-dot" />
              {sseConnected
                ? t("SSE live", "SSE 已连接")
                : t("SSE offline", "SSE 离线")}
            </span>
            {status && (
              <span className="core-state">
                <Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>
                <span className="mono">v{status.daemon_version}</span>
              </span>
            )}
          </div>
          <div className="sidebar-actions">
            <LanguageToggle />
            <Button
              aria-label={t("Sign out", "退出登录")}
              icon={<Icon name="logout" size={15} />}
              onClick={requestLogout}
              size="sm"
              variant="ghost"
            >
              <span className="logout-label">{t("Sign out", "退出登录")}</span>
            </Button>
          </div>
        </div>
      </aside>

      <div className="workspace">
        <header className="topbar">
          <div className="topbar-inner">
            <div className="topbar-context">
              <span className="topbar-crumb">
                {t("Control plane", "控制面")}
              </span>
            </div>
            <div className="topbar-actions">
              {loadError && (
                <span className="topbar-error" role="status">
                  <Icon name="alert" size={14} />
                  {t("Incomplete data", "数据不完整")}
                </span>
              )}
              {refreshedTime && (
                <span
                  className="topbar-updated"
                  title={
                    lastRefreshedAt
                      ? lastRefreshedAt.toLocaleString(
                          language === "zh-CN" ? "zh-CN" : "en",
                        )
                      : undefined
                  }
                >
                  {t("Updated {time}", "更新于 {time}", {
                    time: refreshedTime,
                  })}
                </span>
              )}
              <IconButton
                aria-busy={refreshing || undefined}
                className={refreshing ? "topbar-action is-loading" : "topbar-action"}
                disabled={refreshing}
                label={t("Refresh", "刷新")}
                onClick={() => void manualRefresh()}
                tooltip={
                  refreshing
                    ? t("Refreshing daemon state…", "正在刷新 daemon 状态…")
                    : refreshedTime
                      ? t(
                          "Refresh daemon state · Updated {time}",
                          "刷新 daemon 状态 · 更新于 {time}",
                          { time: refreshedTime },
                        )
                      : t("Refresh daemon state", "刷新 daemon 状态")
                }
              >
                <Icon name="refresh" size={18} />
              </IconButton>
              <AppearanceMenu className="topbar-action" />
            </div>
          </div>
        </header>

        <main className="main" id="main-content" ref={mainRef} tabIndex={-1}>
          <div className="main-content">
          <div className="notice-stack">
            {notice?.kind === "error" && (
              <Banner
                onDismiss={() => setNotice(null)}
                title={t("Operation failed", "操作失败")}
                tone="danger"
              >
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
                action={
                  <Button
                    onClick={() => void manualRefresh()}
                    size="sm"
                    variant="secondary"
                  >
                    {t("Retry", "重试")}
                  </Button>
                }
                onDismiss={() => setLoadError(null)}
                title={
                  status
                    ? t("Some data failed to refresh", "部分数据刷新失败")
                    : t("Cannot reach daemon", "无法连接 daemon")
                }
                tone={status ? "warning" : "danger"}
              >
                {loadError}
              </Banner>
            )}
          </div>

          {!status && !loadError && (
            <Spinner label={t("Connecting to daemon…", "正在连接 daemon…")} />
          )}
          {!status && loadError && (
            <Card>
              <EmptyState
                action={
                  <Button onClick={() => void manualRefresh()} variant="secondary">
                    {t("Retry", "重试")}
                  </Button>
                }
                hint={t(
                  "Confirm the daemon is running and your session is still valid, then retry.",
                  "请确认 daemon 正在运行且会话仍然有效，然后重试。",
                )}
                icon="server"
                title={t("Control plane unavailable", "控制面暂不可用")}
              />
            </Card>
          )}
          {status && (
            <>
              {page === "overview" && (
                <StatusPage
                  busy={busy}
                  config={config}
                  onError={showError}
                  onNavigate={navigate}
                  onNotice={showNotice}
                  onRefresh={refresh}
                  onToggleSystemProxy={toggleSystemProxy}
                  onToggleTun={toggleTun}
                  profiles={profiles}
                  proxyControls={proxyControls}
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
                          {t("Retry", "重试")}
                        </Button>
                      }
                      hint={t(
                        "Runtime data requires the daemon to return the current config.",
                        "运行时代理数据需要 daemon 返回当前配置。",
                      )}
                      icon="activity"
                      title={t("Configuration not loaded", "配置尚未加载")}
                    />
                  </Card>
                ))}
              {page === "rules" &&
                (config ? (
                  <RulesPage
                    config={config}
                    coreState={status.core.state}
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
                          {t("Retry", "重试")}
                        </Button>
                      }
                      hint={t(
                        "Rules require the daemon to return the current config.",
                        "规则需要 daemon 返回当前配置。",
                      )}
                      icon="rules"
                      title={t("Configuration not loaded", "配置尚未加载")}
                    />
                  </Card>
                ))}
              {page === "settings" &&
                (config ? (
                  <SettingsPage
                    config={config}
                    busy={busy}
                    events={events}
                    helper={helper}
                    onCore={runCore}
                    onDirtyChange={dirtyHandlers.settings}
                    onError={showError}
                    onNotice={showNotice}
                    onRefresh={refresh}
                    onToggleSystemProxy={toggleSystemProxy}
                    onToggleTun={toggleTun}
                    proxyControls={proxyControls}
                    status={status}
                    updateStatus={updateStatus}
                  />
                ) : (
                  <Card>
                    <EmptyState
                      action={
                        <Button onClick={() => void manualRefresh()} variant="secondary">
                          {t("Retry", "重试")}
                        </Button>
                      }
                      hint={t(
                        "Settings require the daemon to return the current config.",
                        "设置需要 daemon 返回当前配置。",
                      )}
                      icon="settings"
                      title={t("Configuration not loaded", "配置尚未加载")}
                    />
                  </Card>
                ))}
              {page === "account" && (
                <AccountPage
                  onError={showError}
                  onLogout={() => void logout(false)}
                  onNotice={showNotice}
                />
              )}
            </>
          )}
          </div>
        </main>
      </div>

      <ConfirmDialog
        confirmLabel={
          confirm?.kind === "logout"
            ? t("Sign out", "退出登录")
            : t("Discard and leave", "放弃并离开")
        }
        description={
          confirm?.kind === "logout"
            ? t(
                "This page has unsaved changes. Signing out will discard them immediately.",
                "当前页面有未保存的更改。退出登录会立即丢弃这些内容。",
              )
            : t(
                "This page has unsaved changes that will be lost if you leave.",
                "当前页面有未保存的更改，离开后会丢失。",
              )
        }
        onCancel={() => setConfirm(null)}
        onConfirm={resolveConfirm}
        open={confirm !== null}
        title={
          confirm?.kind === "logout"
            ? t("Sign out?", "退出登录？")
            : t("Leave this page?", "离开当前页面？")
        }
      />
    </div>
  );
}
