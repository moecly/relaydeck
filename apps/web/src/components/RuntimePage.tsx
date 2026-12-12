import { useCallback, useEffect, useState } from "react";
import { api, ApiError } from "../api/client";
import type {
  AppConfig,
  RuntimeConnections,
  RuntimeHealth,
  RuntimeLogEntry,
  RuntimeProxies,
  RuntimeTraffic,
} from "../api/types";
import { Badge, Card, EmptyState, ErrorBanner, Spinner } from "./ui";

function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error ? error.message : "操作失败";
}

function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

function delayTone(delay: number | undefined): "green" | "yellow" | "red" | "neutral" {
  if (delay === undefined) return "neutral";
  if (delay <= 150) return "green";
  if (delay <= 400) return "yellow";
  return "red";
}

function lastDelay(history: { delay: number }[]) {
  for (let index = history.length - 1; index >= 0; index -= 1) {
    if (history[index].delay > 0) return history[index].delay;
  }
  return undefined;
}

export function RuntimePage({
  config,
  onNotice,
}: {
  config: AppConfig;
  onNotice: (message: string) => void;
}) {
  const [proxies, setProxies] = useState<RuntimeProxies | null>(null);
  const [connections, setConnections] = useState<RuntimeConnections | null>(null);
  const [health, setHealth] = useState<RuntimeHealth | null>(null);
  const [traffic, setTraffic] = useState<RuntimeTraffic>({ up: 0, down: 0 });
  const [logs, setLogs] = useState<RuntimeLogEntry[]>([]);
  const [level, setLevel] = useState("info");
  const [mode, setMode] = useState(config.network.mode);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [trafficLive, setTrafficLive] = useState(false);
  const [logsLive, setLogsLive] = useState(false);

  const unavailable = health !== null && !health.ready;

  const load = useCallback(async () => {
    try {
      const nextHealth = await api.runtimeHealth();
      setHealth(nextHealth);
      if (!nextHealth.ready) {
        setProxies(null);
        setConnections(null);
        setError(nextHealth.error ?? "external-controller is not ready");
        return;
      }
      const [nextProxies, nextConnections] = await Promise.all([
        api.runtimeProxies(),
        api.runtimeConnections(),
      ]);
      setProxies(nextProxies);
      setConnections(nextConnections);
      setMode(nextProxies.mode);
      setError(null);
    } catch (nextError) {
      setError(errorMessage(nextError));
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(timer);
  }, [load]);

  useEffect(() => {
    const controller = new AbortController();
    void api.streamRuntimeTraffic(setTraffic, controller.signal, setTrafficLive);
    return () => controller.abort();
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    setLogs([]);
    void api.streamRuntimeLogs(
      level,
      (entry) => setLogs((current) => [...current.slice(-299), entry]),
      controller.signal,
      setLogsLive,
    );
    return () => controller.abort();
  }, [level]);

  async function selectNode(group: string, name: string) {
    setBusy(`select:${group}:${name}`);
    try {
      const result = await api.selectRuntimeProxy(group, name);
      await load();
      onNotice(
        `${group} → ${name}${result.followed_group ? `（父组 ${result.followed_group}）` : ""}`,
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function changeMode(next: string) {
    setBusy("mode");
    try {
      const result = await api.setRuntimeMode(next);
      setMode(result.mode);
      await load();
      onNotice(`运行模式：${result.mode}`);
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function closeConnection(id: string) {
    setBusy(`close:${id}`);
    try {
      await api.closeRuntimeConnection(id);
      await load();
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function closeAll() {
    if (!window.confirm("关闭全部活动连接？")) return;
    setBusy("close-all");
    try {
      const result = await api.closeAllRuntimeConnections();
      await load();
      onNotice(`已关闭 ${result.closed} 条连接`);
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  if (error && unavailable) {
    return (
      <Card>
        <EmptyState
          title="运行时代理数据不可用"
          hint="fake core 不提供 external-controller；请在设置中切换到真实 mihomo 并启动 core。"
        />
        <ErrorBanner message={error} />
      </Card>
    );
  }

  if (!proxies && !error) {
    return (
      <Card>
        <Spinner label="读取运行时代理与连接…" />
      </Card>
    );
  }

  const visibleGroups = proxies?.groups.filter((group) => !group.hidden) ?? [];
  const activeConnections = connections?.connections ?? [];

  return (
    <div className="page-stack">
      {error && <ErrorBanner message={error} />}
      <div className="hero">
        <div>
          <span className="eyebrow">RUNTIME</span>
          <h1>运行时工作台</h1>
          <p className="muted">
            所有操作通过 daemon → mihomo external-controller，前端不直接访问内核 API。
          </p>
        </div>
        <div className="button-row">
          <Badge tone={trafficLive ? "green" : "yellow"}>
            traffic {trafficLive ? "live" : "offline"}
          </Badge>
          <Badge tone={logsLive ? "green" : "yellow"}>
            logs {logsLive ? "live" : "offline"}
          </Badge>
          <Badge tone={health?.ready ? "green" : "red"}>
            controller {health?.ready ? "ready" : "offline"}
          </Badge>
          <button className="btn" onClick={() => void load()}>
            刷新
          </button>
        </div>
      </div>

      <div className="stat-grid">
        <Card className="stat-card">
          <span className="stat-label">Mode</span>
          <strong className="stat-value">{mode}</strong>
          <div className="button-row">
            {["rule", "global", "direct"].map((candidate) => (
              <button
                key={candidate}
                className={`btn btn-small ${mode === candidate ? "btn-primary" : ""}`}
                disabled={busy === "mode" || mode === candidate}
                onClick={() => void changeMode(candidate)}
              >
                {candidate}
              </button>
            ))}
          </div>
        </Card>
        <Card className="stat-card">
          <span className="stat-label">Traffic</span>
          <strong className="stat-value">
            ↓ {formatBytes(traffic.down)}/s
          </strong>
          <span className="muted">↑ {formatBytes(traffic.up)}/s</span>
        </Card>
        <Card className="stat-card">
          <span className="stat-label">Connections</span>
          <strong className="stat-value">{activeConnections.length}</strong>
          <span className="muted">
            ↓ {formatBytes(connections?.downloadTotal ?? 0)} · ↑{" "}
            {formatBytes(connections?.uploadTotal ?? 0)}
          </span>
        </Card>
        <Card className="stat-card">
          <span className="stat-label">Core</span>
          <strong className="stat-value">
            {health?.version ?? proxies?.version
              ? `mihomo ${health?.version ?? proxies?.version}`
              : "mihomo"}
          </strong>
          <span className="muted">
            {health?.mode ?? mode} · {visibleGroups.length} groups
          </span>
        </Card>
      </div>

      <Card
        title="代理组"
        subtitle="Selector 可直接切换节点；URLTest/Fallback 显示当前选择与延迟。"
      >
        {visibleGroups.length === 0 ? (
          <EmptyState title="没有代理组" hint="配置中需要 proxy-groups。" />
        ) : (
          <div className="proxy-groups">
            {visibleGroups.map((group) => {
              const selector = group.kind.toLowerCase() === "selector";
              return (
                <section className="proxy-group" key={group.name}>
                  <header>
                    <div>
                      <strong>{group.name}</strong>
                      <span className="muted"> {group.kind}</span>
                    </div>
                    <Badge tone="blue">{group.now ?? "—"}</Badge>
                  </header>
                  {selector ? (
                    <div className="chip-row">
                      {group.members.map((member) => {
                        const node = proxies?.nodes[member];
                        const delay = node ? lastDelay(node.history) : undefined;
                        const current = group.now === member;
                        return (
                          <button
                            key={member}
                            className={`chip ${current ? "chip-active" : ""}`}
                            disabled={busy === `select:${group.name}:${member}`}
                            onClick={() => void selectNode(group.name, member)}
                            title={node?.type}
                          >
                            <span>{member}</span>
                            {delay !== undefined && (
                              <Badge tone={delayTone(delay)}>{delay} ms</Badge>
                            )}
                          </button>
                        );
                      })}
                    </div>
                  ) : (
                    <div className="chip-row">
                      {group.members.slice(0, 40).map((member) => (
                        <span
                          className={`chip ${group.now === member ? "chip-active" : ""}`}
                          key={member}
                        >
                          {member}
                        </span>
                      ))}
                      {group.members.length > 40 && (
                        <span className="muted">+{group.members.length - 40} more</span>
                      )}
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        )}
      </Card>

      <Card
        title="连接"
        subtitle="关闭连接会直接作用于 mihomo；失败只影响该条操作。"
        actions={
          <button
            className="btn btn-small btn-danger"
            disabled={busy === "close-all" || activeConnections.length === 0}
            onClick={() => void closeAll()}
          >
            关闭全部
          </button>
        }
      >
        {activeConnections.length === 0 ? (
          <EmptyState title="没有活动连接" hint="产生代理流量后会出现在这里。" />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>目标</th>
                  <th>链路</th>
                  <th>规则</th>
                  <th>流量</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {activeConnections.map((connection) => (
                  <tr key={connection.id}>
                    <td>
                      <strong>
                        {connection.metadata.host ||
                          `${connection.metadata.destinationIp}:${connection.metadata.destinationPort}`}
                      </strong>
                      <span className="muted mono">
                        {" "}
                        {connection.metadata.network} {connection.metadata.type}
                      </span>
                    </td>
                    <td className="mono">{connection.chains.join(" → ") || "DIRECT"}</td>
                    <td>
                      <span className="mono">{connection.rule}</span>
                      {connection.rulePayload && (
                        <span className="muted"> {connection.rulePayload}</span>
                      )}
                    </td>
                    <td className="mono">
                      ↓ {formatBytes(connection.download)} · ↑ {formatBytes(connection.upload)}
                    </td>
                    <td>
                      <button
                        className="btn btn-small"
                        disabled={busy === `close:${connection.id}`}
                        onClick={() => void closeConnection(connection.id)}
                      >
                        关闭
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>

      <Card
        title="内核日志"
        subtitle="通过 mihomo /logs WebSocket 转发；只保留本页面最近 300 条。"
        actions={
          <select
            className="input compact"
            value={level}
            onChange={(event) => setLevel(event.target.value)}
          >
            <option value="error">error</option>
            <option value="warning">warning</option>
            <option value="info">info</option>
            <option value="debug">debug</option>
          </select>
        }
      >
        {logs.length === 0 ? (
          <EmptyState title="还没有日志" hint="mihomo 产生日志后会实时显示。" />
        ) : (
          <ul className="log-list">
            {logs
              .slice()
              .reverse()
              .map((entry, index) => (
                <li key={`${logs.length - index}-${entry.payload.slice(0, 16)}`}>
                  <Badge
                    tone={
                      entry.type === "error"
                        ? "red"
                        : entry.type === "warning"
                          ? "yellow"
                          : "neutral"
                    }
                  >
                    {entry.type || "log"}
                  </Badge>
                  <code>{entry.payload}</code>
                </li>
              ))}
          </ul>
        )}
      </Card>
    </div>
  );
}
