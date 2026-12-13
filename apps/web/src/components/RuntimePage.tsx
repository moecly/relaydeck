import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import type {
  AppConfig,
  RuntimeConnections,
  RuntimeHealth,
  RuntimeLogEntry,
  RuntimeProxies,
  RuntimeProviders,
  RuntimeTraffic,
} from "../api/types";
import { errorMessage } from "../format";
import {
  Badge,
  Banner,
  Button,
  Card,
  EmptyState,
  PageHeader,
  Spinner,
} from "./primitives";

function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

function delayTone(
  delay: number | undefined,
): "success" | "warning" | "danger" | "neutral" {
  if (delay === undefined) return "neutral";
  if (delay <= 150) return "success";
  if (delay <= 400) return "warning";
  return "danger";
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
  const [logsPaused, setLogsPaused] = useState(false);
  const [logFilter, setLogFilter] = useState("");
  const [level, setLevel] = useState("info");
  const [mode, setMode] = useState(config.network.mode);
  const [providers, setProviders] = useState<RuntimeProviders | null>(null);
  const [delays, setDelays] = useState<Record<string, string>>({});
  const [connectionQuery, setConnectionQuery] = useState("");
  const [showClosed, setShowClosed] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [trafficLive, setTrafficLive] = useState(false);
  const [logsLive, setLogsLive] = useState(false);
  const pausedRef = useRef(logsPaused);

  useEffect(() => {
    pausedRef.current = logsPaused;
  }, [logsPaused]);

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
      const [nextProxies, nextConnections, nextProviders] = await Promise.all([
        api.runtimeProxies(),
        api.runtimeConnections(),
        api.runtimeProviders().catch(() => null),
      ]);
      setProxies(nextProxies);
      setConnections(nextConnections);
      if (nextProviders) setProviders(nextProviders);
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
      (entry) => {
        if (pausedRef.current) return;
        setLogs((current) => [...current.slice(-299), entry]);
      },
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

  async function testDelay(name: string, group: boolean) {
    setBusy(`delay:${name}`);
    try {
      const result = await api.runtimeDelay({ name, group });
      setDelays((current) => ({
        ...current,
        [name]: result.error ? `失败: ${result.error}` : `${result.delay} ms`,
      }));
      if (result.error) {
        setError(result.error);
      } else {
        await load();
      }
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function refreshProvider(kind: string, name: string) {
    setBusy(`provider:${kind}:${name}`);
    try {
      setProviders(await api.refreshRuntimeProvider({ kind, name }));
      await load();
      onNotice(`provider ${name} 已刷新`);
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
        <Banner tone="danger">{error}</Banner>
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
  const closedConnections = connections?.closed ?? [];
  const query = connectionQuery.trim().toLowerCase();
  const filteredConnections = activeConnections.filter((connection) =>
    query.length === 0
      ? true
      : [
          connection.metadata.host,
          connection.metadata.destinationIp,
          connection.rule,
          connection.chains.join(" "),
        ]
          .join(" ")
          .toLowerCase()
          .includes(query),
  );
  const filteredLogs = logs.filter((entry) =>
    logFilter.trim().length === 0
      ? true
      : entry.payload.toLowerCase().includes(logFilter.trim().toLowerCase()),
  );

  return (
    <div className="page-stack">
      {error && <Banner tone="danger">{error}</Banner>}
      <PageHeader
        actions={
          <div className="button-row">
            <Badge tone={trafficLive ? "success" : "warning"}>
              traffic {trafficLive ? "live" : "offline"}
            </Badge>
            <Badge tone={logsLive ? "success" : "warning"}>
              logs {logsLive ? "live" : "offline"}
            </Badge>
            <Badge tone={health?.ready ? "success" : "danger"}>
              controller {health?.ready ? "ready" : "offline"}
            </Badge>
            <Button onClick={() => void load()} size="sm">
              刷新
            </Button>
          </div>
        }
        description="所有操作通过 daemon → mihomo external-controller，前端不直接访问内核 API。"
        eyebrow="RUNTIME"
        title="运行时工作台"
      />

      <div className="stat-grid">
        <Card className="stat-card">
          <span className="stat-label">Mode</span>
          <strong className="stat-value">{mode}</strong>
          <div className="button-row">
            {["rule", "global", "direct"].map((candidate) => (
              <Button
                key={candidate}
                disabled={busy === "mode" || mode === candidate}
                onClick={() => void changeMode(candidate)}
                size="sm"
                variant={mode === candidate ? "primary" : "secondary"}
              >
                {candidate}
              </Button>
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
                    <div className="button-row">
                      {delays[group.name] && (
                        <Badge tone="info">{delays[group.name]}</Badge>
                      )}
                      <Badge tone="info">{group.now ?? "—"}</Badge>
                      <Button
                        disabled={busy === `delay:${group.name}`}
                        onClick={() => void testDelay(group.name, true)}
                        size="sm"
                        variant="secondary"
                      >
                        整组测速
                      </Button>
                      {group.now && (
                        <Button
                          disabled={busy === `delay:${group.now}`}
                          onClick={() => void testDelay(group.now!, false)}
                          size="sm"
                          variant="secondary"
                        >
                          当前节点测速
                        </Button>
                      )}
                    </div>
                  </header>
                  {selector ? (
                    <div className="chip-row">
                      {group.members.map((member) => {
                        const node = proxies?.nodes[member];
                        const delay = node ? lastDelay(node.history) : undefined;
                        const current = group.now === member;
                        return (
                          <span className="chip-wrap" key={member}>
                            <button
                              className={`chip ${current ? "chip-active" : ""}`}
                              disabled={busy === `select:${group.name}:${member}`}
                              onClick={() => void selectNode(group.name, member)}
                              title={node?.type}
                            >
                              <span>{member}</span>
                              {delay !== undefined && (
                                <Badge tone={delayTone(delay)}>{delay} ms</Badge>
                              )}
                              {delays[member] && (
                                <Badge tone="info">{delays[member]}</Badge>
                              )}
                            </button>
                            <button
                              className="chip-delay"
                              disabled={busy === `delay:${member}`}
                              onClick={() => void testDelay(member, false)}
                              title={`测试 ${member} 延迟`}
                            >
                              ⚡
                            </button>
                          </span>
                        );
                      })}
                    </div>
                  ) : (
                    <div className="chip-row">
                      {group.members.slice(0, 40).map((member) => (
                        <span className="chip-wrap" key={member}>
                          <span
                            className={`chip ${group.now === member ? "chip-active" : ""}`}
                          >
                            {member}
                            {delays[member] && (
                              <Badge tone="info">{delays[member]}</Badge>
                            )}
                          </span>
                          <button
                            className="chip-delay"
                            disabled={busy === `delay:${member}`}
                            onClick={() => void testDelay(member, false)}
                            title={`测试 ${member} 延迟`}
                          >
                            ⚡
                          </button>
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
        actions={<Badge tone="neutral">{(providers?.proxies.length ?? 0) + (providers?.rules.length ?? 0)} 个</Badge>}
        icon="cloud"
        subtitle="provider 内容由 mihomo 管理；daemon 只列出元数据并触发刷新。"
        title="Provider"
      >
        {!providers || (providers.proxies.length === 0 && providers.rules.length === 0) ? (
          <EmptyState title="没有 provider" hint="配置 proxy-providers 或 rule-providers 后会显示。" />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>类型</th>
                  <th>名称</th>
                  <th>vehicle</th>
                  <th>条目</th>
                  <th>更新时间</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {[...providers.proxies, ...providers.rules].map((provider) => (
                  <tr key={`${provider.kind}:${provider.name}`}>
                    <td>
                      <Badge tone={provider.kind === "proxy" ? "info" : "neutral"}>
                        {provider.kind}
                      </Badge>
                    </td>
                    <td className="mono">{provider.name}</td>
                    <td className="mono">{provider.vehicle_type || "—"}</td>
                    <td className="mono">{provider.item_count}</td>
                    <td className="mono">{provider.updated_at ?? "—"}</td>
                    <td>
                      <Button
                        disabled={busy === `provider:${provider.kind}:${provider.name}`}
                        onClick={() =>
                          void refreshProvider(provider.kind, provider.name)
                        }
                        size="sm"
                        variant="secondary"
                      >
                        刷新
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>

      <Card
        title="连接"
        subtitle="关闭连接会直接作用于 mihomo；失败只影响该条操作。"
        actions={
          <div className="button-row">
            <input
              className="input input-compact"
              onChange={(event) => setConnectionQuery(event.target.value)}
              placeholder="搜索 host / rule / chain"
              value={connectionQuery}
            />
            <Button
              onClick={() => setShowClosed((current) => !current)}
              size="sm"
              variant={showClosed ? "primary" : "secondary"}
            >
              历史 {closedConnections.length}
            </Button>
            <Button
              disabled={busy === "close-all" || activeConnections.length === 0}
              onClick={() => void closeAll()}
              size="sm"
              variant="danger"
            >
              关闭全部
            </Button>
          </div>
        }
      >
        {filteredConnections.length === 0 ? (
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
                {filteredConnections.map((connection) => (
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
                      <Button
                        disabled={busy === `close:${connection.id}`}
                        onClick={() => void closeConnection(connection.id)}
                        size="sm"
                      >
                        关闭
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {showClosed && (
          <>
            <div className="section-divider" />
            {closedConnections.length === 0 ? (
              <EmptyState
                title="没有连接历史"
                hint="daemon 会在轮询快照时保留最近 200 条已关闭连接。"
              />
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>目标</th>
                      <th>链路</th>
                      <th>规则</th>
                      <th>流量</th>
                    </tr>
                  </thead>
                  <tbody>
                    {closedConnections
                      .filter((connection) =>
                        query.length === 0
                          ? true
                          : [
                              connection.metadata.host,
                              connection.metadata.destinationIp,
                              connection.rule,
                              connection.chains.join(" "),
                            ]
                              .join(" ")
                              .toLowerCase()
                              .includes(query),
                      )
                      .map((connection) => (
                        <tr key={`closed:${connection.id}`}>
                          <td>
                            <strong>
                              {connection.metadata.host ||
                                `${connection.metadata.destinationIp}:${connection.metadata.destinationPort}`}
                            </strong>
                          </td>
                          <td className="mono">
                            {connection.chains.join(" → ") || "DIRECT"}
                          </td>
                          <td className="mono">{connection.rule || "—"}</td>
                          <td className="mono">
                            ↓ {formatBytes(connection.download)} · ↑{" "}
                            {formatBytes(connection.upload)}
                          </td>
                        </tr>
                      ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        )}
      </Card>

      <Card
        title="内核日志"
        subtitle="通过 mihomo /logs WebSocket 转发；只保留本页面最近 300 条。"
        actions={
          <div className="button-row">
            <input
              className="input input-compact"
              onChange={(event) => setLogFilter(event.target.value)}
              placeholder="过滤日志"
              value={logFilter}
            />
            <Button
              onClick={() => setLogsPaused((current) => !current)}
              size="sm"
              variant={logsPaused ? "primary" : "secondary"}
            >
              {logsPaused ? "继续" : "暂停"}
            </Button>
            <Button onClick={() => setLogs([])} size="sm" variant="secondary">
              清空
            </Button>
            <select
              className="input input-compact"
              value={level}
              onChange={(event) => setLevel(event.target.value)}
            >
              <option value="error">error</option>
              <option value="warning">warning</option>
              <option value="info">info</option>
              <option value="debug">debug</option>
            </select>
          </div>
        }
      >
        {filteredLogs.length === 0 ? (
          <EmptyState title="还没有日志" hint="mihomo 产生日志后会实时显示。" />
        ) : (
          <ul className="log-list">
            {filteredLogs
              .slice()
              .reverse()
              .map((entry, index) => (
                <li key={`${filteredLogs.length - index}-${entry.payload.slice(0, 16)}`}>
                  <Badge
                    tone={
                      entry.type === "error"
                        ? "danger"
                        : entry.type === "warning"
                          ? "warning"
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
