import type {
  AppConfig,
  DaemonEvent,
  DaemonStatus,
  HelperStatus,
  Profile,
  UpdateStatus,
} from "../api/types";
import {
  Badge,
  Card,
  EmptyState,
  coreTone,
  formatDate,
  formatUptime,
} from "./ui";

export function StatusPage({
  status,
  config,
  profiles,
  helper,
  updateStatus,
  events,
  busy,
  onRefresh,
  onCore,
}: {
  status: DaemonStatus | null;
  config: AppConfig | null;
  profiles: Profile[];
  helper: HelperStatus | null;
  updateStatus: UpdateStatus | null;
  events: DaemonEvent[];
  busy: boolean;
  onRefresh: () => void;
  onCore: (action: "start" | "stop" | "reload") => Promise<void>;
}) {
  if (!status) {
    return (
      <Card>
        <EmptyState title="尚未连接 daemon" hint="检查 token 与 daemon 状态后重试。" />
      </Card>
    );
  }

  const active = profiles.find((profile) => profile.id === status.active_profile);
  const recentEvents = events.slice(-8).reverse();

  return (
    <div className="page-stack">
      <div className="hero">
        <div>
          <span className="eyebrow">OVERVIEW</span>
          <h1>运行概览</h1>
          <p className="muted">
            daemon 是唯一状态所有者。这里的操作通过 loopback HTTP API 下发。
          </p>
        </div>
        <button className="btn" onClick={onRefresh} disabled={busy}>
          刷新
        </button>
      </div>

      <div className="stat-grid">
        <Card className="stat-card">
          <span className="stat-label">Daemon</span>
          <strong className="stat-value">{status.daemon_version}</strong>
          <span className="muted">
            PID {status.pid} · uptime {formatUptime(status.uptime_secs)}
          </span>
          <div className="stat-foot">
            <Badge tone="green">protocol {status.protocol}</Badge>
            <span className="mono muted">{status.socket_path}</span>
          </div>
        </Card>
        <Card className="stat-card">
          <span className="stat-label">Core</span>
          <strong className="stat-value">
            <Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>
          </strong>
          <span className="muted">
            {status.core.kind}
            {status.core.pid ? ` · pid ${status.core.pid}` : ""}
          </span>
          <span className="muted">{status.core.message}</span>
        </Card>
        <Card className="stat-card">
          <span className="stat-label">Web</span>
          <strong className="stat-value">{status.web.enabled ? "enabled" : "disabled"}</strong>
          <span className="muted mono">{status.web.url}</span>
          <span className="muted">
            {config ? `${config.network.mixed_port} mixed-port` : "配置未加载"}
          </span>
        </Card>
        <Card className="stat-card">
          <span className="stat-label">Active profile</span>
          <strong className="stat-value">{active?.name ?? "未选择"}</strong>
          <span className="muted">{status.profile_count} profiles</span>
          <span className="muted">
            {updateStatus ? `update: ${updateStatus.state}` : "update: unknown"}
          </span>
        </Card>
      </div>

      <div className="two-column">
        <Card
          title="核心控制"
          subtitle="fake core 用于无 mihomo 环境的生命周期验证。"
          actions={
            <Badge tone={coreTone(status.core.state)}>{status.core.state}</Badge>
          }
        >
          <div className="button-row">
            <button
              className="btn btn-primary"
              disabled={busy || status.core.state === "running"}
              onClick={() => void onCore("start")}
            >
              启动
            </button>
            <button
              className="btn"
              disabled={busy || status.core.state !== "running"}
              onClick={() => void onCore("reload")}
            >
              重载配置
            </button>
            <button
              className="btn btn-danger"
              disabled={busy || status.core.state === "stopped"}
              onClick={() => void onCore("stop")}
            >
              停止
            </button>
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

        <Card title="系统能力" subtitle="helper 只暴露固定特权操作。">
          <dl className="kv">
            <div>
              <dt>helper</dt>
              <dd>
                {helper ? (
                  <Badge tone={helper.available ? "green" : "yellow"}>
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
              <dd>{helper?.system_proxy_supported ? "supported" : "not verified"}</dd>
            </div>
            <div>
              <dt>message</dt>
              <dd>{helper?.message ?? "—"}</dd>
            </div>
          </dl>
        </Card>
      </div>

      <Card title="最近事件" subtitle="SSE 断线会自动重连；这里只保留当前会话事件。">
        {recentEvents.length === 0 ? (
          <EmptyState title="还没有事件" hint="启动/停止 core 或修改配置后会出现在这里。" />
        ) : (
          <ul className="event-list">
            {recentEvents.map((event) => (
              <li key={`${event.sequence}-${event.kind}`}>
                <Badge tone="blue">{event.kind}</Badge>
                <span className="mono muted">{formatDate(event.timestamp)}</span>
                <code className="event-payload">
                  {JSON.stringify(event.payload).slice(0, 160)}
                </code>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}
