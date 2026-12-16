import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import type {
  AppConfig,
  RuntimeConnection,
  RuntimeConnections,
  RuntimeHealth,
  RuntimeLogEntry,
  RuntimeProxies,
  RuntimeProxyNode,
  RuntimeProviders,
  RuntimeTraffic,
} from "../api/types";
import { errorMessage, formatBytes } from "../format";
import { useI18n } from "../i18n";
import { ConfirmDialog } from "./Modal";
import { Icon } from "./icons";
import {
  ProxyNodeList,
  delayTone,
  lastDelay,
  type DelayDisplay,
} from "./ProxyControls";
import { SelectField } from "./SelectField";
import {
  Badge,
  Banner,
  Button,
  Card,
  EmptyState,
  KpiItem,
  KpiStrip,
  PageHeader,
  SegmentedControl,
  Spinner,
} from "./primitives";

type RuntimeTab = "proxies" | "connections" | "logs";
type ProxySort = "default" | "delay" | "name";

function matchesConnection(connection: RuntimeConnection, query: string) {
  if (!query) return true;
  return [
    connection.metadata.host,
    connection.metadata.destinationIp,
    connection.rule,
    connection.chains.join(" "),
  ]
    .join(" ")
    .toLowerCase()
    .includes(query);
}

function displayedDelayMs(display: DelayDisplay | undefined) {
  if (!display) return undefined;
  const match = /^(\d+)\s*ms$/.exec(display.label.trim());
  return match ? Number(match[1]) : undefined;
}

function sortProxyMembers(
  members: string[],
  nodes: Record<string, RuntimeProxyNode>,
  delays: Record<string, DelayDisplay>,
  sort: ProxySort,
) {
  if (sort === "default") return members;
  const sorted = [...members];
  if (sort === "name") {
    return sorted.sort((left, right) =>
      left.localeCompare(right, undefined, { numeric: true }),
    );
  }
  const delayOf = (name: string) =>
    displayedDelayMs(delays[name]) ?? lastDelay(nodes[name]?.history ?? []);
  return sorted.sort((left, right) => {
    const leftDelay = delayOf(left);
    const rightDelay = delayOf(right);
    if (leftDelay === undefined && rightDelay === undefined) return 0;
    if (leftDelay === undefined) return 1;
    if (rightDelay === undefined) return -1;
    return leftDelay - rightDelay;
  });
}

export function RuntimePage({
  config,
  onNotice,
}: {
  config: AppConfig;
  onNotice: (message: string) => void;
}) {
  const { t } = useI18n();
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
  const [delays, setDelays] = useState<Record<string, DelayDisplay>>({});
  const [delayRunning, setDelayRunning] = useState(false);
  const [pendingGroups, setPendingGroups] = useState<Record<string, boolean>>({});
  const [pendingNodes, setPendingNodes] = useState<Record<string, boolean>>({});
  const [tab, setTab] = useState<RuntimeTab>("proxies");
  const [proxyQuery, setProxyQuery] = useState("");
  const [nodeTypeFilter, setNodeTypeFilter] = useState("all");
  const [proxySort, setProxySort] = useState<ProxySort>("default");
  const [groupOverrides, setGroupOverrides] = useState<Record<string, boolean>>({});
  const [providersOpen, setProvidersOpen] = useState(false);
  const [connectionQuery, setConnectionQuery] = useState("");
  const [showClosed, setShowClosed] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [trafficLive, setTrafficLive] = useState(false);
  const [logsLive, setLogsLive] = useState(false);
  const [confirmCloseAll, setConfirmCloseAll] = useState(false);
  const pausedRef = useRef(logsPaused);
  const delayAbortRef = useRef<AbortController | null>(null);
  const loadVersionRef = useRef(0);

  useEffect(() => {
    pausedRef.current = logsPaused;
  }, [logsPaused]);

  useEffect(() => {
    return () => {
      delayAbortRef.current?.abort();
    };
  }, []);

  const runtimeReady = health?.ready === true;
  const offline = health !== null && !runtimeReady;
  const canAutoStart =
    config.core.kind === "mihomo" &&
    config.core.auto_start &&
    Boolean(config.active_profile);
  const actionsOffline = offline && !canAutoStart;

  const load = useCallback(async () => {
    const version = ++loadVersionRef.current;
    try {
      const nextHealth = await api.runtimeHealth();
      if (version !== loadVersionRef.current) return;
      setHealth(nextHealth);
      const nextProxies = await api.runtimeProxies().catch((nextError) => {
        if (nextHealth.ready) throw nextError;
        return null;
      });
      if (version !== loadVersionRef.current) return;
      if (nextProxies) setProxies(nextProxies);
      if (!nextHealth.ready) {
        setConnections(null);
        setError(
          nextProxies
            ? null
            : (nextHealth.error ??
              t("external-controller is not ready", "external-controller 尚未就绪")),
        );
        return;
      }
      if (!nextProxies) {
        throw new Error(
          t("Runtime proxy data is unavailable.", "运行时代理数据不可用。"),
        );
      }
      const [nextConnections, nextProviders] = await Promise.all([
        api.runtimeConnections(),
        api.runtimeProviders().catch(() => null),
      ]);
      if (version !== loadVersionRef.current) return;
      setConnections(nextConnections);
      if (nextProviders) setProviders(nextProviders);
      setMode(nextProxies.mode);
      setError(null);
    } catch (nextError) {
      if (version !== loadVersionRef.current) return;
      setError(errorMessage(nextError));
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(timer);
  }, [load]);

  useEffect(() => {
    if (!runtimeReady) {
      setTrafficLive(false);
      return;
    }
    const controller = new AbortController();
    void api.streamRuntimeTraffic(setTraffic, controller.signal, setTrafficLive);
    return () => controller.abort();
  }, [runtimeReady]);

  useEffect(() => {
    if (!runtimeReady) {
      setLogsLive(false);
      return;
    }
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
  }, [level, runtimeReady]);

  async function selectNode(group: string, name: string) {
    setBusy(`select:${group}:${name}`);
    try {
      const result = await api.selectRuntimeProxy(group, name);
      await load();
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
      onNotice(
        t("Runtime mode: {mode}", "运行模式：{mode}", { mode: result.mode }),
      );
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
    setBusy("close-all");
    try {
      const result = await api.closeAllRuntimeConnections();
      await load();
      onNotice(
        t("Closed {count} connection(s).", "已关闭 {count} 条连接。", {
          count: result.closed,
        }),
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
      setConfirmCloseAll(false);
    }
  }

  async function testDelay(name: string, group: boolean) {
    if (delayRunning || busy) return;
    const groupInfo = group
      ? visibleGroups.find((item) => item.name === name)
      : undefined;
    const members = group ? (groupInfo?.members ?? []) : [name];
    const errorLabel = (error: string) =>
      /timeout|timed out|504/i.test(error)
        ? t("Timeout", "超时")
        : t("Error", "失败");
    setDelayRunning(true);
    setPendingGroups(group ? { [name]: true } : {});
    setPendingNodes(
      Object.fromEntries(members.map((member) => [member, true])),
    );
    setError(null);
    const controller = new AbortController();
    delayAbortRef.current = controller;
    try {
      const result = await api.runtimeDelayStream(
        { name, group },
        (node) => {
          setDelays((current) => ({
            ...current,
            [node.name]: node.error
              ? {
                  label: errorLabel(node.error),
                  tone: "danger",
                  title: node.error,
                }
              : {
                  label: `${node.delay} ms`,
                  tone: delayTone(node.delay),
                },
          }));
          setPendingNodes((current) => {
            if (!current[node.name]) return current;
            const next = { ...current };
            delete next[node.name];
            return next;
          });
        },
        controller.signal,
      );
      const failedCount = result.results.filter((item) => item.error).length;
      setDelays((current) => {
        const next = { ...current };
        for (const item of result.results) {
          next[item.name] = item.error
            ? {
                label: errorLabel(item.error),
                tone: "danger",
                title: item.error,
              }
            : {
                label: `${item.delay} ms`,
                tone: delayTone(item.delay),
              };
        }
        if (group) {
          next[name] = result.error
            ? {
                label:
                  result.results.length > 0
                    ? t("all failed", "全部失败")
                    : t("failed", "失败"),
                tone: "danger",
                title: result.error,
              }
            : {
                label: `${result.delay} ms`,
                tone: failedCount > 0 ? "warning" : delayTone(result.delay),
                title:
                  failedCount > 0
                    ? t(
                        "Average of successful members; {count} failed",
                        "成功节点平均延迟；{count} 个失败",
                        { count: failedCount },
                      )
                    : t(
                        "Average of successful members",
                        "成功节点平均延迟",
                      ),
              };
        } else {
          next[name] = result.error
            ? {
                label: errorLabel(result.error),
                tone: "danger",
                title: result.error,
              }
            : {
                label: `${result.delay} ms`,
                tone: delayTone(result.delay),
              };
        }
        return next;
      });
      if (result.error) {
        setError(result.error);
      } else {
        await load();
      }
    } catch (nextError) {
      if (!controller.signal.aborted) {
        setError(errorMessage(nextError));
      }
    } finally {
      if (delayAbortRef.current === controller) {
        delayAbortRef.current = null;
      }
      setDelayRunning(false);
      setPendingGroups({});
      setPendingNodes({});
    }
  }

  async function refreshProvider(kind: string, name: string) {
    setBusy(`provider:${kind}:${name}`);
    try {
      setProviders(await api.refreshRuntimeProvider({ kind, name }));
      await load();
      onNotice(
        t("Provider {name} refreshed.", "provider {name} 已刷新。", { name }),
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  if (error && !proxies) {
    return (
      <Card>
        <EmptyState
          title={t(
            "Runtime proxy data unavailable",
            "运行时代理数据不可用",
          )}
          hint={t(
            config.core.kind === "fake"
              ? "The fake core does not provide external-controller. Switch to real mihomo in Settings and start the core."
              : "Mihomo is not running or external-controller is not ready. Start the core in Settings and check the controller address and secret.",
            config.core.kind === "fake"
              ? "fake core 不提供 external-controller；请在设置中切换到真实 mihomo 并启动 core。"
              : "mihomo 未启动或 external-controller 未就绪；请在设置中启动 core，并检查控制器地址和 secret。",
          )}
        />
        <Banner
          action={
            <Button onClick={() => void load()} size="sm" variant="secondary">
              {t("Retry", "重试")}
            </Button>
          }
          tone="danger"
        >
          {error}
        </Banner>
      </Card>
    );
  }

  if (!proxies && !error) {
    return (
      <Card>
        <Spinner
          label={t(
            "Reading runtime proxies and connections…",
            "读取运行时代理与连接…",
          )}
        />
      </Card>
    );
  }

  const visibleGroups = proxies?.groups.filter((group) => !group.hidden) ?? [];
  const activeConnections = connections?.connections ?? [];
  const closedConnections = connections?.closed ?? [];
  const query = connectionQuery.trim().toLowerCase();
  const filteredConnections = activeConnections.filter((connection) =>
    matchesConnection(connection, query),
  );
  const filteredClosedConnections = closedConnections.filter((connection) =>
    matchesConnection(connection, query),
  );
  const filteredLogs = logs.filter((entry) =>
    logFilter.trim().length === 0
      ? true
      : entry.payload.toLowerCase().includes(logFilter.trim().toLowerCase()),
  );
  const coreVersion = health?.version ?? proxies?.version;
  const proxySearch = proxyQuery.trim().toLowerCase();
  const filterActive =
    Boolean(proxySearch) || nodeTypeFilter !== "all";
  const nodeTypes = Array.from(
    new Set(
      Object.values(proxies?.nodes ?? {})
        .map((node) => node.type)
        .filter(Boolean),
    ),
  ).sort((left, right) =>
    left.localeCompare(right, undefined, { numeric: true }),
  );
  const filteredProxyGroups = visibleGroups.flatMap((group) => {
    const groupMatches =
      !proxySearch ||
      group.name.toLowerCase().includes(proxySearch) ||
      group.kind.toLowerCase().includes(proxySearch);
    const members = sortProxyMembers(
      group.members.filter((member) => {
        const node = proxies?.nodes[member];
        if (nodeTypeFilter !== "all" && node?.type !== nodeTypeFilter) {
          return false;
        }
        if (!proxySearch || groupMatches) return true;
        return (
          member.toLowerCase().includes(proxySearch) ||
          Boolean(node?.type.toLowerCase().includes(proxySearch))
        );
      }),
      proxies?.nodes ?? {},
      delays,
      proxySort,
    );
    if (filterActive && members.length === 0) return [];
    const defaultExpanded =
      visibleGroups.findIndex((item) => item.name === group.name) === 0;
    const expanded =
      filterActive || (groupOverrides[group.name] ?? defaultExpanded);
    return [{ group, members, expanded, defaultExpanded }];
  });
  const totalNodes = visibleGroups.reduce(
    (total, group) => total + group.members.length,
    0,
  );

  return (
    <div className="page-stack motion-view-in">
      {offline && (
        <Banner title={t("Offline preview", "离线预览")} tone="warning">
          {canAutoStart
            ? t(
                "The core is stopped. Latency tests, mode and node switching start it automatically; connections, traffic and logs resume afterward.",
                "核心未运行。测速、切换模式或节点时会自动启动核心；连接、流量与日志会在启动后恢复。",
              )
            : t(
                "The core is stopped. Proxy groups come from the active profile; connections, traffic, logs and live actions require starting the core.",
                "核心未运行。这里显示当前 profile 的代理组；连接、流量、日志和实时操作需要启动核心。",
              )}
        </Banner>
      )}
      {error && (
        <Banner
          action={
            <Button onClick={() => void load()} size="sm" variant="secondary">
              {t("Retry", "重试")}
            </Button>
          }
          onDismiss={() => setError(null)}
          tone="danger"
        >
          {error}
        </Banner>
      )}
      <PageHeader
        actions={
          <div className="button-row">
            <Badge tone={trafficLive ? "success" : "warning"}>
              {t("traffic", "流量")} {trafficLive ? t("live", "在线") : t("offline", "离线")}
            </Badge>
            <Badge tone={logsLive ? "success" : "warning"}>
              {t("logs", "日志")} {logsLive ? t("live", "在线") : t("offline", "离线")}
            </Badge>
            <Badge tone={health?.ready ? "success" : "danger"}>
              {t("controller", "控制器")}{" "}
              {health?.ready ? t("ready", "就绪") : t("offline", "离线")}
            </Badge>
            <Button
              icon={<Icon name="refresh" size={15} />}
              onClick={() => void load()}
              size="sm"
              variant="secondary"
            >
              {t("Reload runtime", "重新加载运行时")}
            </Button>
          </div>
        }
        description={t(
          "All actions go through daemon → mihomo external-controller; the UI never calls the core API directly.",
          "所有操作通过 daemon → mihomo external-controller，前端不直接访问内核 API。",
        )}
        eyebrow="RUNTIME"
        title={t("Runtime workbench", "运行时工作台")}
      />

      <KpiStrip columns={4} label={t("Runtime metrics", "运行指标")}>
        <KpiItem
          label={t("Groups", "代理组")}
          note={`${visibleGroups.length} ${t("groups", "个组")} · ${totalNodes} ${t("nodes", "个节点")}`}
          value={visibleGroups.length}
        />
        <KpiItem
          label="Traffic"
          note={`↑ ${formatBytes(traffic.up)}/s`}
          value={`↓ ${formatBytes(traffic.down)}/s`}
        />
        <KpiItem
          flashOnChange
          label={t("Connections", "连接")}
          note={`↓ ${formatBytes(connections?.downloadTotal ?? 0)} · ↑ ${formatBytes(connections?.uploadTotal ?? 0)}`}
          value={activeConnections.length}
        />
        <KpiItem
          flashOnChange
          label="Core"
          note={
            offline
              ? t("profile preview", "profile 预览")
              : `${t("controller", "控制器")} ${health?.ready ? t("ready", "就绪") : t("offline", "离线")}`
          }
          value={
            offline
              ? t("profile preview", "profile 预览")
              : coreVersion
                ? `mihomo ${coreVersion}`
                : "mihomo"
          }
        />
      </KpiStrip>

      <div className="runtime-tabs">
        <SegmentedControl<RuntimeTab>
          className="runtime-tabs-control"
          label={t("Runtime views", "运行视图")}
          onChange={setTab}
          options={[
            {
              value: "proxies",
              label: `${t("Proxies", "代理")} ${visibleGroups.length}`,
            },
            {
              value: "connections",
              label: `${t("Connections", "连接")} ${activeConnections.length}`,
            },
            {
              value: "logs",
              label: `${t("Logs", "日志")} ${logs.length}`,
            },
          ]}
          value={tab}
        />
      </div>

      {tab === "proxies" && (
        <>
          <div className="runtime-toolbar">
            <div className="runtime-toolbar-copy">
              <span className="runtime-toolbar-label">
                {t("Runtime mode", "运行模式")}
              </span>
              <span className="section-note">
                {actionsOffline
                  ? t(
                      "Profile preview; start the core to switch modes.",
                      "profile 预览；启动核心后可切换模式。",
                    )
                  : offline
                    ? t(
                        "Profile preview; switching starts the core automatically.",
                        "profile 预览；切换时会自动启动核心。",
                      )
                  : t(
                      "Applied through the daemon and mihomo external-controller.",
                      "通过 daemon 与 mihomo external-controller 应用。",
                    )}
              </span>
            </div>
            <SegmentedControl
              disabled={actionsOffline || busy !== null || delayRunning}
              label={t("Runtime mode", "运行模式")}
              onChange={(next) => void changeMode(next)}
              options={[
                { value: "rule", label: "rule" },
                { value: "global", label: "global" },
                { value: "direct", label: "direct" },
              ]}
              value={mode}
            />
          </div>

          <Card
            actions={
              <div className="proxy-filters">
                <input
                  aria-label={t(
                    "Search proxy groups or nodes",
                    "搜索代理组或节点",
                  )}
                  className="input input-compact"
                  onChange={(event) => setProxyQuery(event.target.value)}
                  placeholder={t(
                    "Search groups or nodes",
                    "搜索组或节点",
                  )}
                  type="search"
                  value={proxyQuery}
                />
                <SelectField
                  ariaLabel={t("Node type", "节点类型")}
                  label={t("Type", "类型")}
                  onChange={setNodeTypeFilter}
                  options={[
                    {
                      value: "all",
                      label: t("All types", "全部类型"),
                    },
                    ...nodeTypes.map((type) => ({
                      value: type,
                      label: type,
                    })),
                  ]}
                  value={nodeTypeFilter}
                />
                <SegmentedControl<ProxySort>
                  label={t("Sort", "排序")}
                  onChange={setProxySort}
                  options={[
                    { value: "default", label: t("Default", "默认") },
                    { value: "delay", label: t("Latency", "延迟") },
                    { value: "name", label: t("Name", "名称") },
                  ]}
                  value={proxySort}
                />
              </div>
            }
            title={t("Proxy groups", "代理组")}
            subtitle={t(
              "Selector groups switch nodes directly; URLTest/Fallback show the current choice and delay.",
              "Selector 可直接切换节点；URLTest/Fallback 显示当前选择与延迟。",
            )}
          >
            {visibleGroups.length === 0 ? (
              <EmptyState
                title={t("No proxy groups", "没有代理组")}
                hint={t(
                  "The configuration needs proxy-groups.",
                  "配置中需要 proxy-groups。",
                )}
              />
            ) : filteredProxyGroups.length === 0 ? (
              <EmptyState
                action={
                  <Button
                    onClick={() => {
                      setProxyQuery("");
                      setNodeTypeFilter("all");
                    }}
                    size="sm"
                    variant="secondary"
                  >
                    {proxySearch
                      ? t("Clear search", "清除搜索")
                      : t("Clear filters", "清除筛选")}
                  </Button>
                }
                hint={t(
                  "Try a different group, node, or type filter, or clear the filters.",
                  "请尝试其他代理组、节点或类型筛选，或清除筛选。",
                )}
                title={t(
                  "No proxy groups match the search",
                  "没有匹配的代理组或节点",
                )}
              />
            ) : (
              <div className="proxy-groups">
                {filteredProxyGroups.map(({ group, members, expanded }) => {
                  const selector = group.kind.toLowerCase() === "selector";
                  const groupIndex = visibleGroups.findIndex(
                    (item) => item.name === group.name,
                  );
                  const panelId = `runtime-proxy-group-${groupIndex}`;
                  return (
                    <section className="proxy-group" key={group.name}>
                      <header className="proxy-group-head">
                        <button
                          aria-controls={panelId}
                          aria-expanded={expanded}
                          className="proxy-group-toggle"
                          disabled={filterActive}
                          onClick={() =>
                            setGroupOverrides((current) => ({
                              ...current,
                              [group.name]: !expanded,
                            }))
                          }
                          title={
                            filterActive
                              ? t(
                                  "Clear search and filters to collapse groups.",
                                  "清除搜索和筛选后可折叠代理组。",
                                )
                              : expanded
                                ? t("Collapse group", "折叠代理组")
                                : t("Expand group", "展开代理组")
                          }
                          type="button"
                        >
                          <Icon
                            className={`proxy-group-chevron${
                              expanded ? " is-expanded" : ""
                            }`}
                            name="chevron-down"
                            size={16}
                          />
                          <span className="proxy-group-title">
                            <strong>{group.name}</strong>
                            <span className="muted">
                              {group.kind} · {members.length}
                              {filterActive &&
                              members.length !== group.members.length
                                ? `/${group.members.length}`
                                : ""}{" "}
                              {t("nodes", "个节点")}
                            </span>
                          </span>
                        </button>
                        <div className="proxy-group-meta">
                          {pendingGroups[group.name] ? (
                            <Badge tone="info">
                              {t("Testing…", "测速中…")}
                            </Badge>
                          ) : delays[group.name] ? (
                            <Badge
                              title={delays[group.name].title}
                              tone={delays[group.name].tone}
                            >
                              {delays[group.name].label}
                            </Badge>
                          ) : null}
                          <span className="proxy-group-current">
                            <Badge
                              tone="accent"
                              title={group.now ?? undefined}
                            >
                              {group.now ?? "—"}
                            </Badge>
                          </span>
                          {!selector && (
                            <Badge tone="neutral">
                              {t("auto", "自动")}
                            </Badge>
                          )}
                          <Button
                            aria-busy={
                              pendingGroups[group.name] || undefined
                            }
                            disabled={
                              actionsOffline || busy !== null || delayRunning
                            }
                            onClick={() => void testDelay(group.name, true)}
                            size="sm"
                            variant="secondary"
                          >
                            {t("Test group", "整组测速")}
                          </Button>
                          {group.now && (
                            <Button
                              aria-busy={
                                pendingNodes[group.now] || undefined
                              }
                              disabled={
                                actionsOffline || busy !== null || delayRunning
                              }
                              onClick={() => void testDelay(group.now!, false)}
                              size="sm"
                              variant="secondary"
                            >
                              {t("Test current node", "当前节点测速")}
                            </Button>
                          )}
                        </div>
                      </header>
                      {expanded && (
                        <div className="proxy-group-body" id={panelId}>
                          <ProxyNodeList
                            busy={busy}
                            delayBusy={delayRunning}
                            delays={delays}
                            disabled={busy !== null}
                            group={{ ...group, members }}
                            nodes={proxies?.nodes ?? {}}
                            offline={actionsOffline}
                            pending={pendingNodes}
                            onSelect={(groupName, nodeName) =>
                              void selectNode(groupName, nodeName)
                            }
                            onTestDelay={(nodeName) =>
                              void testDelay(nodeName, false)
                            }
                          />
                        </div>
                      )}
                    </section>
                  );
                })}
              </div>
            )}
          </Card>

          <Card
            actions={
              <div className="button-row">
                <Badge tone="neutral">
                  {(providers?.proxies.length ?? 0) +
                    (providers?.rules.length ?? 0)}{" "}
                  {t("items", "个")}
                </Badge>
                <Button
                  aria-expanded={providersOpen}
                  onClick={() => setProvidersOpen((current) => !current)}
                  size="sm"
                  variant="secondary"
                >
                  {providersOpen ? t("Hide", "收起") : t("Show", "展开")}
                </Button>
              </div>
            }
            className="runtime-provider-card"
            icon="cloud"
            subtitle={t(
              "mihomo owns provider content; the daemon lists metadata and triggers refreshes.",
              "provider 内容由 mihomo 管理；daemon 只列出元数据并触发刷新。",
            )}
            title="Provider"
          >
            {!providersOpen ? (
              <p className="section-note">
                {t(
                  "Provider metadata is collapsed to keep proxy groups easy to scan.",
                  "Provider 元数据默认折叠，避免干扰代理组扫读。",
                )}
              </p>
            ) : !providers ||
              (providers.proxies.length === 0 && providers.rules.length === 0) ? (
              <EmptyState
                title={t("No providers", "没有 provider")}
                hint={t(
                  "Providers appear after configuring proxy-providers or rule-providers.",
                  "配置 proxy-providers 或 rule-providers 后会显示。",
                )}
              />
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <caption className="sr-only">
                    {t("Proxy and rule providers", "代理与规则 provider")}
                  </caption>
                  <thead>
                    <tr>
                      <th scope="col">{t("Type", "类型")}</th>
                      <th scope="col">{t("Name", "名称")}</th>
                      <th scope="col">vehicle</th>
                      <th className="num" scope="col">
                        {t("Items", "条目")}
                      </th>
                      <th scope="col">{t("Updated", "更新时间")}</th>
                      <th scope="col">
                        <span className="sr-only">
                          {t("Actions", "操作")}
                        </span>
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {[...providers.proxies, ...providers.rules].map(
                      (provider) => (
                        <tr key={`${provider.kind}:${provider.name}`}>
                          <td>
                            <Badge
                              tone={
                                provider.kind === "proxy" ? "info" : "neutral"
                              }
                            >
                              {provider.kind}
                            </Badge>
                          </td>
                          <td className="mono">{provider.name}</td>
                          <td className="mono">
                            {provider.vehicle_type || "—"}
                          </td>
                          <td className="mono num">{provider.item_count}</td>
                          <td className="mono">{provider.updated_at ?? "—"}</td>
                          <td>
                            <Button
                              disabled={
                                offline ||
                                busy ===
                                  `provider:${provider.kind}:${provider.name}`
                              }
                              onClick={() =>
                                void refreshProvider(
                                  provider.kind,
                                  provider.name,
                                )
                              }
                              size="sm"
                              variant="secondary"
                            >
                              {t("Refresh", "刷新")}
                            </Button>
                          </td>
                        </tr>
                      ),
                    )}
                  </tbody>
                </table>
              </div>
            )}
          </Card>
        </>
      )}

      {tab === "connections" && (
      <Card
        title={t("Connections", "连接")}
        subtitle={t(
          "Closing a connection acts on mihomo immediately; failures affect only that action.",
          "关闭连接会直接作用于 mihomo；失败只影响该条操作。",
        )}
        actions={
          <div className="button-row">
            <input
              aria-label={t("Search connections", "搜索连接")}
              className="input input-compact"
              onChange={(event) => setConnectionQuery(event.target.value)}
              placeholder={t("Search host / rule / chain", "搜索 host / rule / chain")}
              type="search"
              value={connectionQuery}
            />
            <Button
              aria-pressed={showClosed}
              onClick={() => setShowClosed((current) => !current)}
              size="sm"
              variant="secondary"
            >
              {t("History", "历史")} {closedConnections.length}
            </Button>
            <Button
              disabled={busy === "close-all" || activeConnections.length === 0}
              onClick={() => setConfirmCloseAll(true)}
              size="sm"
              variant="danger"
            >
              {t("Close all", "关闭全部")}
            </Button>
          </div>
        }
      >
        {activeConnections.length === 0 ? (
          <EmptyState
            title={t("No active connections", "没有活动连接")}
            hint={t(
              "Connections appear here when proxy traffic starts.",
              "产生代理流量后会出现在这里。",
            )}
          />
        ) : filteredConnections.length === 0 ? (
          <EmptyState
            action={
              <Button
                onClick={() => setConnectionQuery("")}
                size="sm"
                variant="secondary"
              >
                {t("Clear search", "清除搜索")}
              </Button>
            }
            hint={t(
              "Try a different host, rule, or chain, or clear the search.",
              "请尝试其他 host、规则或链路，或清除搜索。",
            )}
            title={t("No connections match the search", "没有匹配的连接")}
          />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <caption className="sr-only">
                {t("Active connections", "活动连接")}
              </caption>
              <thead>
                <tr>
                  <th scope="col">{t("Destination", "目标")}</th>
                  <th scope="col">{t("Chain", "链路")}</th>
                  <th scope="col">{t("Rule", "规则")}</th>
                  <th className="num" scope="col">
                    {t("Traffic", "流量")}
                  </th>
                  <th scope="col">
                    <span className="sr-only">{t("Actions", "操作")}</span>
                  </th>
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
                    <td className="mono num">
                      ↓ {formatBytes(connection.download)} · ↑ {formatBytes(connection.upload)}
                    </td>
                    <td>
                      <Button
                        disabled={busy === `close:${connection.id}`}
                        onClick={() => void closeConnection(connection.id)}
                        size="sm"
                      >
                        {t("Close", "关闭")}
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
                title={t("No connection history", "没有连接历史")}
                hint={t(
                  "The daemon keeps the latest 200 closed connections from polled snapshots.",
                  "daemon 会在轮询快照时保留最近 200 条已关闭连接。",
                )}
              />
            ) : filteredClosedConnections.length === 0 ? (
              <EmptyState
                action={
                  <Button
                    onClick={() => setConnectionQuery("")}
                    size="sm"
                    variant="secondary"
                  >
                    {t("Clear search", "清除搜索")}
                  </Button>
                }
                hint={t(
                  "Try a different host, rule, or chain, or clear the search.",
                  "请尝试其他 host、规则或链路，或清除搜索。",
                )}
                title={t(
                  "No connection history matches the search",
                  "没有匹配的连接历史",
                )}
              />
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <caption className="sr-only">
                    {t("Connection history", "连接历史")}
                  </caption>
                  <thead>
                    <tr>
                      <th scope="col">{t("Destination", "目标")}</th>
                      <th scope="col">{t("Chain", "链路")}</th>
                      <th scope="col">{t("Rule", "规则")}</th>
                      <th className="num" scope="col">
                        {t("Traffic", "流量")}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredClosedConnections.map((connection) => (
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
                        <td className="mono num">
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
      )}

      {tab === "logs" && (
      <Card
        title={t("Core logs", "内核日志")}
        subtitle={t(
          "Forwarded from the mihomo /logs WebSocket; only the latest 300 lines are kept on this page.",
          "通过 mihomo /logs WebSocket 转发；只保留本页面最近 300 条。",
        )}
        actions={
          <div className="button-row">
            <input
              aria-label={t("Filter logs", "过滤日志")}
              className="input input-compact"
              onChange={(event) => setLogFilter(event.target.value)}
              placeholder={t("Filter logs", "过滤日志")}
              type="search"
              value={logFilter}
            />
            <Button
              aria-pressed={logsPaused}
              onClick={() => setLogsPaused((current) => !current)}
              size="sm"
              variant="secondary"
            >
              {logsPaused ? t("Resume", "继续") : t("Pause", "暂停")}
            </Button>
            <Button onClick={() => setLogs([])} size="sm" variant="secondary">
              {t("Clear", "清空")}
            </Button>
            <SelectField
              ariaLabel={t("Log level", "日志级别")}
              className="select-field-compact"
              onChange={setLevel}
              options={[
                { value: "error", label: "error" },
                { value: "warning", label: "warning" },
                { value: "info", label: "info" },
                { value: "debug", label: "debug" },
              ]}
              value={level}
            />
          </div>
        }
      >
        {logs.length === 0 ? (
          <EmptyState
            title={t("No logs yet", "还没有日志")}
            hint={t(
              "mihomo logs appear here in real time.",
              "mihomo 产生日志后会实时显示。",
            )}
          />
        ) : filteredLogs.length === 0 ? (
          <EmptyState
            action={
              <Button
                onClick={() => setLogFilter("")}
                size="sm"
                variant="secondary"
              >
                {t("Clear filter", "清除过滤")}
              </Button>
            }
            hint={t(
              "Try a different filter or clear it to see all logs.",
              "请尝试其他过滤条件，或清除过滤查看全部日志。",
            )}
            title={t("No logs match the filter", "没有匹配的日志")}
          />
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
      )}
      <ConfirmDialog
        busy={busy === "close-all"}
        confirmLabel={t("Close all", "关闭全部")}
        description={t(
          "Close {count} active connection(s)? Existing streams will be interrupted.",
          "关闭 {count} 条活动连接？现有连接会被中断。",
          { count: activeConnections.length },
        )}
        onCancel={() => {
          if (busy !== "close-all") setConfirmCloseAll(false);
        }}
        onConfirm={() => void closeAll()}
        open={confirmCloseAll}
        title={t("Close all connections?", "关闭全部连接？")}
      />
    </div>
  );
}
