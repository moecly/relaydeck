import { useEffect, useMemo, useState } from "react";
import { api } from "../api/client";
import type {
  ProxyControlState,
  RuntimeConnections,
  RuntimeProxyGroup,
  RuntimeProxyNode,
  RuntimeProxies,
  RuntimeRules,
  RuntimeTraffic,
} from "../api/types";
import { formatBytes } from "../format";
import type { Tone } from "../format";
import { useI18n } from "../i18n";
import { Icon } from "./icons";
import { Badge, EmptyState } from "./primitives";

export interface DelayDisplay {
  label: string;
  tone: Tone;
  title?: string;
}

export function delayTone(delay: number | undefined): Tone {
  if (delay === undefined || delay <= 0) return "neutral";
  if (delay <= 150) return "success";
  if (delay <= 400) return "warning";
  return "danger";
}

export function lastDelay(history: { delay: number }[]) {
  for (let index = history.length - 1; index >= 0; index -= 1) {
    if (history[index].delay > 0) return history[index].delay;
  }
  return undefined;
}

export interface CurrentProxyExit {
  kind: "node" | "direct" | "multiple";
  names: string[];
  chain: string[];
  node: RuntimeProxyNode | null;
  delay?: number;
  source: "global" | "connection" | "rule" | "group" | "direct";
  connectionCount: number;
  ruleTarget: string | null;
  ruleChain: string[];
  groupName: string | null;
  groupChain: string[];
  groupExitName: string | null;
}

function isDirectExit(name: string | null | undefined) {
  return !name || name.trim().toUpperCase() === "DIRECT";
}

function expandProxyChain(
  start: string,
  groups: Map<string, RuntimeProxyGroup>,
) {
  const chain = [start];
  const seen = new Set([start]);
  let current = groups.get(start)?.now ?? null;
  while (current) {
    const nextGroup = groups.get(current);
    if (nextGroup && !seen.has(current)) {
      seen.add(current);
      chain.push(current);
      current = nextGroup.now;
      continue;
    }
    chain.push(current);
    return { exitName: current, chain };
  }
  return { exitName: "", chain };
}

export function resolveCurrentProxyExit(
  mode: string,
  proxies: RuntimeProxies | null,
  connections: RuntimeConnections | null,
  rules: RuntimeRules | null,
  selectedGroup: RuntimeProxyGroup | null,
): CurrentProxyExit | null {
  if (!proxies) return null;
  const groups = new Map<string, RuntimeProxyGroup>();
  for (const group of proxies.groups) groups.set(group.name, group);
  if (proxies.global && !groups.has(proxies.global.name)) {
    groups.set(proxies.global.name, proxies.global);
  }
  const connectionCount = connections?.connections.length ?? 0;
  const resolveChain = (start: string) => {
    const resolved = expandProxyChain(start, groups);
    return resolved.exitName ? resolved : null;
  };
  const matchTarget =
    rules?.rules
      .find((rule) => rule.type.trim().toUpperCase() === "MATCH")
      ?.proxy.trim() ?? "";
  const ruleTarget = matchTarget || null;
  const ruleChain = matchTarget
    ? (resolveChain(matchTarget)?.chain ?? [matchTarget])
    : [];
  const selectedChain = selectedGroup ? resolveChain(selectedGroup.name) : null;
  const groupName = selectedGroup?.name ?? null;
  const groupChain = selectedChain?.chain ?? [];
  const groupExitName = selectedChain?.exitName ?? null;
  const makeExit = (
    exitName: string,
    chain: string[],
    source: CurrentProxyExit["source"],
  ): CurrentProxyExit => {
    if (isDirectExit(exitName)) {
      return {
        kind: "direct",
        names: [],
        chain: chain.length > 0 ? chain : ["DIRECT"],
        node: null,
        source,
        connectionCount,
        ruleTarget,
        ruleChain,
        groupName,
        groupChain,
        groupExitName,
      };
    }
    const node = proxies.nodes[exitName] ?? null;
    return {
      kind: "node",
      names: [exitName],
      chain,
      node,
      delay: node ? lastDelay(node.history) : undefined,
      source,
      connectionCount,
      ruleTarget,
      ruleChain,
      groupName,
      groupChain,
      groupExitName,
    };
  };
  const normalizedMode = mode.toLowerCase();

  if (normalizedMode === "direct") {
    return {
      kind: "direct",
      names: [],
      chain: ["DIRECT"],
      node: null,
      source: "direct",
      connectionCount,
      ruleTarget,
      ruleChain,
      groupName,
      groupChain,
      groupExitName,
    };
  }

  if (normalizedMode === "global") {
    const global = proxies.global ?? groups.get("GLOBAL") ?? null;
    if (global) {
      const resolved = resolveChain(global.name);
      if (resolved) return makeExit(resolved.exitName, resolved.chain, "global");
    }
  }

  if (normalizedMode !== "global" && connectionCount > 0) {
    const exits = new Map<string, string[]>();
    for (const connection of connections?.connections ?? []) {
      const chain = connection.chains.filter((name) => name.trim().length > 0);
      const exitName = chain.length > 0 ? chain[chain.length - 1] : "DIRECT";
      const key = exitName.toUpperCase();
      if (!exits.has(key)) exits.set(key, chain.length > 0 ? chain : ["DIRECT"]);
    }
    if (exits.size === 1) {
      const chain = [...exits.values()][0];
      return makeExit(chain[chain.length - 1], chain, "connection");
    }
    if (exits.size > 1) {
      return {
        kind: "multiple",
        names: [...exits.values()]
          .map((chain) => chain[chain.length - 1])
          .sort((left, right) =>
            left.localeCompare(right, undefined, { numeric: true }),
          ),
        chain: [],
        node: null,
        source: "connection",
        connectionCount,
        ruleTarget,
        ruleChain,
        groupName,
        groupChain,
        groupExitName,
      };
    }
  }

  if (matchTarget && !isDirectExit(matchTarget)) {
    const resolved = resolveChain(matchTarget);
    if (resolved) return makeExit(resolved.exitName, resolved.chain, "rule");
  }
  if (selectedChain && !isDirectExit(selectedChain.exitName)) {
    return makeExit(selectedChain.exitName, selectedChain.chain, "group");
  }
  if (isDirectExit(matchTarget)) {
    return makeExit("DIRECT", ["DIRECT"], "rule");
  }
  if (selectedChain) {
    return makeExit(selectedChain.exitName, selectedChain.chain, "group");
  }
  return null;
}

export function CurrentProxySummary({
  mode,
  exit,
}: {
  mode: string;
  exit: CurrentProxyExit | null;
}) {
  const { t } = useI18n();
  if (!exit) return null;
  const multiple = exit.kind === "multiple";
  const name = multiple
    ? t("Multiple exits", "多个出口")
    : exit.kind === "direct"
      ? "DIRECT"
      : exit.names[0];
  const chain = multiple ? exit.names.join(" · ") : exit.chain.join(" → ");
  const sourceLabel =
    exit.source === "connection"
      ? t("Active connection", "活动连接")
      : exit.source === "global"
        ? "GLOBAL"
        : exit.source === "rule"
          ? t("MATCH rule", "Match 规则")
          : exit.source === "group"
            ? t("Selected group", "选中组")
            : t("Direct mode", "直连模式");
  const primaryExitName = exit.kind === "node" ? exit.names[0] : "";
  const groupSummary =
    exit.groupChain.length > 0
      ? exit.groupChain.join(" → ")
      : (exit.groupName ?? "");
  const showGroupSecondary =
    Boolean(groupSummary) &&
    exit.source !== "group" &&
    exit.source !== "direct" &&
    exit.groupExitName !== primaryExitName;
  const ruleSummary =
    exit.ruleChain.length > 0
      ? exit.ruleChain.join(" → ")
      : (exit.ruleTarget ?? "");
  const showRuleSecondary =
    Boolean(ruleSummary) &&
    mode.toLowerCase() !== "global" &&
    exit.source !== "rule" &&
    exit.source !== "direct" &&
    exit.ruleTarget !== primaryExitName;
  return (
    <div
      className="home-current-node"
      data-kind={exit.kind}
      data-source={exit.source}
      data-group={exit.groupName ?? undefined}
    >
      <span aria-hidden="true" className="home-current-node-icon">
        <Icon name="activity" size={16} />
      </span>
      <div className="home-current-node-copy">
        <span className="home-current-node-heading">
          <span className="home-current-node-label">
            {t("Current node", "当前节点")}
          </span>
          <Badge tone="neutral">{mode}</Badge>
          <span className="home-current-node-source">{sourceLabel}</span>
        </span>
        <span className="home-current-node-name-row">
          <strong
            className="home-current-node-name"
            title={multiple ? exit.names.join(" · ") : name}
          >
            {name}
          </strong>
          {exit.node?.type && (
            <span className="home-current-node-type">{exit.node.type}</span>
          )}
        </span>
        {chain && (
          <span className="home-current-node-chain" title={chain}>
            {chain}
          </span>
        )}
        {(showGroupSecondary || showRuleSecondary) && (
          <span className="home-current-node-details">
            {showGroupSecondary && (
              <span title={groupSummary}>
                {t("Selected group", "选中组")}: {groupSummary}
              </span>
            )}
            {showRuleSecondary && (
              <span title={ruleSummary}>
                {t("Match rule", "Match 规则")}: {ruleSummary}
              </span>
            )}
          </span>
        )}
      </div>
      <span className="home-current-node-meta">
        {exit.delay !== undefined && (
          <Badge tone={delayTone(exit.delay)}>{exit.delay} ms</Badge>
        )}
        {multiple && (
          <span className="home-current-node-count">
            {t("{count} exits", "{count} 个出口", {
              count: exit.names.length,
            })}
          </span>
        )}
        {exit.connectionCount > 0 && (
          <span className="home-current-node-count">
            {t("{count} connections", "{count} 条连接", {
              count: exit.connectionCount,
            })}
          </span>
        )}
      </span>
    </div>
  );
}

export function proxyControlStatus(
  state: ProxyControlState,
): { label: [string, string]; tone: Tone } {
  if (state.configured && state.applied) {
    return { label: ["Enabled", "已启用"], tone: "success" };
  }
  if (state.configured) {
    return {
      label: ["Configured, not applied", "已配置，尚未生效"],
      tone: "warning",
    };
  }
  if (!state.applied) {
    return {
      label: ["Disabled, cleanup pending", "已关闭，待清理"],
      tone: "warning",
    };
  }
  return { label: ["Disabled", "已关闭"], tone: "neutral" };
}

function ProxyControlTile({
  controlKey,
  icon,
  title,
  description,
  state,
  busy,
  onToggle,
}: {
  controlKey: "system-proxy" | "tun";
  icon: "shield" | "wifi";
  title: string;
  description: string;
  state: ProxyControlState;
  busy: string | null;
  onToggle: (enabled: boolean) => void;
}) {
  const { t } = useI18n();
  const status = proxyControlStatus(state);
  const pending = busy === controlKey;
  const blocked = busy !== null;
  return (
    <label
      className={`proxy-control-tile${state.configured ? " is-on" : ""}${
        !state.applied ? " is-warning" : ""
      }`}
      data-control={controlKey}
    >
      <span className="proxy-control-main">
        <span aria-hidden="true" className="proxy-control-icon">
          <Icon name={icon} size={18} />
        </span>
        <span className="proxy-control-copy">
          <span className="proxy-control-title">{title}</span>
          <span className="proxy-control-description">{description}</span>
        </span>
        <span className="switch">
          <input
            aria-label={t("Toggle {name}", "切换 {name}", { name: title })}
            checked={state.configured}
            disabled={blocked}
            onChange={(event) => onToggle(event.target.checked)}
            role="switch"
            type="checkbox"
          />
          <span aria-hidden="true" className="switch-track">
            <span className="switch-thumb" />
          </span>
        </span>
      </span>
      <span className="proxy-control-foot">
        <Badge tone={pending ? "info" : status.tone}>
          {pending ? t("Applying…", "应用中…") : t(status.label[0], status.label[1])}
        </Badge>
        {state.configured && !state.applied && !state.last_error && (
          <span className="proxy-control-note">
            {t(
              "Takes effect after the core is running.",
              "内核运行后生效。",
            )}
          </span>
        )}
      </span>
      {state.last_error && (
        <span className="proxy-control-error" role="status">
          {state.last_error}
        </span>
      )}
    </label>
  );
}

export function ProxyControlSwitches({
  systemProxy,
  tun,
  busy,
  onToggleSystemProxy,
  onToggleTun,
}: {
  systemProxy: ProxyControlState;
  tun: ProxyControlState;
  busy: string | null;
  onToggleSystemProxy: (enabled: boolean) => void;
  onToggleTun: (enabled: boolean) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="proxy-control-grid">
      <ProxyControlTile
        busy={busy}
        controlKey="system-proxy"
        description={t(
          "Apply the desktop proxy through the helper.",
          "通过 helper 应用桌面系统代理。",
        )}
        icon="shield"
        onToggle={onToggleSystemProxy}
        state={systemProxy}
        title={t("System Proxy", "系统代理")}
      />
      <ProxyControlTile
        busy={busy}
        controlKey="tun"
        description={t(
          "Route traffic through the TUN device.",
          "通过 TUN 设备接管流量。",
        )}
        icon="wifi"
        onToggle={onToggleTun}
        state={tun}
        title="TUN"
      />
    </div>
  );
}

function ProxyNodeContent({
  name,
  node,
  current,
  delay,
  pending,
}: {
  name: string;
  node: RuntimeProxyNode | undefined;
  current: boolean;
  delay?: DelayDisplay;
  pending?: boolean;
}) {
  const { t } = useI18n();
  const delayMs = node ? lastDelay(node.history) : undefined;
  const resolvedDelay =
    delay ??
    (delayMs !== undefined
      ? {
          label: `${delayMs} ms`,
          tone: delayTone(delayMs),
        }
      : undefined);
  return (
    <>
      <span aria-hidden="true" className="proxy-node-check">
        {current && <Icon name="check" size={15} />}
      </span>
      <span className="proxy-node-copy">
        <span className="proxy-node-name" title={name}>
          {name}
        </span>
        {node?.type && <span className="proxy-node-type">{node.type}</span>}
      </span>
      <span className="proxy-node-side">
        {current && (
          <span className="proxy-node-current">{t("Current", "当前")}</span>
        )}
        {pending ? (
          <Badge tone="info">{t("Testing…", "测速中…")}</Badge>
        ) : resolvedDelay ? (
          <Badge title={resolvedDelay.title} tone={resolvedDelay.tone}>
            {resolvedDelay.label}
          </Badge>
        ) : (
          <span className="proxy-node-nodelay" title={t("No latency sample", "暂无延迟数据")}>
            —
          </span>
        )}
      </span>
    </>
  );
}

export function ProxyNodeList({
  group,
  nodes,
  emptyTitle,
  emptyHint,
  offline = false,
  disabled = false,
  busy = null,
  delays,
  pending,
  delayBusy = false,
  onSelect,
  onTestDelay,
}: {
  group: RuntimeProxyGroup | null;
  nodes: Record<string, RuntimeProxyNode>;
  emptyTitle?: string;
  emptyHint?: string;
  offline?: boolean;
  disabled?: boolean;
  busy?: string | null;
  delays?: Record<string, DelayDisplay>;
  pending?: Record<string, boolean>;
  delayBusy?: boolean;
  onSelect?: (group: string, name: string) => void;
  onTestDelay?: (name: string) => void;
}) {
  const { t } = useI18n();
  if (!group) {
    return (
      <EmptyState
        hint={emptyHint ?? t("The configuration needs proxy-groups.", "配置中需要 proxy-groups。")}
        icon="activity"
        title={emptyTitle ?? t("No proxy groups", "没有代理组")}
      />
    );
  }
  const selectable = group.kind.toLowerCase() === "selector" && Boolean(onSelect);
  return (
    <>
      {!selectable && (
        <p className="section-note proxy-list-note">
          {t(
            "This group chooses its node automatically.",
            "该组由策略自动选择节点。",
          )}
        </p>
      )}
      {group.members.length === 0 ? (
        <EmptyState
          hint={t("Add members to this group in the profile.", "请在 profile 中为该组添加成员。")}
          icon="activity"
          title={t("No nodes in this group", "该组没有节点")}
        />
      ) : (
        <ul className="proxy-node-list" aria-label={group.name}>
          {group.members.map((member) => {
            const current = group.now === member;
            const selectBusy = busy === `select:${group.name}:${member}`;
            const testPending = Boolean(pending?.[member]);
            const node = nodes[member];
            const rowDisabled = disabled || offline || selectBusy;
            return (
              <li
                className={`proxy-node-row${current ? " is-current" : ""}`}
                data-current={current || undefined}
                key={member}
              >
                {selectable ? (
                  <button
                    aria-busy={selectBusy || undefined}
                    aria-current={current || undefined}
                    aria-pressed={current}
                    className="proxy-node-main"
                    disabled={rowDisabled}
                    onClick={() => onSelect?.(group.name, member)}
                    title={
                      offline
                        ? t("Start the core to switch nodes.", "启动内核后可切换节点。")
                        : member
                    }
                    type="button"
                  >
                    <ProxyNodeContent
                      current={current}
                      delay={delays?.[member]}
                      name={member}
                      node={node}
                      pending={testPending}
                    />
                  </button>
                ) : (
                  <div className="proxy-node-main">
                    <ProxyNodeContent
                      current={current}
                      delay={delays?.[member]}
                      name={member}
                      node={node}
                      pending={testPending}
                    />
                  </div>
                )}
                {onTestDelay && (
                  <button
                    aria-busy={testPending || undefined}
                    aria-label={t(
                      "Test {name} delay",
                      "测试 {name} 延迟",
                      { name: member },
                    )}
                    className="proxy-node-test"
                    disabled={offline || disabled || delayBusy || testPending}
                    onClick={() => onTestDelay(member)}
                    title={t("Test {name} delay", "测试 {name} 延迟", {
                      name: member,
                    })}
                    type="button"
                  >
                    <Icon name="zap" size={14} />
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}

const CHART_WIDTH = 600;
const CHART_HEIGHT = 160;
const CHART_PAD = 6;

function chartPoints(
  samples: RuntimeTraffic[],
  key: "up" | "down",
  maxRate: number,
) {
  const usableWidth = CHART_WIDTH - CHART_PAD * 2;
  const usableHeight = CHART_HEIGHT - CHART_PAD * 2;
  return samples.map((sample, index) => {
    const x =
      samples.length === 1
        ? CHART_WIDTH - CHART_PAD
        : CHART_PAD + (index / (samples.length - 1)) * usableWidth;
    const ratio = Math.min(Math.max(sample[key] / maxRate, 0), 1);
    const y = CHART_HEIGHT - CHART_PAD - ratio * usableHeight;
    return { x, y };
  });
}

export function TrafficPanel({
  live,
  connections,
  maxSamples = 60,
}: {
  live: boolean;
  connections: RuntimeConnections | null;
  maxSamples?: number;
}) {
  const { t } = useI18n();
  const [samples, setSamples] = useState<RuntimeTraffic[]>([]);
  const [streamLive, setStreamLive] = useState(false);

  useEffect(() => {
    if (!live) {
      setSamples([]);
      setStreamLive(false);
      return;
    }
    const controller = new AbortController();
    setSamples([]);
    setStreamLive(false);
    void api.streamRuntimeTraffic(
      (traffic) => {
        setSamples((current) => [
          ...current.slice(-(Math.max(maxSamples, 2) - 1)),
          traffic,
        ]);
      },
      controller.signal,
      setStreamLive,
    );
    return () => controller.abort();
  }, [live, maxSamples]);

  const latest = samples.length > 0 ? samples[samples.length - 1] : null;
  const maxRate = Math.max(
    1,
    ...samples.flatMap((sample) => [sample.up, sample.down]),
  );
  const downPoints = useMemo(
    () => chartPoints(samples, "down", maxRate),
    [maxRate, samples],
  );
  const upPoints = useMemo(
    () => chartPoints(samples, "up", maxRate),
    [maxRate, samples],
  );
  const downLine = downPoints.map((point) => `${point.x},${point.y}`).join(" ");
  const upLine = upPoints.map((point) => `${point.x},${point.y}`).join(" ");
  const activeConnections = connections?.connections.length;

  return (
    <div className="traffic-panel">
      <div className="traffic-metrics">
        <div className="traffic-metric">
          <span className="traffic-metric-label">
            <span aria-hidden="true" className="traffic-swatch is-down" />
            {t("Download", "下行")}
          </span>
          <strong>{latest ? `${formatBytes(latest.down)}/s` : "—"}</strong>
        </div>
        <div className="traffic-metric">
          <span className="traffic-metric-label">
            <span aria-hidden="true" className="traffic-swatch is-up" />
            {t("Upload", "上行")}
          </span>
          <strong>{latest ? `${formatBytes(latest.up)}/s` : "—"}</strong>
        </div>
        <div className="traffic-metric">
          <span className="traffic-metric-label">
            {t("Downloaded", "累计下行")}
          </span>
          <strong>
            {connections ? formatBytes(connections.downloadTotal) : "—"}
          </strong>
        </div>
        <div className="traffic-metric">
          <span className="traffic-metric-label">{t("Uploaded", "累计上行")}</span>
          <strong>
            {connections ? formatBytes(connections.uploadTotal) : "—"}
          </strong>
        </div>
      </div>

      <div
        aria-label={t(
          "Live traffic rate chart; download is solid, upload is dashed.",
          "实时流量速率曲线；下行实线、上行虚线。",
        )}
        className="traffic-chart"
        role="img"
      >
        <svg
          aria-hidden="true"
          className="traffic-chart-svg"
          preserveAspectRatio="none"
          viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
        >
          <line
            className="traffic-grid-line"
            x1="0"
            x2={CHART_WIDTH}
            y1={CHART_HEIGHT / 4}
            y2={CHART_HEIGHT / 4}
          />
          <line
            className="traffic-grid-line"
            x1="0"
            x2={CHART_WIDTH}
            y1={CHART_HEIGHT / 2}
            y2={CHART_HEIGHT / 2}
          />
          <line
            className="traffic-grid-line"
            x1="0"
            x2={CHART_WIDTH}
            y1={(CHART_HEIGHT * 3) / 4}
            y2={(CHART_HEIGHT * 3) / 4}
          />
          {downPoints.length > 1 && (
            <polyline className="traffic-line is-down" points={downLine} />
          )}
          {upPoints.length > 1 && (
            <polyline className="traffic-line is-up" points={upLine} />
          )}
          {downPoints.length === 1 && (
            <circle
              className="traffic-dot is-down"
              cx={downPoints[0].x}
              cy={downPoints[0].y}
              r="3"
            />
          )}
          {upPoints.length === 1 && (
            <circle
              className="traffic-dot is-up"
              cx={upPoints[0].x}
              cy={upPoints[0].y}
              r="3"
            />
          )}
        </svg>
        {samples.length === 0 && (
          <span className="traffic-chart-empty">
            {live
              ? streamLive
                ? t("Waiting for traffic samples…", "等待流量采样…")
                : t("Connecting to traffic stream…", "正在连接流量流…")
              : t("Start the core to see live traffic.", "启动内核后显示实时流量。")}
          </span>
        )}
      </div>

      <div className="traffic-chart-foot">
        <div className="traffic-legend">
          <span className="traffic-legend-item">
            <span aria-hidden="true" className="traffic-swatch is-down" />
            {t("Download", "下行")}
          </span>
          <span className="traffic-legend-item">
            <span aria-hidden="true" className="traffic-swatch is-up" />
            {t("Upload", "上行")}
          </span>
        </div>
        <span className="traffic-connections">
          {t("Connections", "连接")}:{" "}
          <strong>{activeConnections ?? "—"}</strong>
        </span>
      </div>
    </div>
  );
}
