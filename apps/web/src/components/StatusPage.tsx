import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import type {
  AppConfig,
  DaemonStatus,
  Profile,
  ProxyControlState,
  ProxyControlsStatus,
  RuntimeConnections,
  RuntimeHealth,
  RuntimeProxies,
  RuntimeRules,
  SystemProxyConfig,
  TunConfig,
  UpdateStatus,
} from "../api/types";
import {
  errorMessage,
  formatBytes,
  formatDate,
  formatUptime,
  parseSubscriptionUserinfo,
  profileKindTone,
} from "../format";
import { useI18n } from "../i18n";
import { Icon } from "./icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  EmptyState,
  Field,
  KpiItem,
  KpiStrip,
  Meter,
  PageHeader,
  SegmentedControl,
} from "./primitives";
import {
  ProxyControlSwitches,
  CurrentProxySummary,
  lastDelay,
  resolveCurrentProxyExit,
  TrafficPanel,
} from "./ProxyControls";
import { IpInfoCard } from "./IpInfoCard";
import { SelectField } from "./SelectField";

function fallbackControlState(configured: boolean): ProxyControlState {
  return { configured, applied: !configured, last_error: null };
}

export function StatusPage({
  status,
  config,
  profiles,
  updateStatus,
  proxyControls,
  busy,
  onToggleSystemProxy,
  onToggleTun,
  onNavigate,
  onRefresh,
  onNotice,
  onError,
}: {
  status: DaemonStatus;
  config: AppConfig | null;
  profiles: Profile[];
  updateStatus: UpdateStatus | null;
  proxyControls: ProxyControlsStatus | null;
  busy: string | null;
  onToggleSystemProxy: (
    enabled: boolean,
    override?: SystemProxyConfig,
  ) => Promise<boolean>;
  onToggleTun: (enabled: boolean, override?: TunConfig) => Promise<boolean>;
  onNavigate: (page: "runtime" | "profiles" | "settings") => void;
  onRefresh: () => Promise<void>;
  onNotice: (message: string) => void;
  onError: (message: string) => void;
}) {
  const { t } = useI18n();
  const [runtimeHealth, setRuntimeHealth] = useState<RuntimeHealth | null>(null);
  const [runtimeProxies, setRuntimeProxies] = useState<RuntimeProxies | null>(null);
  const [runtimeConnections, setRuntimeConnections] =
    useState<RuntimeConnections | null>(null);
  const [runtimeRules, setRuntimeRules] = useState<RuntimeRules | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(true);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const [selectedGroupName, setSelectedGroupName] = useState("");
  const [actionBusy, setActionBusy] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadRuntime = useCallback(async () => {
    setRuntimeLoading(true);
    try {
      const [healthResult, proxiesResult] = await Promise.allSettled([
        api.runtimeHealth(),
        api.runtimeProxies(),
      ]);
      if (!mountedRef.current) return;
      let nextError: string | null = null;

      if (healthResult.status === "fulfilled") {
        setRuntimeHealth(healthResult.value);
      } else {
        setRuntimeHealth(null);
        nextError = errorMessage(healthResult.reason);
      }

      if (proxiesResult.status === "fulfilled") {
        setRuntimeProxies(proxiesResult.value);
      } else {
        nextError ??= errorMessage(proxiesResult.reason);
      }

      if (
        healthResult.status === "fulfilled" &&
        healthResult.value.ready
      ) {
        const [connectionsResult, rulesResult] = await Promise.allSettled([
          api.runtimeConnections(),
          api.runtimeRules(),
        ]);
        if (!mountedRef.current) return;
        if (connectionsResult.status === "fulfilled") {
          setRuntimeConnections(connectionsResult.value);
        } else {
          setRuntimeConnections(null);
          nextError ??= errorMessage(connectionsResult.reason);
        }
        setRuntimeRules(
          rulesResult.status === "fulfilled" ? rulesResult.value : null,
        );
      } else {
        setRuntimeConnections(null);
        setRuntimeRules(null);
      }

      setRuntimeError(nextError);
    } catch (error) {
      if (!mountedRef.current) return;
      setRuntimeError(errorMessage(error));
    } finally {
      if (mountedRef.current) setRuntimeLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadRuntime();
    const timer = window.setInterval(() => void loadRuntime(), 5000);
    return () => window.clearInterval(timer);
  }, [loadRuntime]);

  const active = profiles.find((profile) => profile.id === status.active_profile);
  const quota = parseSubscriptionUserinfo(active?.subscription_userinfo);
  const onboardingDone = status.onboarding.steps.filter((step) => step.done).length;
  const quotaSummary = quota
    ? t(
        "Subscription ↓ {down} · ↑ {up}{total}{expire}",
        "订阅 ↓ {down} · ↑ {up}{total}{expire}",
        {
          down: formatBytes(quota.download ?? 0),
          up: formatBytes(quota.upload ?? 0),
          total: quota.total ? ` / ${formatBytes(quota.total)}` : "",
          expire: quota.expire
            ? t(" · expires {date}", " · 到期 {date}", {
                date: formatDate(new Date(quota.expire * 1000).toISOString()),
              })
            : "",
        },
      )
    : t("Subscription quota unavailable", "订阅配额未上报");
  const updateState = updateStatus
    ? updateStatus.state
    : t("unknown", "未知");
  const activeProfileNoteTitle = `${status.profile_count} ${t("profiles", "个 profile")} · ${t("update:", "更新：")} ${updateState} · ${quotaSummary}`;
  const systemProxyState =
    proxyControls?.system_proxy ??
    fallbackControlState(config?.system_proxy.enabled ?? false);
  const tunState =
    proxyControls?.tun ?? fallbackControlState(config?.tun.enabled ?? false);
  const visibleGroups = runtimeProxies?.groups.filter((group) => !group.hidden) ?? [];
  const activeGroup =
    visibleGroups.find((group) => group.name === selectedGroupName) ??
    visibleGroups.find((group) => group.kind.toLowerCase() === "selector") ??
    visibleGroups[0] ??
    null;
  const mode = runtimeProxies?.mode ?? config?.network.mode ?? "rule";
  const currentExit = resolveCurrentProxyExit(
    mode,
    runtimeProxies,
    runtimeConnections,
    runtimeRules,
    activeGroup,
  );
  const activeGroupSelectable =
    activeGroup?.kind.toLowerCase() === "selector";
  const nodeOptions = activeGroup
    ? activeGroup.members.map((member) => {
        const node = runtimeProxies?.nodes[member];
        const delay = node ? lastDelay(node.history) : undefined;
        const description = [
          node?.type,
          delay !== undefined ? `${delay} ms` : null,
        ]
          .filter(Boolean)
          .join(" · ");
        return {
          value: member,
          label: member,
          description: description || t("Node", "节点"),
        };
      })
    : [];
  const runtimeReady = runtimeHealth?.ready === true;
  const canAutoStart =
    config?.core.kind === "mihomo" &&
    config.core.auto_start &&
    Boolean(config.active_profile ?? status.active_profile);
  const actionsOffline = !runtimeReady && !canAutoStart;
  const controlsBusy = busy !== null || actionBusy !== null;
  const systemProxyLabel = !systemProxyState.configured
    ? t("off", "关")
    : systemProxyState.applied
      ? t("on", "开")
      : t("on (pending)", "开（未生效）");
  const tunLabel = !tunState.configured
    ? t("off", "关")
    : tunState.applied
      ? t("on", "开")
      : t("on (pending)", "开（未生效）");

  async function waitAndRefresh() {
    await loadRuntime();
    await onRefresh();
  }

  async function selectNode(group: string, name: string) {
    if (actionBusy || actionsOffline) return;
    setActionBusy(`select:${group}:${name}`);
    try {
      const result = await api.selectRuntimeProxy(group, name);
      await loadRuntime();
      onNotice(
        t(
          "{group} → {name}{parent}",
          "{group} → {name}{parent}",
          {
            group,
            name,
            parent: result.followed_group
              ? t(" (parent group {group})", "（父组 {group}）", {
                  group: result.followed_group,
                })
              : "",
          },
        ),
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setActionBusy(null);
    }
  }

  async function changeMode(next: string) {
    if (actionBusy || actionsOffline) return;
    setActionBusy("mode");
    try {
      const result = await api.setRuntimeMode(next);
      await waitAndRefresh();
      onNotice(
        t("Proxy mode: {mode}", "代理模式：{mode}", { mode: result.mode }),
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setActionBusy(null);
    }
  }

  async function selectProfile(id: string) {
    if (actionBusy || id === status.active_profile) return;
    setActionBusy("profile");
    try {
      await api.selectProfile(id);
      await waitAndRefresh();
      const profile = profiles.find((item) => item.id === id);
      onNotice(
        t("Selected {name}.", "已选择 {name}。", {
          name: profile?.name ?? id,
        }),
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setActionBusy(null);
    }
  }

  return (
    <div className="page-stack motion-view-in">
      <PageHeader
        actions={
          <Button
            icon={<Icon name="activity" size={15} />}
            onClick={() => onNavigate("runtime")}
            size="sm"
            variant="secondary"
          >
            {t("Open runtime", "打开运行页")}
          </Button>
        }
        description={t(
          "Daily proxy controls, mode and traffic. Core lifecycle and diagnostics live in Settings.",
          "日常代理开关、模式与流量；内核生命周期与诊断信息位于设置页。",
        )}
        eyebrow="OVERVIEW"
        title={t("Runtime overview", "运行概览")}
      />

      <KpiStrip
        columns={5}
        label={t("Daemon and runtime metrics", "daemon 与运行指标")}
      >
        <KpiItem
          flashOnChange
          label="Daemon"
          note={
            <>
              <span>
                PID {status.pid} · {t("uptime", "运行时长")}{" "}
                {formatUptime(status.uptime_secs)}
              </span>
              <span className="mono">protocol {status.protocol}</span>
            </>
          }
          noteTitle={`PID ${status.pid} · ${t("uptime", "运行时长")} ${formatUptime(status.uptime_secs)} · protocol ${status.protocol}`}
          value={status.daemon_version}
        />
        <KpiItem
          flashOnChange
          label="Core"
          note={
            <>
              <span>
                {status.core.kind}
                {status.core.pid ? ` · pid ${status.core.pid}` : ""}
              </span>
              <span>{status.core.message || status.core.binary || "—"}</span>
            </>
          }
          noteTitle={[
            status.core.kind,
            status.core.pid ? `pid ${status.core.pid}` : null,
            status.core.message,
            status.core.binary ?? "binary not resolved",
            status.core.managed ? status.core.channel : "external",
          ]
            .filter(Boolean)
            .join(" · ")}
          value={status.core.state}
        />
        <KpiItem
          flashOnChange
          label="Web"
          note={
            <>
              <span className="mono">{status.web.url}</span>
              <span>
                {config
                  ? `${config.network.mixed_port} mixed-port`
                  : t("Configuration not loaded", "配置未加载")}
              </span>
            </>
          }
          noteTitle={`${status.web.url} · ${
            config
              ? `${config.network.mixed_port} mixed-port`
              : t("Configuration not loaded", "配置未加载")
          }`}
          value={status.web.enabled ? "enabled" : "disabled"}
        />
        <KpiItem
          extra={
            quota?.total ? (
              <Meter
                label={t("Subscription quota", "订阅配额")}
                max={quota.total}
                value={(quota.download ?? 0) + (quota.upload ?? 0)}
              />
            ) : null
          }
          flashOnChange
          label="Active profile"
          note={
            <>
              <span>
                {status.profile_count} {t("profiles", "个 profile")} ·{" "}
                {t("update:", "更新：")} {updateState}
              </span>
              <span>{quotaSummary}</span>
            </>
          }
          noteTitle={activeProfileNoteTitle}
          title={active?.name}
          value={active?.name ?? t("Not selected", "未选择")}
        />
        <KpiItem
          busy={runtimeLoading && !runtimeHealth}
          label="Runtime"
          note={
            runtimeError ? (
              <span className="kpi-error">{runtimeError}</span>
            ) : (
              <>
                <span>
                  {runtimeConnections?.connections.length ?? 0}{" "}
                  {t("connections", "条连接")} · ↓{" "}
                  {formatBytes(runtimeConnections?.downloadTotal ?? 0)} · ↑{" "}
                  {formatBytes(runtimeConnections?.uploadTotal ?? 0)}
                </span>
                <span>
                  {t("mode", "模式")} {mode} · {t("System Proxy", "系统代理")}{" "}
                  {systemProxyLabel} · TUN {tunLabel}
                </span>
              </>
            )
          }
          noteTitle={
            runtimeError
              ? runtimeError
              : `${runtimeConnections?.connections.length ?? 0} ${t("connections", "条连接")} · ↓ ${formatBytes(runtimeConnections?.downloadTotal ?? 0)} · ↑ ${formatBytes(runtimeConnections?.uploadTotal ?? 0)} · ${mode} · System Proxy ${systemProxyLabel} · TUN ${tunLabel}`
          }
          value={
            runtimeLoading && !runtimeHealth
              ? t("Loading", "加载中")
              : runtimeHealth?.ready
                ? runtimeHealth.version ?? t("ready", "就绪")
                : t("offline", "离线")
          }
        />
      </KpiStrip>

      {runtimeError && (
        <Banner
          action={
            <Button
              onClick={() => void loadRuntime()}
              size="sm"
              variant="secondary"
            >
              {t("Retry", "重试")}
            </Button>
          }
          title={t("Runtime metrics unavailable", "运行指标不可用")}
          tone="warning"
        >
          {runtimeError}
        </Banner>
      )}

      {status.onboarding.completed ? (
        <section
          aria-label={t("First launch", "首次启动")}
          className="onboarding-summary"
        >
          <div className="onboarding-summary-main">
            <span className="onboarding-summary-status">
              <Icon name="check" size={15} />
              {t("First launch completed", "首次启动已完成")}
            </span>
            <span className="onboarding-summary-steps">
              {status.onboarding.steps.map((step) => (
                <span className="onboarding-summary-step" key={step.id}>
                  <Icon name="check" size={13} />
                  {step.id === "core"
                    ? t("Core ready", "内核已可用")
                    : step.id === "profile"
                      ? t("Subscription ready", "订阅已就绪")
                      : step.title}
                </span>
              ))}
            </span>
          </div>
          <Badge tone="success">
            {onboardingDone}/{status.onboarding.steps.length}
          </Badge>
        </section>
      ) : (
        <Card
          actions={
            <Badge tone="warning">
              {onboardingDone}/{status.onboarding.steps.length}
            </Badge>
          }
          icon="activity"
          subtitle={t(
            "Complete the core and subscription steps in order, then start the proxy.",
            "新机器按顺序完成内核与订阅后即可启动代理。",
          )}
          title={t("First launch", "首次启动")}
        >
          <div className="onboarding-list">
            {status.onboarding.steps.map((step, index) => (
              <div className="onboarding-step" key={step.id}>
                <Badge tone={step.done ? "success" : "warning"}>
                  {step.done
                    ? t("done", "完成")
                    : t("step {number}", "第 {number} 步", {
                        number: index + 1,
                      })}
                </Badge>
                <div>
                  <strong>
                    {step.id === "core"
                      ? t("Prepare the mihomo core", "准备 mihomo 内核")
                      : step.id === "profile"
                        ? t(
                            "Import and select a subscription",
                            "导入并选中订阅",
                          )
                        : step.title}
                  </strong>
                  <p className="muted">
                    {step.id === "core"
                      ? step.done
                        ? t("Core is available.", "内核已可用。")
                        : t(
                            "Install managed mihomo in Settings or specify an external binary.",
                            "在设置中安装托管 mihomo，或指定外部 binary。",
                          )
                      : step.id === "profile"
                        ? step.done
                          ? t(
                              "The active profile contains nodes.",
                              "当前 profile 已包含节点。",
                            )
                          : t(
                              "Import a subscription and select a profile containing proxies or proxy-providers.",
                              "导入订阅并选中包含 proxies 或 proxy-providers 的 profile。",
                            )
                        : step.hint}
                  </p>
                </div>
              </div>
            ))}
          </div>
        </Card>
      )}

      <div className="home-grid">
        <Card
          actions={
            <Badge tone={runtimeReady ? "success" : "neutral"}>
              {runtimeReady
                ? t("controller ready", "控制器就绪")
                : t("profile preview", "profile 预览")}
            </Badge>
          }
          className="home-proxy-card"
          icon="shield"
          subtitle={t(
            "Switches take effect immediately through the daemon; failures leave configuration unchanged.",
            "开关通过 daemon 立即生效；失败不会修改配置。",
          )}
          title={t("Proxy controls", "代理控制")}
        >
          <CurrentProxySummary exit={currentExit} mode={mode} />
          <ProxyControlSwitches
            busy={busy}
            onToggleSystemProxy={(enabled) =>
              void onToggleSystemProxy(enabled)
            }
            onToggleTun={(enabled) => void onToggleTun(enabled)}
            systemProxy={systemProxyState}
            tun={tunState}
          />

          <div className="section-divider" />

          <div className="proxy-mode-row">
            <div className="proxy-mode-copy">
              <strong>{t("Proxy mode", "代理模式")}</strong>
              <span className="section-note">
                {runtimeReady
                  ? t(
                      "Applied to mihomo and saved in the daemon config.",
                      "应用到 mihomo 并保存到 daemon 配置。",
                    )
                  : canAutoStart
                    ? t(
                        "Switching starts the core automatically.",
                        "切换时会自动启动核心。",
                      )
                    : t(
                        "Start the core to switch modes.",
                        "启动内核后可切换模式。",
                      )}
              </span>
            </div>
            <SegmentedControl
              disabled={actionsOffline || controlsBusy}
              label={t("Proxy mode", "代理模式")}
              onChange={(next) => void changeMode(next)}
              options={[
                { value: "rule", label: "rule" },
                { value: "global", label: "global" },
                { value: "direct", label: "direct" },
              ]}
              value={mode}
            />
          </div>

          <div className="section-divider" />

          <div className="proxy-picker-grid">
            <Field htmlFor="home-proxy-group" label={t("Proxy group", "代理组")}>
              <SelectField
                disabled={visibleGroups.length === 0 || controlsBusy}
                id="home-proxy-group"
                onChange={setSelectedGroupName}
                options={visibleGroups.map((group) => ({
                  value: group.name,
                  label: group.name,
                  description: group.kind,
                }))}
                placeholder={t("No proxy groups", "没有代理组")}
                value={activeGroup?.name ?? ""}
              />
            </Field>
            <Field htmlFor="home-proxy-node" label={t("Node", "节点")}>
              <SelectField
                disabled={
                  !activeGroup ||
                  !activeGroupSelectable ||
                  actionsOffline ||
                  controlsBusy
                }
                id="home-proxy-node"
                onChange={(member) => {
                  if (activeGroup) void selectNode(activeGroup.name, member);
                }}
                options={nodeOptions}
                placeholder={
                  activeGroup && !activeGroupSelectable
                    ? t("Selected automatically", "自动选择")
                    : t("No nodes", "没有节点")
                }
                value={activeGroup?.now ?? ""}
              />
            </Field>
          </div>
          {activeGroup && (
            <div className="proxy-picker-meta">
              <Badge tone="info">{activeGroup.kind}</Badge>
              {!activeGroupSelectable && (
                <span className="section-note">
                  {t(
                    "This group chooses its node automatically.",
                    "该组由策略自动选择节点。",
                  )}
                </span>
              )}
            </div>
          )}

          {!runtimeReady && runtimeProxies && visibleGroups.length > 0 && (
            <p className="section-note">
              {canAutoStart
                ? t(
                    "The core is stopped; node and mode changes start it automatically. System Proxy and TUN are not required.",
                    "核心未运行；切换节点或模式会自动启动核心，无需开启系统代理或 TUN。",
                  )
                : t(
                    "The core is stopped; this is the active profile preview. Start the core in Settings to switch nodes.",
                    "核心未运行，这里显示当前 profile 预览；在设置中启动内核后可切换节点。",
                  )}
            </p>
          )}

          {visibleGroups.length === 0 ? (
            <EmptyState
              hint={t(
                "Import a profile with proxy-groups in Profiles.",
                "请在 Profiles 中导入包含 proxy-groups 的 profile。",
              )}
              icon="activity"
              title={t("No proxy groups", "没有代理组")}
            />
          ) : (
            <div className="proxy-picker-foot">
              <span className="section-note">
                {t(
                  "Pick a group and node here; search, filter and delay tests live in Runtime.",
                  "这里可直接选择代理组与节点；搜索、筛选与测速位于运行页。",
                )}
              </span>
              <Button
                onClick={() => onNavigate("runtime")}
                size="sm"
                variant="ghost"
              >
                {t("All nodes", "全部节点")}
              </Button>
            </div>
          )}
        </Card>

        <Card
          actions={
            <Badge tone={runtimeReady ? "success" : "neutral"}>
              {runtimeReady ? t("live", "实时") : t("offline", "离线")}
            </Badge>
          }
          className="home-traffic-card"
          icon="activity"
          subtitle={t(
            "Rates come from the mihomo traffic stream; totals and connections come from the runtime snapshot.",
            "速率来自 mihomo 流量流；累计流量与连接数来自运行快照。",
          )}
          title="Traffic Stats"
        >
          <TrafficPanel connections={runtimeConnections} live={runtimeReady} />
        </Card>

        <IpInfoCard runtimeReady={runtimeReady} />

        <Card
          actions={
            <Button
              onClick={() => onNavigate("profiles")}
              size="sm"
              variant="secondary"
            >
              {t("Manage profiles", "管理配置")}
            </Button>
          }
          className="home-profile-card"
          icon="profiles"
          subtitle={t(
            "Switch the active profile directly; profile editing stays in Profiles.",
            "可直接切换当前 profile；编辑操作仍位于 Profiles。",
          )}
          title={t("Active profile", "当前配置")}
        >
          {profiles.length === 0 ? (
            <EmptyState
              action={
                <Button
                  onClick={() => onNavigate("profiles")}
                  size="sm"
                  variant="secondary"
                >
                  {t("Open Profiles", "打开 Profiles")}
                </Button>
              }
              hint={t(
                "Import a subscription or create a local profile first.",
                "请先导入订阅或创建本地 profile。",
              )}
              icon="profiles"
              title={t("No profiles yet", "还没有 profile")}
            />
          ) : (
            <>
              <Field
                htmlFor="home-active-profile"
                label={t("Active profile", "当前 profile")}
              >
                <SelectField
                  disabled={controlsBusy}
                  id="home-active-profile"
                  onChange={(id) => void selectProfile(id)}
                  options={profiles.map((profile) => ({
                    value: profile.id,
                    label: profile.name,
                    description: profile.kind,
                  }))}
                  placeholder={t("Select a profile", "选择 profile")}
                  value={status.active_profile ?? ""}
                />
              </Field>
              {active ? (
                <div className="home-profile-summary">
                  <div className="home-profile-meta">
                    <Badge tone={profileKindTone(active.kind)}>
                      {active.kind}
                    </Badge>
                    {active.updated_at && (
                      <span className="muted">
                        {t("Updated", "更新于")} {formatDate(active.updated_at)}
                      </span>
                    )}
                  </div>
                  <p className="home-profile-quota">{quotaSummary}</p>
                  {quota?.total ? (
                    <Meter
                      label={t("Subscription quota", "订阅配额")}
                      max={quota.total}
                      value={(quota.download ?? 0) + (quota.upload ?? 0)}
                    />
                  ) : null}
                </div>
              ) : (
                <p className="section-note">
                  {t(
                    "No active profile is selected.",
                    "当前尚未选择激活的 profile。",
                  )}
                </p>
              )}
            </>
          )}
        </Card>
      </div>
    </div>
  );
}
