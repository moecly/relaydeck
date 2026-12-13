import { useEffect, useState } from "react";
import { api } from "../api/client";
import {
  notificationSupport,
  requestNotifications,
  type NotificationSupport,
} from "../notifications";
import type {
  AppConfig,
  CoreConfig,
  DnsConfig,
  GeoConfig,
  HelperStatus,
  NetworkConfig,
  SystemProxyConfig,
  TunConfig,
  UpdateConfig,
  UpdateStatus,
  WebConfig,
  WebDavConfig,
} from "../api/types";
import { useDraft } from "../hooks/useDraft";
import { clampText, errorMessage, updateTone } from "../format";
import { ConfirmDialog } from "./Modal";
import { Icon } from "./icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  DirtyBadge,
  Field,
  PageHeader,
  Toggle,
} from "./primitives";
import { SelectField } from "./SelectField";
import {
  CoreManagerCard,
  DnsSettingsCard,
  GeoSettingsCard,
  TunPermissionCard,
} from "./OutOfBoxSettings";

type Section =
  | "core"
  | "web"
  | "tun"
  | "proxy"
  | "dns"
  | "geo"
  | "webdav"
  | "updates";
type ConfirmAction = "restore" | "rollback" | "reset" | null;

const SECTION_LABELS: Record<Section, string> = {
  core: "Core 与网络",
  web: "WebUI",
  tun: "TUN",
  proxy: "系统代理",
  dns: "DNS",
  geo: "Geo",
  webdav: "WebDAV",
  updates: "自动更新",
};

function SectionActions({
  dirty,
  disabled,
  onReset,
}: {
  dirty: boolean;
  disabled: boolean;
  onReset: () => void;
}) {
  return (
    <>
      <DirtyBadge dirty={dirty} />
      <Button disabled={!dirty || disabled} onClick={onReset} size="sm" variant="secondary">
        重置
      </Button>
    </>
  );
}

function resultSummary(result: Record<string, unknown>) {
  return clampText(JSON.stringify(result), 220);
}

export function SettingsPage({
  config,
  helper,
  updateStatus,
  onRefresh,
  onError,
  onNotice,
  onDirtyChange,
}: {
  config: AppConfig;
  helper: HelperStatus | null;
  updateStatus: UpdateStatus | null;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onDirtyChange: (dirty: boolean) => void;
}) {
  const coreDraft = useDraft<CoreConfig>(config.core, JSON.stringify(config.core));
  const networkDraft = useDraft<NetworkConfig>(
    config.network,
    JSON.stringify(config.network),
  );
  const tunDraft = useDraft<TunConfig>(config.tun, JSON.stringify(config.tun));
  const dnsDraft = useDraft<DnsConfig>(config.dns, JSON.stringify(config.dns));
  const geoDraft = useDraft<GeoConfig>(config.geo, JSON.stringify(config.geo));
  const proxyDraft = useDraft<SystemProxyConfig>(
    config.system_proxy,
    JSON.stringify(config.system_proxy),
  );
  const webDraft = useDraft<WebConfig>(config.web, JSON.stringify(config.web));
  const webdavDraft = useDraft<WebDavConfig>(
    config.webdav,
    JSON.stringify(config.webdav),
  );
  const updatesDraft = useDraft<UpdateConfig>(
    config.updates,
    JSON.stringify(config.updates),
  );
  const serverBypass = config.system_proxy.bypass;
  const [bypassText, setBypassText] = useState(() => serverBypass.join(", "));
  const [saving, setSaving] = useState<"all" | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [confirmAction, setConfirmAction] = useState<ConfirmAction>(null);
  const [notifications, setNotifications] =
    useState<NotificationSupport>(notificationSupport());

  const coreDirty = coreDraft.dirty || networkDraft.dirty;
  const webDirty = webDraft.dirty;
  const tunDirty = tunDraft.dirty;
  const proxyDirty = proxyDraft.dirty;
  const dnsDirty = dnsDraft.dirty;
  const geoDirty = geoDraft.dirty;
  const webdavDirty = webdavDraft.dirty;
  const updatesDirty = updatesDraft.dirty;
  const anyDirty =
    coreDirty ||
    webDirty ||
    tunDirty ||
    proxyDirty ||
    dnsDirty ||
    geoDirty ||
    webdavDirty ||
    updatesDirty;
  const actionBusy = action !== null || saving !== null;

  useEffect(() => {
    onDirtyChange(anyDirty);
  }, [anyDirty, onDirtyChange]);

  useEffect(
    () => () => {
      onDirtyChange(false);
    },
    [onDirtyChange],
  );

  useEffect(() => {
    if (!proxyDraft.dirty) setBypassText(serverBypass.join(", "));
  }, [proxyDraft.dirty, serverBypass]);

  function resetCore() {
    coreDraft.reset();
    networkDraft.reset();
  }

  function resetProxy() {
    proxyDraft.reset();
    setBypassText(serverBypass.join(", "));
  }

  function resetAllNow() {
    resetCore();
    webDraft.reset();
    tunDraft.reset();
    resetProxy();
    dnsDraft.reset();
    geoDraft.reset();
    webdavDraft.reset();
    updatesDraft.reset();
    setSaveError(null);
  }

  function updateBypass(text: string) {
    setBypassText(text);
    proxyDraft.update((current) => ({
      ...current,
      bypass: text
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean),
    }));
  }

  async function saveAll() {
    if (!anyDirty || saving || action) return;
    setSaving("all");
    setSaveError(null);
    const completed: string[] = [];
    let currentSection: Section = "core";
    let effectsNote = "";
    try {
      if (coreDirty || webDirty || updatesDirty || dnsDirty || geoDirty) {
        currentSection = coreDirty
          ? "core"
          : webDirty
            ? "web"
            : dnsDirty
              ? "dns"
              : geoDirty
                ? "geo"
                : "updates";
        const latest = await api.config();
        const next: AppConfig = { ...latest };
        if (coreDirty) {
          next.core = coreDraft.value;
          next.network = networkDraft.value;
        }
        if (webDirty) next.web = webDraft.value;
        if (updatesDirty) next.updates = updatesDraft.value;
        if (dnsDirty) next.dns = dnsDraft.value;
        if (geoDirty) next.geo = geoDraft.value;
        const result = await api.updateConfig(next);
        const applied = result.applied.length
          ? `；已应用 ${result.applied.join("、")}`
          : "";
        const restart = result.restart_required.length
          ? `；需重启 daemon：${result.restart_required.join("、")}`
          : "";
        effectsNote = `${applied}${restart}`;
        if (coreDirty) {
          coreDraft.markSaved(coreDraft.value);
          networkDraft.markSaved(networkDraft.value);
          completed.push(SECTION_LABELS.core);
        }
        if (webDirty) {
          webDraft.markSaved(webDraft.value);
          completed.push(SECTION_LABELS.web);
        }
        if (updatesDirty) {
          updatesDraft.markSaved(updatesDraft.value);
          completed.push(SECTION_LABELS.updates);
        }
        if (dnsDirty) {
          dnsDraft.markSaved(dnsDraft.value);
          completed.push(SECTION_LABELS.dns);
        }
        if (geoDirty) {
          geoDraft.markSaved(geoDraft.value);
          completed.push(SECTION_LABELS.geo);
        }
      }

      if (tunDirty) {
        currentSection = "tun";
        await api.updateTun(tunDraft.value.enabled, tunDraft.value);
        tunDraft.markSaved(tunDraft.value);
        completed.push(SECTION_LABELS.tun);
      }

      if (proxyDirty) {
        currentSection = "proxy";
        await api.updateSystemProxy(proxyDraft.value.enabled, proxyDraft.value);
        proxyDraft.markSaved(proxyDraft.value);
        completed.push(SECTION_LABELS.proxy);
      }

      if (webdavDirty) {
        currentSection = "webdav";
        await api.updateWebdav(webdavDraft.value);
        webdavDraft.markSaved(webdavDraft.value);
        completed.push(SECTION_LABELS.webdav);
      }

      await onRefresh();
      onNotice(`已保存：${completed.join("、")}${effectsNote}`);
    } catch (error) {
      setSaveError(`${SECTION_LABELS[currentSection]}保存失败：${errorMessage(error)}`);
      await onRefresh();
    } finally {
      setSaving(null);
    }
  }

  async function backup(dryRun: boolean) {
    setAction(dryRun ? "backup-dry" : "backup");
    try {
      const result = await api.webdavBackup(dryRun);
      onNotice(
        `${dryRun ? "备份预检" : "备份"}完成：${resultSummary(result)}`,
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function restoreDryRun() {
    setAction("restore-dry");
    try {
      const result = await api.webdavRestore(true);
      onNotice(`恢复预检完成：${resultSummary(result)}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function restoreNow() {
    setConfirmAction(null);
    setAction("restore");
    try {
      const result = await api.webdavRestore(false);
      await onRefresh();
      resetAllNow();
      onNotice(`恢复完成：${resultSummary(result)}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function checkUpdate() {
    setAction("check");
    try {
      const result = await api.checkUpdate();
      await onRefresh();
      onNotice(`更新检查：${result.state}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function applyUpdate() {
    setAction("apply");
    try {
      const result = await api.applyUpdate();
      await onRefresh();
      onNotice(`更新状态：${result.state}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function installUpdate() {
    setAction("install");
    try {
      const result = await api.installUpdate();
      await onRefresh();
      onNotice(
        result.restart_required ? "更新已安装，重启后生效" : `更新状态：${result.state}`,
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function rollbackNow() {
    setConfirmAction(null);
    setAction("rollback");
    try {
      const result = await api.rollbackUpdate();
      await onRefresh();
      onNotice(
        result.restart_required ? "已回滚，重启后生效" : `更新状态：${result.state}`,
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setAction(null);
    }
  }

  async function enableNotifications() {
    setNotifications(await requestNotifications());
  }

  const dirtyLabels = [
    coreDirty && SECTION_LABELS.core,
    webDirty && SECTION_LABELS.web,
    tunDirty && SECTION_LABELS.tun,
    proxyDirty && SECTION_LABELS.proxy,
    dnsDirty && SECTION_LABELS.dns,
    geoDirty && SECTION_LABELS.geo,
    webdavDirty && SECTION_LABELS.webdav,
    updatesDirty && SECTION_LABELS.updates,
  ].filter((value): value is string => Boolean(value));

  const confirmCopy =
    confirmAction === "restore"
      ? {
          confirmLabel: "覆盖并恢复",
          description:
            "从 WebDAV 恢复会覆盖当前配置与 profile。建议先备份，并确认远端 bundle 是预期版本。",
          title: "从 WebDAV 恢复？",
        }
      : confirmAction === "rollback"
        ? {
            confirmLabel: "回滚",
            description: "恢复上一次安装的备份二进制，daemon 重启后生效。",
            title: "回滚更新？",
          }
        : {
            confirmLabel: "放弃更改",
            description: "所有设置分区会回到 daemon 当前值，未保存的修改会丢失。",
            title: "放弃所有未保存的更改？",
          };

  function confirm() {
    if (confirmAction === "restore") {
      void restoreNow();
    } else if (confirmAction === "rollback") {
      void rollbackNow();
    } else if (confirmAction === "reset") {
      setConfirmAction(null);
      resetAllNow();
    }
  }

  return (
    <div className="page-stack">
      <PageHeader
        actions={
          <div className="button-row">
            <Button
              disabled={!anyDirty || actionBusy}
              onClick={() => setConfirmAction("reset")}
              size="sm"
              variant="secondary"
            >
              重置全部
            </Button>
            <Button
              disabled={!anyDirty || action !== null}
              loading={saving === "all"}
              onClick={() => void saveAll()}
              size="sm"
              variant="primary"
            >
              保存更改
            </Button>
          </div>
        }
        description="配置写入 daemon。保存前会读取最新配置，只合并当前修改的分区；秘密字段显示为脱敏值时由 daemon 保留原值。"
        eyebrow="SETTINGS"
        meta={
          <>
            <DirtyBadge dirty={anyDirty} />
            <span>{anyDirty ? `${dirtyLabels.length} 个分区待保存` : "所有更改已保存"}</span>
          </>
        }
        title="运行设置"
      />

      {saveError && (
        <Banner onDismiss={() => setSaveError(null)} title="保存失败" tone="danger">
          {saveError}
        </Banner>
      )}

      <Card
        actions={
          <SectionActions
            dirty={coreDirty}
            disabled={actionBusy}
            onReset={resetCore}
          />
        }
        icon="server"
        subtitle="内核进程、控制 API 与 mihomo 入口端口。"
        title="Core 与网络"
      >
        <fieldset className="settings-fieldset" disabled={saving === "all"}>
          <div className="form-grid three">
            <Field htmlFor="settings-core-kind" label="Core kind">
              <SelectField
                id="settings-core-kind"
                onChange={(value) =>
                  coreDraft.update((current) => ({ ...current, kind: value }))
                }
                options={[
                  { value: "mihomo", label: "mihomo" },
                  { value: "fake", label: "fake" },
                ]}
                value={coreDraft.value.kind}
              />
            </Field>
            <Field htmlFor="settings-core-binary" label="Binary">
              <input
                className="input mono"
                id="settings-core-binary"
                onChange={(event) =>
                  coreDraft.update((current) => ({
                    ...current,
                    binary: event.target.value,
                  }))
                }
                value={coreDraft.value.binary}
              />
            </Field>
            <Toggle
              checked={coreDraft.value.managed}
              label="使用托管内核"
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, managed: checked }))
              }
            />
            <Field htmlFor="settings-core-channel" label="内核通道">
              <SelectField
                id="settings-core-channel"
                onChange={(value) =>
                  coreDraft.update((current) => ({ ...current, channel: value }))
                }
                options={[
                  { value: "stable", label: "stable" },
                  { value: "beta", label: "beta" },
                ]}
                value={coreDraft.value.channel}
              />
            </Field>
            <Field
              hint="留空使用 mihomo GitHub release；自定义 manifest 需包含 version/assets/sha256。"
              htmlFor="settings-core-manifest"
              label="内核 manifest URL"
            >
              <input
                className="input mono"
                id="settings-core-manifest"
                onChange={(event) =>
                  coreDraft.update((current) => ({
                    ...current,
                    manifest_url: event.target.value,
                  }))
                }
                value={coreDraft.value.manifest_url}
              />
            </Field>
            <Toggle
              checked={coreDraft.value.auto_install}
              label="显式启动时自动安装缺失内核"
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, auto_install: checked }))
              }
            />
            <Field htmlFor="settings-api-host" label="API host">
              <input
                className="input mono"
                id="settings-api-host"
                onChange={(event) =>
                  coreDraft.update((current) => ({
                    ...current,
                    api_host: event.target.value,
                  }))
                }
                value={coreDraft.value.api_host}
              />
            </Field>
            <Field htmlFor="settings-api-port" label="API port">
              <input
                className="input mono"
                id="settings-api-port"
                type="number"
                onChange={(event) =>
                  coreDraft.update((current) => ({
                    ...current,
                    api_port: Number(event.target.value),
                  }))
                }
                value={coreDraft.value.api_port}
              />
            </Field>
            <Field htmlFor="settings-mixed-port" label="Mixed port">
              <input
                className="input mono"
                id="settings-mixed-port"
                type="number"
                onChange={(event) =>
                  networkDraft.update((current) => ({
                    ...current,
                    mixed_port: Number(event.target.value),
                  }))
                }
                value={networkDraft.value.mixed_port}
              />
            </Field>
            <Field htmlFor="settings-socks-port" label="SOCKS port">
              <input
                className="input mono"
                id="settings-socks-port"
                type="number"
                onChange={(event) =>
                  networkDraft.update((current) => ({
                    ...current,
                    socks_port: Number(event.target.value),
                  }))
                }
                value={networkDraft.value.socks_port}
              />
            </Field>
            <Field htmlFor="settings-http-port" label="HTTP port">
              <input
                className="input mono"
                id="settings-http-port"
                type="number"
                onChange={(event) =>
                  networkDraft.update((current) => ({
                    ...current,
                    http_port: Number(event.target.value),
                  }))
                }
                value={networkDraft.value.http_port}
              />
            </Field>
            <Field htmlFor="settings-mode" label="Mode">
              <SelectField
                id="settings-mode"
                onChange={(value) =>
                  networkDraft.update((current) => ({ ...current, mode: value }))
                }
                options={[
                  { value: "rule", label: "rule" },
                  { value: "global", label: "global" },
                  { value: "direct", label: "direct" },
                ]}
                value={networkDraft.value.mode}
              />
            </Field>
            <Field htmlFor="settings-log-level" label="Log level">
              <SelectField
                id="settings-log-level"
                onChange={(value) =>
                  networkDraft.update((current) => ({ ...current, log_level: value }))
                }
                options={[
                  { value: "silent", label: "silent" },
                  { value: "error", label: "error" },
                  { value: "warning", label: "warning" },
                  { value: "info", label: "info" },
                  { value: "debug", label: "debug" },
                ]}
                value={networkDraft.value.log_level}
              />
            </Field>
            <Toggle
              checked={coreDraft.value.auto_start}
              label="daemon 启动时自动启动 core"
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, auto_start: checked }))
              }
            />
            <Toggle
              checked={coreDraft.value.auto_restart}
              label="core 异常退出后自动重启"
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, auto_restart: checked }))
              }
            />
            <Toggle
              checked={coreDraft.value.auto_close_connection}
              label="切换节点后关闭旧连接"
              onChange={(checked) =>
                coreDraft.update((current) => ({
                  ...current,
                  auto_close_connection: checked,
                }))
              }
            />
            <Toggle
              checked={coreDraft.value.auto_switch_selector_group}
              label="父 Selector 自动跟随"
              onChange={(checked) =>
                coreDraft.update((current) => ({
                  ...current,
                  auto_switch_selector_group: checked,
                }))
              }
            />
            <Toggle
              checked={coreDraft.value.validate_config}
              label="重载前执行 mihomo -t"
              onChange={(checked) =>
                coreDraft.update((current) => ({
                  ...current,
                  validate_config: checked,
                }))
              }
            />
            <Toggle
              checked={networkDraft.value.allow_lan}
              label="允许局域网连接"
              onChange={(checked) =>
                networkDraft.update((current) => ({ ...current, allow_lan: checked }))
              }
            />
            <Toggle
              checked={networkDraft.value.ipv6}
              label="启用 IPv6"
              onChange={(checked) =>
                networkDraft.update((current) => ({ ...current, ipv6: checked }))
              }
            />
            <Toggle
              checked={networkDraft.value.unified_delay}
              label="unified-delay"
              onChange={(checked) =>
                networkDraft.update((current) => ({
                  ...current,
                  unified_delay: checked,
                }))
              }
            />
            <Toggle
              checked={networkDraft.value.external_controller}
              label="启用 external-controller"
              onChange={(checked) =>
                networkDraft.update((current) => ({
                  ...current,
                  external_controller: checked,
                }))
              }
            />
          </div>
        </fieldset>
      </Card>

      <CoreManagerCard
        config={config}
        onNotice={onNotice}
        onRefresh={onRefresh}
      />

      <Card
        actions={
          <SectionActions
            dirty={webDirty}
            disabled={actionBusy}
            onReset={() => webDraft.reset()}
          />
        }
        icon="monitor"
        subtitle="bind/port 修改需要重启 daemon；token 与 allowed origins 立即生效。"
        title="WebUI"
      >
        <fieldset className="settings-fieldset" disabled={saving === "all"}>
          <div className="form-grid three">
            <Field htmlFor="settings-web-bind" label="Bind">
              <input
                className="input mono"
                id="settings-web-bind"
                onChange={(event) =>
                  webDraft.update((current) => ({
                    ...current,
                    bind: event.target.value,
                  }))
                }
                value={webDraft.value.bind}
              />
            </Field>
            <Field htmlFor="settings-web-port" label="Port">
              <input
                className="input mono"
                id="settings-web-port"
                type="number"
                onChange={(event) =>
                  webDraft.update((current) => ({
                    ...current,
                    port: Number(event.target.value),
                  }))
                }
                value={webDraft.value.port}
              />
            </Field>
            <Toggle
              checked={webDraft.value.enabled}
              label="启用 HTTP 控制面"
              onChange={(checked) =>
                webDraft.update((current) => ({ ...current, enabled: checked }))
              }
            />
            <Field
              hint="***redacted*** 表示保留已保存 token。"
              htmlFor="settings-web-token"
              label="Token"
            >
              <input
                className="input mono"
                id="settings-web-token"
                onChange={(event) =>
                  webDraft.update((current) => ({
                    ...current,
                    token: event.target.value,
                  }))
                }
                type="password"
                value={webDraft.value.token}
              />
            </Field>
            <Field
              hint="逗号分隔；用于浏览器 Origin allowlist。"
              htmlFor="settings-web-origins"
              label="Allowed origins"
            >
              <input
                className="input mono"
                id="settings-web-origins"
                onChange={(event) =>
                  webDraft.update((current) => ({
                    ...current,
                    allowed_origins: event.target.value
                      .split(",")
                      .map((item) => item.trim())
                      .filter(Boolean),
                  }))
                }
                value={webDraft.value.allowed_origins.join(", ")}
              />
            </Field>
          </div>
        </fieldset>
      </Card>

      <div className="two-column">
        <Card
          actions={
            <SectionActions
              dirty={tunDirty}
              disabled={actionBusy}
              onReset={() => tunDraft.reset()}
            />
          }
          icon="shield"
          subtitle="mihomo 创建设备与路由；mihomo 需要 CAP_NET_ADMIN。"
          title="TUN"
        >
          <div className="section-toggle-head">
            <Toggle
              checked={tunDraft.value.enabled}
              label="启用 TUN"
              onChange={(checked) =>
                tunDraft.update((current) => ({ ...current, enabled: checked }))
              }
            />
            <Badge tone={helper?.tun_supported ? "success" : "warning"}>
              {helper?.tun_supported ? "helper ready" : "helper not verified"}
            </Badge>
          </div>
          <fieldset className="settings-fieldset" disabled={saving === "all"}>
            <div className="form-grid">
              <Field htmlFor="settings-tun-stack" label="Stack">
                <SelectField
                  id="settings-tun-stack"
                  onChange={(value) =>
                    tunDraft.update((current) => ({ ...current, stack: value }))
                  }
                  options={[
                    { value: "system", label: "system" },
                    { value: "gvisor", label: "gvisor" },
                    { value: "mixed", label: "mixed" },
                  ]}
                  value={tunDraft.value.stack}
                />
              </Field>
              <Field htmlFor="settings-tun-device" label="Device">
                <input
                  className="input mono"
                  id="settings-tun-device"
                  onChange={(event) =>
                    tunDraft.update((current) => ({
                      ...current,
                      device: event.target.value,
                    }))
                  }
                  value={tunDraft.value.device}
                />
              </Field>
              <Field hint="0 表示使用内核默认值。" htmlFor="settings-tun-mtu" label="MTU">
                <input
                  className="input mono"
                  id="settings-tun-mtu"
                  type="number"
                  onChange={(event) =>
                    tunDraft.update((current) => ({
                      ...current,
                      mtu: Number(event.target.value),
                    }))
                  }
                  value={tunDraft.value.mtu}
                />
              </Field>
              <Toggle
                checked={tunDraft.value.auto_route}
                label="自动路由"
                onChange={(checked) =>
                  tunDraft.update((current) => ({ ...current, auto_route: checked }))
                }
              />
              <Toggle
                checked={tunDraft.value.strict_route}
                label="严格路由"
                onChange={(checked) =>
                  tunDraft.update((current) => ({ ...current, strict_route: checked }))
                }
              />
              <Toggle
                checked={tunDraft.value.dns_hijack}
                label="DNS hijack"
                onChange={(checked) =>
                  tunDraft.update((current) => ({ ...current, dns_hijack: checked }))
                }
              />
              <Toggle
                checked={tunDraft.value.auto_redirect}
                label="auto-redirect"
                onChange={(checked) =>
                  tunDraft.update((current) => ({ ...current, auto_redirect: checked }))
                }
              />
              <Toggle
                checked={tunDraft.value.auto_detect_interface}
                label="auto-detect-interface"
                onChange={(checked) =>
                  tunDraft.update((current) => ({
                    ...current,
                    auto_detect_interface: checked,
                  }))
                }
              />
              <Field
                className="span-full"
                hint="逗号分隔的 CIDR/IP；非法值会被 daemon 拒绝。"
                htmlFor="settings-tun-exclude"
                label="Route exclude address"
              >
                <input
                  className="input mono"
                  id="settings-tun-exclude"
                  onChange={(event) =>
                    tunDraft.update((current) => ({
                      ...current,
                      route_exclude_address: event.target.value
                        .split(",")
                        .map((item) => item.trim())
                        .filter(Boolean),
                    }))
                  }
                  placeholder="192.168.0.0/16, 10.0.0.0/8"
                  value={tunDraft.value.route_exclude_address.join(", ")}
                />
              </Field>
            </div>
          </fieldset>
        </Card>

        <Card
          actions={
            <SectionActions
              dirty={proxyDirty}
              disabled={actionBusy}
              onReset={resetProxy}
            />
          }
          icon="wifi"
          subtitle="支持 GNOME 与 KDE；auto 模式由 daemon 提供 PAC 并周期校验系统代理。"
          title="系统代理"
        >
          <div className="section-toggle-head">
            <Toggle
              checked={proxyDraft.value.enabled}
              label="启用系统代理"
              onChange={(checked) =>
                proxyDraft.update((current) => ({ ...current, enabled: checked }))
              }
            />
            <Badge tone={helper?.system_proxy_supported ? "success" : "warning"}>
              {helper?.system_proxy_supported
                ? "helper ready"
                : "helper not verified"}
            </Badge>
          </div>
          <fieldset className="settings-fieldset" disabled={saving === "all"}>
            <div className="form-grid">
              <Field htmlFor="settings-proxy-backend" label="Backend">
                <SelectField
                  id="settings-proxy-backend"
                  onChange={(value) =>
                    proxyDraft.update((current) => ({ ...current, backend: value }))
                  }
                  options={[
                    { value: "auto", label: "auto" },
                    { value: "gnome", label: "gnome" },
                    { value: "kde", label: "kde" },
                  ]}
                  value={proxyDraft.value.backend}
                />
              </Field>
              <Field htmlFor="settings-proxy-mode" label="Mode">
                <SelectField
                  id="settings-proxy-mode"
                  onChange={(value) =>
                    proxyDraft.update((current) => ({ ...current, mode: value }))
                  }
                  options={[
                    { value: "manual", label: "manual" },
                    { value: "auto", label: "auto" },
                  ]}
                  value={proxyDraft.value.mode}
                />
              </Field>
              <Field htmlFor="settings-proxy-http" label="HTTP proxy">
                <input
                  className="input mono"
                  id="settings-proxy-http"
                  onChange={(event) =>
                    proxyDraft.update((current) => ({
                      ...current,
                      http_proxy: event.target.value,
                    }))
                  }
                  value={proxyDraft.value.http_proxy}
                />
              </Field>
              <Field htmlFor="settings-proxy-https" label="HTTPS proxy">
                <input
                  className="input mono"
                  id="settings-proxy-https"
                  onChange={(event) =>
                    proxyDraft.update((current) => ({
                      ...current,
                      https_proxy: event.target.value,
                    }))
                  }
                  value={proxyDraft.value.https_proxy}
                />
              </Field>
              <Field
                className="span-full"
                hint="逗号分隔的主机/域名列表；空项会被忽略。"
                htmlFor="settings-proxy-bypass"
                label="Bypass"
              >
                <input
                  className="input mono"
                  id="settings-proxy-bypass"
                  onChange={(event) => updateBypass(event.target.value)}
                  value={bypassText}
                />
              </Field>
              <Toggle
                checked={proxyDraft.value.guard_enabled}
                label="周期重放系统代理"
                onChange={(checked) =>
                  proxyDraft.update((current) => ({
                    ...current,
                    guard_enabled: checked,
                  }))
                }
              />
              <Toggle
                checked={proxyDraft.value.use_default_bypass}
                label="追加默认绕过（localhost / 127.0.0.1 / ::1）"
                onChange={(checked) =>
                  proxyDraft.update((current) => ({
                    ...current,
                    use_default_bypass: checked,
                  }))
                }
              />
              <Field
                hint="最小 10 秒，默认 30 秒。"
                htmlFor="settings-proxy-guard-interval"
                label="Guard interval"
              >
                <input
                  className="input mono"
                  id="settings-proxy-guard-interval"
                  type="number"
                  onChange={(event) =>
                    proxyDraft.update((current) => ({
                      ...current,
                      guard_interval_secs: Number(event.target.value),
                    }))
                  }
                  value={proxyDraft.value.guard_interval_secs}
                />
              </Field>
              <Field
                className="span-full"
                hint="mode=auto 时由 daemon loopback 提供；%mixed-port% 会替换为当前端口。"
                htmlFor="settings-proxy-pac"
                label="PAC script"
              >
                <textarea
                  className="input mono textarea"
                  id="settings-proxy-pac"
                  onChange={(event) =>
                    proxyDraft.update((current) => ({
                      ...current,
                      pac_content: event.target.value,
                    }))
                  }
                  rows={5}
                  value={proxyDraft.value.pac_content}
                />
              </Field>
            </div>
          </fieldset>
        </Card>
      </div>

      <TunPermissionCard onError={onError} onNotice={onNotice} />

      <DnsSettingsCard
        dirty={dnsDirty}
        disabled={saving === "all"}
        onChange={dnsDraft.update}
        onReset={dnsDraft.reset}
        value={dnsDraft.value}
      />

      <GeoSettingsCard
        dirty={geoDirty}
        disabled={saving === "all"}
        onChange={geoDraft.update}
        onError={onError}
        onNotice={onNotice}
        onReset={geoDraft.reset}
        value={geoDraft.value}
      />

      <Card
        actions={
          <SectionActions
            dirty={webdavDirty}
            disabled={actionBusy}
            onReset={() => webdavDraft.reset()}
          />
        }
        icon="cloud"
        subtitle="加密 JSON bundle 包含配置与 profile；恢复操作位于危险区。"
        title="WebDAV"
      >
        <fieldset className="settings-fieldset" disabled={saving === "all"}>
          <div className="form-grid three">
            <Toggle
              checked={webdavDraft.value.enabled}
              label="启用 WebDAV"
              onChange={(checked) =>
                webdavDraft.update((current) => ({ ...current, enabled: checked }))
              }
            />
            <Field htmlFor="settings-webdav-url" label="URL">
              <input
                className="input mono"
                id="settings-webdav-url"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    url: event.target.value,
                  }))
                }
                placeholder="https://dav.example/remote.php/dav/files/user"
                value={webdavDraft.value.url}
              />
            </Field>
            <Field htmlFor="settings-webdav-dir" label="Remote dir">
              <input
                className="input mono"
                id="settings-webdav-dir"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    remote_dir: event.target.value,
                  }))
                }
                value={webdavDraft.value.remote_dir}
              />
            </Field>
            <Field htmlFor="settings-webdav-user" label="Username">
              <input
                className="input"
                id="settings-webdav-user"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    username: event.target.value,
                  }))
                }
                value={webdavDraft.value.username}
              />
            </Field>
            <Field
              hint="显示 ***redacted*** 表示保留已保存密码。"
              htmlFor="settings-webdav-password"
              label="Password"
            >
              <input
                className="input"
                id="settings-webdav-password"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    password: event.target.value,
                  }))
                }
                type="password"
                value={webdavDraft.value.password}
              />
            </Field>
            <Toggle
              checked={webdavDraft.value.auto_backup}
              label="自动备份"
              onChange={(checked) =>
                webdavDraft.update((current) => ({ ...current, auto_backup: checked }))
              }
            />
            <Field
              hint="必填；WebDAV 备份使用 PBKDF2 + CHACHA20_POLY1305 加密。"
              htmlFor="settings-webdav-passphrase"
              label="Backup passphrase"
            >
              <input
                className="input"
                id="settings-webdav-passphrase"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    backup_passphrase: event.target.value,
                  }))
                }
                type="password"
                value={webdavDraft.value.backup_passphrase}
              />
            </Field>
            <Toggle
              checked={webdavDraft.value.auto_backup_on_change}
              label="配置变更时备份"
              onChange={(checked) =>
                webdavDraft.update((current) => ({
                  ...current,
                  auto_backup_on_change: checked,
                }))
              }
            />
            <Field
              hint="小时；仅自动备份启用时生效。"
              htmlFor="settings-webdav-interval"
              label="Backup interval"
            >
              <input
                className="input mono"
                id="settings-webdav-interval"
                type="number"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    auto_backup_interval_hours: Number(event.target.value),
                  }))
                }
                value={webdavDraft.value.auto_backup_interval_hours}
              />
            </Field>
            <Field
              hint="本地保留最近 N 份，默认 20。"
              htmlFor="settings-webdav-keep"
              label="Keep snapshots"
            >
              <input
                className="input mono"
                id="settings-webdav-keep"
                type="number"
                onChange={(event) =>
                  webdavDraft.update((current) => ({
                    ...current,
                    auto_backup_keep: Number(event.target.value),
                  }))
                }
                value={webdavDraft.value.auto_backup_keep}
              />
            </Field>
          </div>
        </fieldset>
        <div className="section-divider" />
        <div className="button-row">
          <Button
            disabled={actionBusy || webdavDirty}
            loading={action === "backup-dry"}
            onClick={() => void backup(true)}
            size="sm"
            variant="secondary"
          >
            备份预检
          </Button>
          <Button
            disabled={actionBusy || webdavDirty}
            loading={action === "backup"}
            onClick={() => void backup(false)}
            size="sm"
            variant="secondary"
          >
            立即备份
          </Button>
        </div>
        <p className="section-note">
          {webdavDirty
            ? "先保存 WebDAV 修改，再执行备份。恢复会覆盖本地状态，只能在下方危险区执行。"
            : "备份使用已保存的 WebDAV 配置；恢复会覆盖本地状态，只能在下方危险区执行。"}
        </p>
      </Card>

      <Card
        actions={
          <SectionActions
            dirty={updatesDirty}
            disabled={actionBusy}
            onReset={() => updatesDraft.reset()}
          />
        }
        icon="download"
        subtitle="下载到 staged 文件后原子替换，保留 .old 备份并可回滚；需重启生效。"
        title="自动更新"
      >
        <div className="update-summary">
          <Badge tone={updateTone(updateStatus?.state ?? "idle")}>
            {updateStatus?.state ?? "idle"}
          </Badge>
          <span>
            current {updateStatus?.current_version ?? "—"}
            {updateStatus?.available_version
              ? ` · available ${updateStatus.available_version}`
              : ""}
          </span>
          {updateStatus?.error && (
            <span className="update-error">{updateStatus.error}</span>
          )}
        </div>
        <div className="button-row">
          <Button
            disabled={actionBusy || updatesDirty}
            loading={action === "check"}
            onClick={() => void checkUpdate()}
            size="sm"
            variant="secondary"
          >
            检查更新
          </Button>
          <Button
            disabled={actionBusy || updatesDirty}
            loading={action === "apply"}
            onClick={() => void applyUpdate()}
            size="sm"
            variant="secondary"
          >
            下载
          </Button>
          <Button
            disabled={actionBusy || !updateStatus?.staged_path}
            loading={action === "install"}
            onClick={() => void installUpdate()}
            size="sm"
            variant="secondary"
          >
            安装
          </Button>
        </div>
        {updatesDirty && (
          <p className="section-note">先保存更新设置，再检查或下载新版本。</p>
        )}
        {updateStatus?.notes && (
          <p className="section-note update-notes">{updateStatus.notes}</p>
        )}
        <div className="section-divider" />
        <fieldset className="settings-fieldset" disabled={saving === "all"}>
          <div className="form-grid three">
            <Toggle
              checked={updatesDraft.value.enabled}
              label="启用更新检查"
              onChange={(checked) =>
                updatesDraft.update((current) => ({ ...current, enabled: checked }))
              }
            />
            <Field htmlFor="settings-update-channel" label="Channel">
              <SelectField
                id="settings-update-channel"
                onChange={(value) =>
                  updatesDraft.update((current) => ({ ...current, channel: value }))
                }
                options={[
                  { value: "stable", label: "stable" },
                  { value: "beta", label: "beta" },
                ]}
                value={updatesDraft.value.channel}
              />
            </Field>
            <Field htmlFor="settings-update-url" label="Manifest URL">
              <input
                className="input mono"
                id="settings-update-url"
                onChange={(event) =>
                  updatesDraft.update((current) => ({
                    ...current,
                    manifest_url: event.target.value,
                  }))
                }
                value={updatesDraft.value.manifest_url}
              />
            </Field>
            <Toggle
              checked={updatesDraft.value.auto_check}
              label="自动检查"
              onChange={(checked) =>
                updatesDraft.update((current) => ({ ...current, auto_check: checked }))
              }
            />
            <Toggle
              checked={updatesDraft.value.auto_install}
              label="下载后自动安装"
              onChange={(checked) =>
                updatesDraft.update((current) => ({
                  ...current,
                  auto_install: checked,
                }))
              }
            />
            <Toggle
              checked={updatesDraft.value.auto_restart}
              label="安装后重启 user service"
              onChange={(checked) =>
                updatesDraft.update((current) => ({
                  ...current,
                  auto_restart: checked,
                }))
              }
            />
            <Field
              className="span-full"
              hint="Ed25519 公钥 hex；非空时强制校验 manifest.signature。"
              htmlFor="settings-update-public-key"
              label="Manifest public key"
            >
              <input
                className="input mono"
                id="settings-update-public-key"
                onChange={(event) =>
                  updatesDraft.update((current) => ({
                    ...current,
                    public_key: event.target.value,
                  }))
                }
                value={updatesDraft.value.public_key}
              />
            </Field>
          </div>
        </fieldset>
      </Card>

      <Card
        actions={
          <Button
            disabled={notifications === "granted" || notifications === "unsupported"}
            onClick={() => void enableNotifications()}
            size="sm"
            variant="secondary"
          >
            {notifications === "granted" ? "已授权" : "请求授权"}
          </Button>
        }
        icon="info"
        subtitle="由 WebUI 使用浏览器 Notification API 发送；只通知更新、核心失败和配置应用失败。"
        title="桌面通知"
      >
        <dl className="kv">
          <div>
            <dt>permission</dt>
            <dd>
              <Badge
                tone={
                  notifications === "granted"
                    ? "success"
                    : notifications === "denied"
                      ? "danger"
                      : "warning"
                }
              >
                {notifications}
              </Badge>
            </dd>
          </div>
          <div>
            <dt>说明</dt>
            <dd>
              {notifications === "denied"
                ? "浏览器已拒绝通知；需要在站点权限中手动恢复。"
                : notifications === "unsupported"
                  ? "当前 WebView 不支持 Notification API。"
                  : "授权后，daemon 事件会触发桌面通知。"}
            </dd>
          </div>
        </dl>
      </Card>

      <Card
        icon="shield"
        subtitle="特权操作通过固定枚举与 Unix socket 下发。"
        title="Helper"
      >
        <dl className="kv">
          <div>
            <dt>status</dt>
            <dd>
              <Badge tone={helper?.available ? "success" : "warning"}>
                {helper?.available ? "available" : "unavailable"}
              </Badge>
            </dd>
          </div>
          <div>
            <dt>socket</dt>
            <dd className="mono">{helper?.socket_path ?? "—"}</dd>
          </div>
          <div>
            <dt>message</dt>
            <dd>{helper?.message ?? "—"}</dd>
          </div>
        </dl>
      </Card>

      <Card
        className="card-danger"
        icon="alert"
        subtitle="这些操作会覆盖配置或替换二进制，执行前会再次确认。"
        title="危险区"
      >
        <div className="danger-list">
          <div className="danger-row">
            <div className="danger-copy">
              <strong>从 WebDAV 恢复</strong>
              <span>覆盖当前配置与 profile；可先执行预检。</span>
            </div>
            <div className="button-row">
              <Button
                disabled={actionBusy}
                loading={action === "restore-dry"}
                onClick={() => void restoreDryRun()}
                size="sm"
                variant="secondary"
              >
                恢复预检
              </Button>
              <Button
                disabled={actionBusy}
                icon={<Icon name="upload" size={14} />}
                onClick={() => setConfirmAction("restore")}
                size="sm"
                variant="danger"
              >
                恢复
              </Button>
            </div>
          </div>
          <div className="danger-row">
            <div className="danger-copy">
              <strong>回滚更新</strong>
              <span>
                {updateStatus?.backup_path
                  ? "恢复上一次安装的备份二进制，重启后生效。"
                  : "当前没有可用的备份二进制。"}
              </span>
            </div>
            <Button
              disabled={actionBusy || !updateStatus?.backup_path}
              icon={<Icon name="refresh" size={14} />}
              onClick={() => setConfirmAction("rollback")}
              size="sm"
              variant="danger"
            >
              回滚
            </Button>
          </div>
        </div>
      </Card>

      <ConfirmDialog
        busy={action === "restore" || action === "rollback"}
        confirmLabel={confirmCopy.confirmLabel}
        description={confirmCopy.description}
        onCancel={() => setConfirmAction(null)}
        onConfirm={confirm}
        open={confirmAction !== null}
        title={confirmCopy.title}
      />
    </div>
  );
}
