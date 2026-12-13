import { useEffect, useState } from "react";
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
  Button,
  Card,
  EmptyState,
  PageHeader,
} from "./primitives";
import { Icon } from "./icons";
import {
  clampText,
  coreTone,
  formatBytes,
  formatDate,
  formatUptime,
  parseSubscriptionUserinfo,
} from "../format";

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
  const [runtimeHealth, setRuntimeHealth] = useState<RuntimeHealth | null>(null);
  const [runtimeConnections, setRuntimeConnections] =
    useState<RuntimeConnections | null>(null);

  useEffect(() => {
    let cancelled = false;
    async function loadRuntime() {
      try {
        const health = await api.runtimeHealth();
        if (!cancelled) setRuntimeHealth(health);
        if (health.ready) {
          const connections = await api.runtimeConnections();
          if (!cancelled) setRuntimeConnections(connections);
        }
      } catch {
        if (!cancelled) setRuntimeConnections(null);
      }
    }
    void loadRuntime();
    const timer = window.setInterval(() => void loadRuntime(), 5000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  if (!status) {
    return (
      <Card>
        <EmptyState
          hint="检查 token 与 daemon 状态后重试。"
          icon="server"
          title="尚未连接 daemon"
        />
      </Card>
    );
  }

  const active = profiles.find((profile) => profile.id === status.active_profile);
  const quota = parseSubscriptionUserinfo(active?.subscription_userinfo);
  const recentEvents = events.slice(-8).reverse();

  return (
    <div className="page-stack">
      <PageHeader
        description="daemon 是唯一状态所有者。这里的操作通过 loopback HTTP API 下发。"
        eyebrow="OVERVIEW"
        title="运行概览"
      />

      <div className="stat-grid">
        <Card className="stat-card">
          <span className="stat-label">Daemon</span>
          <strong className="stat-value">{status.daemon_version}</strong>
          <span className="stat-note">
            PID {status.pid} · uptime {formatUptime(status.uptime_secs)}
          </span>
          <div className="stat-foot">
            <Badge tone="accent">protocol {status.protocol}</Badge>
            <span className="mono truncate">{status.socket_path}</span>
          </div>
        </Card>

        <Card className="stat-card">
          <span className="stat-label">Core</span>
          <strong className="stat-value">
            <Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>
          </strong>
          <span className="stat-note">
            {status.core.kind}
            {status.core.pid ? ` · pid ${status.core.pid}` : ""}
          </span>
          <span className="stat-note">{status.core.message || "—"}</span>
          <span className="stat-note mono truncate">
            {status.core.binary ?? "binary not resolved"} ·{" "}
            {status.core.managed ? status.core.channel : "external"}
          </span>
        </Card>

        <Card className="stat-card">
          <span className="stat-label">Web</span>
          <strong className="stat-value">{status.web.enabled ? "enabled" : "disabled"}</strong>
          <span className="stat-note mono">{status.web.url}</span>
          <span className="stat-note">
            {config ? `${config.network.mixed_port} mixed-port` : "配置未加载"}
          </span>
        </Card>

        <Card className="stat-card">
          <span className="stat-label">Active profile</span>
          <strong className="stat-value">{active?.name ?? "未选择"}</strong>
          <span className="stat-note">{status.profile_count} profiles</span>
          <span className="stat-note">
            update: {updateStatus ? updateStatus.state : "unknown"}
          </span>
          <span className="stat-note">
            {quota
              ? `订阅 ↓ ${formatBytes(quota.download ?? 0)} · ↑ ${formatBytes(
                  quota.upload ?? 0,
                )}${quota.total ? ` / ${formatBytes(quota.total)}` : ""}${
                  quota.expire
                    ? ` · 到期 ${formatDate(new Date(quota.expire * 1000).toISOString())}`
                    : ""
                }`
              : "订阅配额未上报"}
          </span>
        </Card>

        <Card className="stat-card">
          <span className="stat-label">Runtime</span>
          <strong className="stat-value">
            {runtimeHealth?.ready ? runtimeHealth.version ?? "ready" : "offline"}
          </strong>
          <span className="stat-note">
            {runtimeConnections?.connections.length ?? 0} connections · ↓{" "}
            {formatBytes(runtimeConnections?.downloadTotal ?? 0)} · ↑{" "}
            {formatBytes(runtimeConnections?.uploadTotal ?? 0)}
          </span>
          <span className="stat-note">
            TUN {config?.tun.enabled ? "on" : "off"} ·{" "}
            {runtimeHealth?.mode ?? "mode unknown"}
          </span>
        </Card>
      </div>

      <Card
        actions={
          <Badge tone={status.onboarding.completed ? "success" : "warning"}>
            {status.onboarding.steps.filter((step) => step.done).length}/
            {status.onboarding.steps.length}
          </Badge>
        }
        icon="activity"
        subtitle="新机器按顺序完成内核与订阅后即可启动代理。"
        title="首次启动"
      >
        <div className="onboarding-list">
          {status.onboarding.steps.map((step, index) => (
            <div className="onboarding-step" key={step.id}>
              <Badge tone={step.done ? "success" : "warning"}>
                {step.done ? "done" : `step ${index + 1}`}
              </Badge>
              <div>
                <strong>{step.title}</strong>
                <p className="muted">{step.hint}</p>
              </div>
            </div>
          ))}
        </div>
      </Card>

      <div className="two-column">
        <Card
          actions={<Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>}
          icon="server"
          subtitle="fake core 用于无 mihomo 环境的生命周期验证。"
          title="核心控制"
        >
          <div className="button-row">
            <Button
              disabled={busy || status.core.state === "running"}
              icon={<Icon name="activity" size={15} />}
              onClick={() => void onCore("start")}
              variant="primary"
            >
              启动
            </Button>
            <Button
              disabled={busy || status.core.state !== "running"}
              icon={<Icon name="refresh" size={15} />}
              onClick={() => void onCore("reload")}
              variant="secondary"
            >
              重载配置
            </Button>
            <Button
              disabled={busy || status.core.state === "stopped"}
              icon={<Icon name="x" size={15} />}
              onClick={() => void onCore("stop")}
              variant="danger"
            >
              停止
            </Button>
          </div>
          <dl className="kv">
            <div>
              <dt>config</dt>
              <dd className="mono">{status.config_path}</dd>
            </div>
            <div>
              <dt>data</dt>
              <dd className="mono">{status.data_dir}</dd>
            </div>
            <div>
              <dt>last error</dt>
              <dd>{status.last_error ?? status.core.last_error ?? "—"}</dd>
            </div>
          </dl>
        </Card>

        <Card
          icon="shield"
          subtitle="helper 只暴露固定特权操作，daemon 不以 root 运行。"
          title="系统能力"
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
      </div>

      <Card
        icon="activity"
        subtitle="SSE 断线会自动重连；这里只保留当前会话事件。"
        title="最近事件"
      >
        {recentEvents.length === 0 ? (
          <EmptyState
            hint="启动/停止 core 或修改配置后会出现在这里。"
            icon="terminal"
            title="还没有事件"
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
  );
}
