import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import type {
  AppConfig,
  DaemonEvent,
  DaemonStatus,
  HelperStatus,
  Profile,
  RuntimeConnections,
  RuntimeHealth,
  UpdateStatus,
} from "../api/types";
import {
  Badge,
  Banner,
  Button,
  Card,
  CopyValue,
  EmptyState,
  KpiItem,
  KpiStrip,
  Meter,
  PageHeader,
} from "./primitives";
import { Icon } from "./icons";
import {
  clampText,
  coreTone,
  errorMessage,
  formatBytes,
  formatDate,
  formatUptime,
  parseSubscriptionUserinfo,
} from "../format";
import { useI18n } from "../i18n";

export function StatusPage({
  status,
  config,
  profiles,
  helper,
  updateStatus,
  events,
  busy,
  onCore,
}: {
  status: DaemonStatus | null;
  config: AppConfig | null;
  profiles: Profile[];
  helper: HelperStatus | null;
  updateStatus: UpdateStatus | null;
  events: DaemonEvent[];
  busy: boolean;
  onCore: (action: "start" | "stop" | "reload") => Promise<void>;
}) {
  const { t } = useI18n();
  const [runtimeHealth, setRuntimeHealth] = useState<RuntimeHealth | null>(null);
  const [runtimeConnections, setRuntimeConnections] =
    useState<RuntimeConnections | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(true);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadRuntime = useCallback(async () => {
    setRuntimeLoading(true);
    try {
      const health = await api.runtimeHealth();
      if (!mountedRef.current) return;
      setRuntimeHealth(health);
      setRuntimeError(null);
      if (health.ready) {
        const connections = await api.runtimeConnections();
        if (mountedRef.current) setRuntimeConnections(connections);
      } else {
        setRuntimeConnections(null);
      }
    } catch (error) {
      if (!mountedRef.current) return;
      setRuntimeHealth(null);
      setRuntimeConnections(null);
      setRuntimeError(errorMessage(error));
    } finally {
      if (mountedRef.current) setRuntimeLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadRuntime();
    const timer = window.setInterval(() => void loadRuntime(), 5000);
    return () => {
      window.clearInterval(timer);
    };
  }, [loadRuntime]);

  if (!status) {
    return (
      <Card>
        <EmptyState
          hint={t(
            "Check your session and daemon status, then retry.",
            "检查会话与 daemon 状态后重试。",
          )}
          icon="server"
          title={t("Not connected to daemon", "尚未连接 daemon")}
        />
      </Card>
    );
  }

  const active = profiles.find((profile) => profile.id === status.active_profile);
  const quota = parseSubscriptionUserinfo(active?.subscription_userinfo);
  const recentEvents = events.slice(-8).reverse();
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

  return (
    <div className="page-stack motion-view-in">
      <PageHeader
        description={t(
          "The daemon is the sole state owner. Actions here are sent over the loopback HTTP API.",
          "daemon 是唯一状态所有者。这里的操作通过 loopback HTTP API 下发。",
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
                  TUN {config?.tun.enabled ? t("on", "开") : t("off", "关")} ·{" "}
                  {runtimeHealth?.mode ?? t("mode unknown", "模式未知")}
                </span>
              </>
            )
          }
          noteTitle={
            runtimeError
              ? runtimeError
              : `${runtimeConnections?.connections.length ?? 0} ${t("connections", "条连接")} · ↓ ${formatBytes(runtimeConnections?.downloadTotal ?? 0)} · ↑ ${formatBytes(runtimeConnections?.uploadTotal ?? 0)} · TUN ${config?.tun.enabled ? t("on", "开") : t("off", "关")} · ${runtimeHealth?.mode ?? t("mode unknown", "模式未知")}`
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

      <div className="workbench-grid">
        <Card
          actions={<Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>}
          icon="server"
          subtitle={t(
            "The fake core validates lifecycle behavior without mihomo.",
            "fake core 用于无 mihomo 环境的生命周期验证。",
          )}
          title={t("Core control", "核心控制")}
        >
          <div className="button-row">
            <Button
              disabled={busy || status.core.state === "running"}
              icon={<Icon name="activity" size={15} />}
              onClick={() => void onCore("start")}
              variant="primary"
            >
              {t("Start", "启动")}
            </Button>
            <Button
              disabled={busy || status.core.state !== "running"}
              icon={<Icon name="refresh" size={15} />}
              onClick={() => void onCore("reload")}
              variant="secondary"
            >
              {t("Reload config", "重载配置")}
            </Button>
            <Button
              disabled={busy || status.core.state === "stopped"}
              icon={<Icon name="x" size={15} />}
              onClick={() => void onCore("stop")}
              variant="danger"
            >
              {t("Stop", "停止")}
            </Button>
          </div>
          <dl className="kv">
            <div>
              <dt>config</dt>
              <dd>
                <CopyValue
                  label={t("Config path", "配置路径")}
                  value={status.config_path}
                />
              </dd>
            </div>
            <div>
              <dt>data</dt>
              <dd>
                <CopyValue
                  label={t("Data directory", "数据目录")}
                  value={status.data_dir}
                />
              </dd>
            </div>
            <div>
              <dt>{t("socket", "socket")}</dt>
              <dd>
                <CopyValue
                  label={t("Daemon socket", "daemon socket")}
                  value={status.socket_path}
                />
              </dd>
            </div>
            <div>
              <dt>{t("core binary", "内核 binary")}</dt>
              <dd>
                {status.core.binary ? (
                  <CopyValue
                    label={t("Core binary path", "内核 binary 路径")}
                    value={status.core.binary}
                  />
                ) : (
                  "—"
                )}
              </dd>
            </div>
            <div>
              <dt>last error</dt>
              <dd>{status.last_error ?? status.core.last_error ?? "—"}</dd>
            </div>
          </dl>
        </Card>

        <Card
          icon="shield"
          subtitle={t(
            "The helper exposes only fixed privileged operations; the daemon never runs as root.",
            "helper 只暴露固定特权操作，daemon 不以 root 运行。",
          )}
          title={t("System capabilities", "系统能力")}
        >
          <dl className="kv">
            <div>
              <dt>helper</dt>
              <dd>
                {helper ? (
                  <Badge tone={helper.available ? "success" : "warning"}>
                    {helper.available ? "available" : "unavailable"}
                  </Badge>
                ) : (
                  "—"
                )}
              </dd>
            </div>
            <div>
              <dt>{t("socket", "socket")}</dt>
              <dd>
                {helper?.socket_path ? (
                  <CopyValue
                    label={t("Helper socket path", "Helper socket 路径")}
                    value={helper.socket_path}
                  />
                ) : (
                  "—"
                )}
              </dd>
            </div>
            <div>
              <dt>TUN</dt>
              <dd>{helper?.tun_supported ? "supported" : "not verified"}</dd>
            </div>
            <div>
              <dt>system proxy</dt>
              <dd>
                {helper?.system_proxy_supported ? "supported" : "not verified"}
              </dd>
            </div>
            <div>
              <dt>message</dt>
              <dd>{helper?.message ?? "—"}</dd>
            </div>
          </dl>
        </Card>

        <Card
          icon="activity"
          subtitle={t(
            "SSE reconnects automatically; only events from the current session are kept here.",
            "SSE 断线会自动重连；这里只保留当前会话事件。",
          )}
          title={t("Recent events", "最近事件")}
        >
          {recentEvents.length === 0 ? (
            <EmptyState
              hint={t(
                "Events appear here after starting/stopping the core or changing config.",
                "启动/停止 core 或修改配置后会出现在这里。",
              )}
              icon="terminal"
              title={t("No events yet", "还没有事件")}
            />
          ) : (
            <ul className="event-list">
              {recentEvents.map((event) => (
                <li className="event-item" key={`${event.sequence}-${event.kind}`}>
                  <Badge tone="info">{event.kind}</Badge>
                  <span className="mono muted">{formatDate(event.timestamp)}</span>
                  <code className="event-payload">
                    {clampText(JSON.stringify(event.payload), 160)}
                  </code>
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>
    </div>
  );
}
