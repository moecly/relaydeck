import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../api/client";
import {
  notificationSupport,
  requestNotifications,
  type NotificationSupport,
} from "../notifications";
import type {
  AppConfig,
  CoreConfig,
  DaemonEvent,
  DaemonStatus,
  DnsConfig,
  GeoConfig,
  HelperStatus,
  NetworkConfig,
  ProxyControlsStatus,
  SystemProxyConfig,
  TunConfig,
  UpdateConfig,
  UpdateStatus,
  WebConfig,
  WebDavConfig,
} from "../api/types";
import { useDraft } from "../hooks/useDraft";
import { useAppearance } from "../hooks/useAppearance";
import {
  clampText,
  coreTone,
  errorMessage,
  formatDate,
  updateTone,
} from "../format";
import { useI18n } from "../i18n";
import { ConfirmDialog } from "./Modal";
import { AppearanceField } from "./AppearanceMenu";
import { Icon } from "./icons";
import { proxyControlStatus } from "./ProxyControls";
import {
  Badge,
  Banner,
  Button,
  CopyValue,
  DirtyBadge,
  EmptyState,
  Field,
  LanguageToggle,
  PageHeader,
  SettingsGroup,
  SettingsSection,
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

const SECTION_LABELS: Record<Section, [string, string]> = {
  core: ["Core and network", "Core 与网络"],
  web: ["WebUI", "WebUI"],
  tun: ["TUN", "TUN"],
  proxy: ["System proxy", "系统代理"],
  dns: ["DNS", "DNS"],
  geo: ["Geo", "Geo"],
  webdav: ["WebDAV", "WebDAV"],
  updates: ["Automatic updates", "自动更新"],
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
  const { t } = useI18n();
  return (
    <>
      <DirtyBadge dirty={dirty} />
      <Button disabled={!dirty || disabled} onClick={onReset} size="sm" variant="secondary">
        {t("Reset", "重置")}
      </Button>
    </>
  );
}

function SettingRow({
  title,
  description,
  children,
}: {
  title: ReactNode;
  description?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="setting-row">
      <div className="setting-row-text">
        <strong>{title}</strong>
        {description && <span>{description}</span>}
      </div>
      <div className="setting-row-control">{children}</div>
    </div>
  );
}

function resultSummary(result: Record<string, unknown>) {
  return clampText(JSON.stringify(result), 220);
}

export function SettingsPage({
  config,
  helper,
  status,
  updateStatus,
  events,
  busy,
  onRefresh,
  onError,
  onNotice,
  onDirtyChange,
  proxyControls,
  onCore,
  onToggleSystemProxy,
  onToggleTun,
}: {
  config: AppConfig;
  helper: HelperStatus | null;
  status: DaemonStatus;
  updateStatus: UpdateStatus | null;
  events: DaemonEvent[];
  busy: string | null;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onDirtyChange: (dirty: boolean) => void;
  proxyControls: ProxyControlsStatus | null;
  onCore: (action: "start" | "stop" | "reload") => Promise<void>;
  onToggleSystemProxy: (
    enabled: boolean,
    override?: SystemProxyConfig,
  ) => Promise<boolean>;
  onToggleTun: (enabled: boolean, override?: TunConfig) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const { resetAppearance } = useAppearance();
  const sectionLabel = (section: Section) =>
    t(SECTION_LABELS[section][0], SECTION_LABELS[section][1]);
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
  const actionBusy = action !== null || saving !== null || busy !== null;
  const settingsLocked = saving === "all" || busy !== null;
  const tunControlStatus = proxyControls
    ? proxyControlStatus(proxyControls.tun)
    : null;
  const systemProxyControlStatus = proxyControls
    ? proxyControlStatus(proxyControls.system_proxy)
    : null;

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

  async function toggleTunNow(checked: boolean) {
    const preserveDraft = tunDraft.dirty;
    const saved = await onToggleTun(checked);
    if (!saved) return;
    if (preserveDraft) {
      tunDraft.update((current) => ({ ...current, enabled: checked }));
    } else {
      tunDraft.reset();
    }
  }

  async function toggleSystemProxyNow(checked: boolean) {
    const preserveDraft = proxyDraft.dirty;
    const saved = await onToggleSystemProxy(checked);
    if (!saved) return;
    if (preserveDraft) {
      proxyDraft.update((current) => ({ ...current, enabled: checked }));
    } else {
      proxyDraft.reset();
    }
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
          ? t("; applied {fields}", "；已应用 {fields}", {
              fields: result.applied.join(t(", ", "、")),
            })
          : "";
        const restart = result.restart_required.length
          ? t("; daemon restart required: {fields}", "；需重启 daemon：{fields}", {
              fields: result.restart_required.join(t(", ", "、")),
            })
          : "";
        effectsNote = `${applied}${restart}`;
        if (coreDirty) {
          coreDraft.markSaved(coreDraft.value);
          networkDraft.markSaved(networkDraft.value);
          completed.push(sectionLabel("core"));
        }
        if (webDirty) {
          webDraft.markSaved(webDraft.value);
          completed.push(sectionLabel("web"));
        }
        if (updatesDirty) {
          updatesDraft.markSaved(updatesDraft.value);
          completed.push(sectionLabel("updates"));
        }
        if (dnsDirty) {
          dnsDraft.markSaved(dnsDraft.value);
          completed.push(sectionLabel("dns"));
        }
        if (geoDirty) {
          geoDraft.markSaved(geoDraft.value);
          completed.push(sectionLabel("geo"));
        }
      }

      if (tunDirty) {
        currentSection = "tun";
        await api.updateTun(tunDraft.value.enabled, tunDraft.value);
        tunDraft.markSaved(tunDraft.value);
        completed.push(sectionLabel("tun"));
      }

      if (proxyDirty) {
        currentSection = "proxy";
        await api.updateSystemProxy(proxyDraft.value.enabled, proxyDraft.value);
        proxyDraft.markSaved(proxyDraft.value);
        completed.push(sectionLabel("proxy"));
      }

      if (webdavDirty) {
        currentSection = "webdav";
        await api.updateWebdav(webdavDraft.value);
        webdavDraft.markSaved(webdavDraft.value);
        completed.push(sectionLabel("webdav"));
      }

      await onRefresh();
      onNotice(
        t("Saved: {sections}{effects}", "已保存：{sections}{effects}", {
          sections: completed.join(t(", ", "、")),
          effects: effectsNote,
        }),
      );
    } catch (error) {
      setSaveError(
        t(
          "Failed to save {section}: {error}",
          "{section}保存失败：{error}",
          { section: sectionLabel(currentSection), error: errorMessage(error) },
        ),
      );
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
        t(
          "{action} complete: {result}",
          "{action}完成：{result}",
          {
            action: dryRun
              ? t("Backup dry run", "备份预检")
              : t("Backup", "备份"),
            result: resultSummary(result),
          },
        ),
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
      onNotice(
        t(
          "Restore dry run complete: {result}",
          "恢复预检完成：{result}",
          { result: resultSummary(result) },
        ),
      );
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
      onNotice(
        t("Restore complete: {result}", "恢复完成：{result}", {
          result: resultSummary(result),
        }),
      );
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
      onNotice(
        t("Update check: {state}", "更新检查：{state}", { state: result.state }),
      );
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
      onNotice(
        t("Update status: {state}", "更新状态：{state}", { state: result.state }),
      );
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
        result.restart_required
          ? t(
              "Update installed; restart to activate it.",
              "更新已安装，重启后生效。",
            )
          : t("Update status: {state}", "更新状态：{state}", {
              state: result.state,
            }),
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
        result.restart_required
          ? t("Rolled back; restart to activate it.", "已回滚，重启后生效。")
          : t("Update status: {state}", "更新状态：{state}", {
              state: result.state,
            }),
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
    coreDirty && sectionLabel("core"),
    webDirty && sectionLabel("web"),
    tunDirty && sectionLabel("tun"),
    proxyDirty && sectionLabel("proxy"),
    dnsDirty && sectionLabel("dns"),
    geoDirty && sectionLabel("geo"),
    webdavDirty && sectionLabel("webdav"),
    updatesDirty && sectionLabel("updates"),
  ].filter((value): value is string => Boolean(value));
  const recentEvents = events.slice(-8).reverse();

  const confirmCopy =
    confirmAction === "restore"
      ? {
          confirmLabel: t("Overwrite and restore", "覆盖并恢复"),
          description: t(
            "Restoring from WebDAV overwrites the current config and profiles. Back up first and verify the remote bundle.",
            "从 WebDAV 恢复会覆盖当前配置与 profile。建议先备份，并确认远端 bundle 是预期版本。",
          ),
          title: t("Restore from WebDAV?", "从 WebDAV 恢复？"),
        }
      : confirmAction === "rollback"
        ? {
            confirmLabel: t("Roll back", "回滚"),
            description: t(
              "Restore the previously installed backup binary; it takes effect after a daemon restart.",
              "恢复上一次安装的备份二进制，daemon 重启后生效。",
            ),
            title: t("Roll back update?", "回滚更新？"),
          }
        : {
            confirmLabel: t("Discard changes", "放弃更改"),
            description: t(
              "All settings sections return to the daemon's current values; unsaved changes are lost.",
              "所有设置分区会回到 daemon 当前值，未保存的修改会丢失。",
            ),
            title: t("Discard all unsaved changes?", "放弃所有未保存的更改？"),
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
    <div className="page-stack motion-view-in">
      <PageHeader
        actions={
          <div className="button-row">
            <Button
              disabled={!anyDirty || actionBusy}
              onClick={() => setConfirmAction("reset")}
              size="sm"
              variant="secondary"
            >
              {t("Reset all", "重置全部")}
            </Button>
            <Button
              disabled={!anyDirty || action !== null || busy !== null}
              loading={saving === "all"}
              onClick={() => void saveAll()}
              size="sm"
              variant="primary"
            >
              {t("Save changes", "保存更改")}
            </Button>
          </div>
        }
        description={t(
          "Configuration is written by the daemon. Before saving, the latest config is loaded and only changed sections are merged; redacted secrets keep their stored values.",
          "配置写入 daemon。保存前会读取最新配置，只合并当前修改的分区；秘密字段显示为脱敏值时由 daemon 保留原值。",
        )}
        eyebrow="SETTINGS"
        meta={
          <>
            <DirtyBadge dirty={anyDirty} />
            <span>
              {anyDirty
                ? t(
                    "{count} section(s) pending",
                    "{count} 个分区待保存",
                    { count: dirtyLabels.length },
                  )
                : t("All changes saved", "所有更改已保存")}
            </span>
          </>
        }
        title={t("Runtime settings", "运行设置")}
      />

      {saveError && (
        <Banner
          onDismiss={() => setSaveError(null)}
          title={t("Save failed", "保存失败")}
          tone="danger"
        >
          {saveError}
        </Banner>
      )}

      <SettingsGroup
        description={t(
          "Theme, density, contrast, palette, motion and language apply immediately in this browser.",
          "主题、密度、对比度、色板、动效与语言会立即在此浏览器生效。",
        )}
        icon="palette"
        title={t("Appearance", "外观")}
      >
        <div className="setting-rows">
          <SettingRow
            description={t(
              "Follow the system or choose a light or dark surface.",
              "跟随系统，或选择浅色 / 深色界面。",
            )}
            title={t("Theme", "主题")}
          >
            <AppearanceField kind="theme" />
          </SettingRow>
          <SettingRow
            description={t(
              "Keep the workbench default or opt into a denser or roomier layout.",
              "保持工作台默认，或显式切换更紧凑 / 更宽松的布局。",
            )}
            title={t("Density", "密度")}
          >
            <AppearanceField kind="density" />
          </SettingRow>
          <SettingRow
            description={t(
              "Follow the system, force standard contrast, or increase border and text contrast.",
              "跟随系统、固定标准对比度，或提高边框与文字对比度。",
            )}
            title={t("Contrast", "对比度")}
          >
            <AppearanceField kind="contrast" />
          </SettingRow>
          <SettingRow
            description={t(
              "Use a colorblind-safe status palette.",
              "使用对色盲更友好的状态配色。",
            )}
            title={t("Palette", "色板")}
          >
            <AppearanceField kind="palette" />
          </SettingRow>
          <SettingRow
            description={t(
              "Follow system reduced motion, or choose full or reduced feedback explicitly.",
              "跟随系统减少动态，或显式选择完整 / 减少动效。",
            )}
            title={t("Motion", "动效")}
          >
            <AppearanceField kind="motion" />
          </SettingRow>
          <SettingRow
            description={t(
              "Switch the interface language immediately.",
              "立即切换界面语言。",
            )}
            title={t("Language", "语言")}
          >
            <LanguageToggle />
          </SettingRow>
          <SettingRow
            description={t(
              "Restore theme, density, contrast, palette and motion to their defaults.",
              "将主题、密度、对比度、色板与动效恢复为默认值。",
            )}
            title={t("Reset appearance", "重置外观")}
          >
            <Button onClick={resetAppearance} size="sm" variant="secondary">
              {t("Reset", "重置")}
            </Button>
          </SettingRow>
        </div>
      </SettingsGroup>

      <SettingsGroup
        description={t(
          "Core process, ingress ports, WebUI, managed core binaries, TUN, system proxy, DNS and Geo.",
          "内核进程、入口端口、WebUI、托管内核二进制、TUN、系统代理、DNS 与 Geo。",
        )}
        icon="server"
        title={t("Core and network", "Core 与网络")}
      >
        <SettingsSection
          actions={
            <SectionActions
              dirty={coreDirty}
              disabled={actionBusy}
              onReset={resetCore}
            />
          }
          description={t(
            "Core process, control API and mihomo ingress ports.",
            "内核进程、控制 API 与 mihomo 入口端口。",
          )}
          title={t("Core process and ports", "内核进程与端口")}
        >
          <fieldset className="settings-fieldset" disabled={settingsLocked}>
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
              label={t("Use managed core", "使用托管内核")}
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, managed: checked }))
              }
            />
            <Field htmlFor="settings-core-channel" label={t("Core channel", "内核通道")}>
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
              hint={t(
                "Leave empty to use mihomo GitHub releases; a custom manifest must contain version/assets/sha256.",
                "留空使用 mihomo GitHub release；自定义 manifest 需包含 version/assets/sha256。",
              )}
              htmlFor="settings-core-manifest"
              label={t("Core manifest URL", "内核 manifest URL")}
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
              label={t(
                "Auto-install a missing core on explicit start",
                "显式启动时自动安装缺失内核",
              )}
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
              label={t("Start core when the daemon starts", "daemon 启动时自动启动 core")}
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, auto_start: checked }))
              }
            />
            <Toggle
              checked={coreDraft.value.auto_restart}
              label={t("Restart core after an unexpected exit", "core 异常退出后自动重启")}
              onChange={(checked) =>
                coreDraft.update((current) => ({ ...current, auto_restart: checked }))
              }
            />
            <Toggle
              checked={coreDraft.value.auto_close_connection}
              label={t(
                "Close stale connections after switching nodes",
                "切换节点后关闭旧连接",
              )}
              onChange={(checked) =>
                coreDraft.update((current) => ({
                  ...current,
                  auto_close_connection: checked,
                }))
              }
            />
            <Toggle
              checked={coreDraft.value.auto_switch_selector_group}
              label={t("Follow parent Selector automatically", "父 Selector 自动跟随")}
              onChange={(checked) =>
                coreDraft.update((current) => ({
                  ...current,
                  auto_switch_selector_group: checked,
                }))
              }
            />
            <Toggle
              checked={coreDraft.value.validate_config}
              label={t("Run mihomo -t before reload", "重载前执行 mihomo -t")}
              onChange={(checked) =>
                coreDraft.update((current) => ({
                  ...current,
                  validate_config: checked,
                }))
              }
            />
            <Toggle
              checked={networkDraft.value.allow_lan}
              label={t("Allow LAN connections", "允许局域网连接")}
              onChange={(checked) =>
                networkDraft.update((current) => ({ ...current, allow_lan: checked }))
              }
            />
            <Toggle
              checked={networkDraft.value.ipv6}
              label={t("Enable IPv6", "启用 IPv6")}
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
              label={t("Enable external-controller", "启用 external-controller")}
              onChange={(checked) =>
                networkDraft.update((current) => ({
                  ...current,
                  external_controller: checked,
                }))
              }
            />
            </div>
          </fieldset>
        </SettingsSection>

        <SettingsSection
          actions={
            <SectionActions
              dirty={webDirty}
              disabled={actionBusy}
              onReset={() => webDraft.reset()}
            />
          }
          description={t(
            "Bind/port changes require a daemon restart; allowed origins apply immediately.",
            "bind/port 修改需要重启 daemon；allowed origins 立即生效。",
          )}
          title="WebUI"
        >
          <fieldset className="settings-fieldset" disabled={settingsLocked}>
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
              label={t("Enable HTTP control plane", "启用 HTTP 控制面")}
              onChange={(checked) =>
                webDraft.update((current) => ({ ...current, enabled: checked }))
              }
            />
            <Field
              hint={t(
                "Comma-separated browser Origin allowlist. Use * to allow any origin; authentication is still required.",
                "逗号分隔的浏览器 Origin allowlist；使用 * 允许任意来源，API 仍要求登录认证。",
              )}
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
        </SettingsSection>

        <CoreManagerCard
          config={config}
          embedded
          onNotice={onNotice}
          onRefresh={onRefresh}
        />
        <SettingsSection
          actions={
            <SectionActions
              dirty={tunDirty}
              disabled={actionBusy}
              onReset={() => tunDraft.reset()}
            />
          }
          description={t(
            "mihomo creates the device and routes; the switch applies immediately and rolls back on failure. mihomo needs CAP_NET_ADMIN.",
            "mihomo 创建设备与路由；开关立即应用，失败会回滚；mihomo 需要 CAP_NET_ADMIN。",
          )}
          title="TUN"
        >
          <div className="section-toggle-head">
            <Toggle
              checked={proxyControls?.tun.configured ?? config.tun.enabled}
              disabled={actionBusy}
              label={t("Enable TUN", "启用 TUN")}
              onChange={(checked) => void toggleTunNow(checked)}
            />
            <div className="button-row">
              {busy === "tun" && (
                <Badge tone="info">{t("Applying…", "应用中…")}</Badge>
              )}
              {tunControlStatus && (
                <Badge tone={tunControlStatus.tone}>
                  {t(tunControlStatus.label[0], tunControlStatus.label[1])}
                </Badge>
              )}
              <Badge tone={helper?.tun_supported ? "success" : "warning"}>
                {helper?.tun_supported
                  ? t("helper ready", "helper 就绪")
                  : t("helper not verified", "helper 未验证")}
              </Badge>
            </div>
          </div>
          {proxyControls?.tun.last_error && (
            <p className="proxy-control-error" role="status">
              {proxyControls.tun.last_error}
            </p>
          )}
          <fieldset className="settings-fieldset" disabled={settingsLocked}>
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
              <Field
                hint={t("0 uses the core default.", "0 表示使用内核默认值。")}
                htmlFor="settings-tun-mtu"
                label="MTU"
              >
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
                label={t("Auto route", "自动路由")}
                onChange={(checked) =>
                  tunDraft.update((current) => ({ ...current, auto_route: checked }))
                }
              />
              <Toggle
                checked={tunDraft.value.strict_route}
                label={t("Strict route", "严格路由")}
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
                hint={t(
                  "Comma-separated CIDR/IP values; the daemon rejects invalid entries.",
                  "逗号分隔的 CIDR/IP；非法值会被 daemon 拒绝。",
                )}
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
        </SettingsSection>

        <SettingsSection
          actions={
            <SectionActions
              dirty={proxyDirty}
              disabled={actionBusy}
              onReset={resetProxy}
            />
          }
          description={t(
            "Supports GNOME and KDE; the switch applies immediately and rolls back on failure. In auto mode the daemon serves PAC and periodically verifies the system proxy.",
            "支持 GNOME 与 KDE；开关立即应用，失败会回滚；auto 模式由 daemon 提供 PAC 并周期校验系统代理。",
          )}
          title={t("System proxy", "系统代理")}
        >
          <div className="section-toggle-head">
            <Toggle
              checked={
                proxyControls?.system_proxy.configured ??
                config.system_proxy.enabled
              }
              disabled={actionBusy}
              label={t("Enable system proxy", "启用系统代理")}
              onChange={(checked) => void toggleSystemProxyNow(checked)}
            />
            <div className="button-row">
              {busy === "system-proxy" && (
                <Badge tone="info">{t("Applying…", "应用中…")}</Badge>
              )}
              {systemProxyControlStatus && (
                <Badge tone={systemProxyControlStatus.tone}>
                  {t(
                    systemProxyControlStatus.label[0],
                    systemProxyControlStatus.label[1],
                  )}
                </Badge>
              )}
              <Badge
                tone={helper?.system_proxy_supported ? "success" : "warning"}
              >
                {helper?.system_proxy_supported
                  ? t("helper ready", "helper 就绪")
                  : t("helper not verified", "helper 未验证")}
              </Badge>
            </div>
          </div>
          {proxyControls?.system_proxy.last_error && (
            <p className="proxy-control-error" role="status">
              {proxyControls.system_proxy.last_error}
            </p>
          )}
          <fieldset className="settings-fieldset" disabled={settingsLocked}>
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
                hint={t(
                  "Comma-separated custom hosts/domains; empty entries are ignored. Default loopback and LAN bypass is merged when enabled below.",
                  "逗号分隔的自定义主机/域名；空项会被忽略。启用下方选项时会合并默认回环与内网绕过。",
                )}
                htmlFor="settings-proxy-bypass"
                label={t("Custom bypass", "自定义绕过")}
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
                label={t(
                  "Periodically reapply the system proxy",
                  "周期重放系统代理",
                )}
                onChange={(checked) =>
                  proxyDraft.update((current) => ({
                    ...current,
                    guard_enabled: checked,
                  }))
                }
              />
              <Toggle
                checked={proxyDraft.value.use_default_bypass}
                label={t(
                  "Append CVR default bypass (localhost, loopback, LAN CIDRs, ::1)",
                  "追加 CVR 默认绕过（localhost、回环、内网网段、::1）",
                )}
                onChange={(checked) =>
                  proxyDraft.update((current) => ({
                    ...current,
                    use_default_bypass: checked,
                  }))
                }
              />
              <Field
                hint={t(
                  "Minimum 10 seconds; default 30 seconds.",
                  "最小 10 秒，默认 30 秒。",
                )}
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
                hint={t(
                  "Served by the daemon loopback in mode=auto; %mixed-port% is replaced with the current port.",
                  "mode=auto 时由 daemon loopback 提供；%mixed-port% 会替换为当前端口。",
                )}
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
        </SettingsSection>

        <TunPermissionCard embedded onError={onError} onNotice={onNotice} />
        <DnsSettingsCard
          dirty={dnsDirty}
          disabled={settingsLocked}
          embedded
          onChange={dnsDraft.update}
          onReset={dnsDraft.reset}
          tunEnabled={tunDraft.value.enabled}
          value={dnsDraft.value}
        />

        <GeoSettingsCard
          dirty={geoDirty}
          disabled={settingsLocked}
          embedded
          onChange={geoDraft.update}
          onError={onError}
          onNotice={onNotice}
          onReset={geoDraft.reset}
          value={geoDraft.value}
        />
      </SettingsGroup>

      <SettingsGroup
        description={t(
          "WebDAV backup and restore, automatic updates and browser notifications.",
          "WebDAV 备份与恢复、自动更新与浏览器通知。",
        )}
        icon="cloud"
        title={t("Sync and updates", "同步与更新")}
      >
        <SettingsSection
          actions={
            <SectionActions
              dirty={webdavDirty}
              disabled={actionBusy}
              onReset={() => webdavDraft.reset()}
            />
          }
          description={t(
            "The encrypted JSON bundle contains config and profiles; restore lives in the danger zone.",
            "加密 JSON bundle 包含配置与 profile；恢复操作位于危险区。",
          )}
          title="WebDAV"
        >
          <fieldset className="settings-fieldset" disabled={settingsLocked}>
            <div className="form-grid three">
            <Toggle
              checked={webdavDraft.value.enabled}
              label={t("Enable WebDAV", "启用 WebDAV")}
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
              hint={t(
                "Showing ***redacted*** keeps the saved password.",
                "显示 ***redacted*** 表示保留已保存密码。",
              )}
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
              label={t("Automatic backup", "自动备份")}
              onChange={(checked) =>
                webdavDraft.update((current) => ({ ...current, auto_backup: checked }))
              }
            />
            <Field
              hint={t(
                "Required; WebDAV backups use PBKDF2 + CHACHA20_POLY1305 encryption.",
                "必填；WebDAV 备份使用 PBKDF2 + CHACHA20_POLY1305 加密。",
              )}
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
              label={t("Back up when configuration changes", "配置变更时备份")}
              onChange={(checked) =>
                webdavDraft.update((current) => ({
                  ...current,
                  auto_backup_on_change: checked,
                }))
              }
            />
            <Field
              hint={t(
                "Hours; applies only when automatic backup is enabled.",
                "小时；仅自动备份启用时生效。",
              )}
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
              hint={t(
                "Keep the latest N local snapshots; default 20.",
                "本地保留最近 N 份，默认 20。",
              )}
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
              {t("Backup dry run", "备份预检")}
            </Button>
            <Button
              disabled={actionBusy || webdavDirty}
              loading={action === "backup"}
              onClick={() => void backup(false)}
              size="sm"
              variant="secondary"
            >
              {t("Back up now", "立即备份")}
            </Button>
          </div>
          <p className="section-note">
            {webdavDirty
              ? t(
                  "Save WebDAV changes before backing up. Restore overwrites local state and is available only in the danger zone below.",
                  "先保存 WebDAV 修改，再执行备份。恢复会覆盖本地状态，只能在下方危险区执行。",
                )
              : t(
                  "Backups use the saved WebDAV configuration. Restore overwrites local state and is available only in the danger zone below.",
                  "备份使用已保存的 WebDAV 配置；恢复会覆盖本地状态，只能在下方危险区执行。",
                )}
          </p>
        </SettingsSection>

        <SettingsSection
          actions={
            <SectionActions
              dirty={updatesDirty}
              disabled={actionBusy}
              onReset={() => updatesDraft.reset()}
            />
          }
          description={t(
            "Downloads to a staged file and replaces atomically, keeping a .old backup for rollback; restart to activate.",
            "下载到 staged 文件后原子替换，保留 .old 备份并可回滚；需重启生效。",
          )}
          title={t("Automatic updates", "自动更新")}
        >
          <div className="update-summary">
            <Badge tone={updateTone(updateStatus?.state ?? "idle")}>
              {updateStatus?.state ?? "idle"}
            </Badge>
            <span>
              {t("current", "当前")} {updateStatus?.current_version ?? "—"}
              {updateStatus?.available_version
                ? ` · ${t("available", "可用")} ${updateStatus.available_version}`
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
              {t("Check for updates", "检查更新")}
            </Button>
            <Button
              disabled={actionBusy || updatesDirty}
              loading={action === "apply"}
              onClick={() => void applyUpdate()}
              size="sm"
              variant="secondary"
            >
              {t("Download", "下载")}
            </Button>
            <Button
              disabled={actionBusy || !updateStatus?.staged_path}
              loading={action === "install"}
              onClick={() => void installUpdate()}
              size="sm"
              variant="secondary"
            >
              {t("Install", "安装")}
            </Button>
          </div>
          {updatesDirty && (
            <p className="section-note">
              {t(
                "Save update settings before checking or downloading a new version.",
                "先保存更新设置，再检查或下载新版本。",
              )}
            </p>
          )}
          {updateStatus?.notes && (
            <p className="section-note update-notes">{updateStatus.notes}</p>
          )}
          <div className="section-divider" />
          <fieldset className="settings-fieldset" disabled={settingsLocked}>
            <div className="form-grid three">
            <Toggle
              checked={updatesDraft.value.enabled}
              label={t("Enable update checks", "启用更新检查")}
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
              label={t("Check automatically", "自动检查")}
              onChange={(checked) =>
                updatesDraft.update((current) => ({ ...current, auto_check: checked }))
              }
            />
            <Toggle
              checked={updatesDraft.value.auto_install}
              label={t("Install automatically after download", "下载后自动安装")}
              onChange={(checked) =>
                updatesDraft.update((current) => ({
                  ...current,
                  auto_install: checked,
                }))
              }
            />
            <Toggle
              checked={updatesDraft.value.auto_restart}
              label={t(
                "Restart the user service after installation",
                "安装后重启 user service",
              )}
              onChange={(checked) =>
                updatesDraft.update((current) => ({
                  ...current,
                  auto_restart: checked,
                }))
              }
            />
            <Field
              className="span-full"
              hint={t(
                "Ed25519 public key in hex; when non-empty, manifest.signature is required.",
                "Ed25519 公钥 hex；非空时强制校验 manifest.signature。",
              )}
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
        </SettingsSection>

        <SettingsSection
          actions={
            <Button
              disabled={notifications === "granted" || notifications === "unsupported"}
              onClick={() => void enableNotifications()}
              size="sm"
              variant="secondary"
            >
              {notifications === "granted"
                ? t("Authorized", "已授权")
                : t("Request permission", "请求授权")}
            </Button>
          }
          description={t(
            "Sent by the WebUI through the browser Notification API; only updates, core failures and config apply failures are notified.",
            "由 WebUI 使用浏览器 Notification API 发送；只通知更新、核心失败和配置应用失败。",
          )}
          title={t("Desktop notifications", "桌面通知")}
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
              <dt>{t("Details", "说明")}</dt>
              <dd>
                {notifications === "denied"
                  ? t(
                      "The browser denied notifications; restore permission in site settings.",
                      "浏览器已拒绝通知；需要在站点权限中手动恢复。",
                    )
                  : notifications === "unsupported"
                    ? t(
                        "This WebView does not support the Notification API.",
                        "当前 WebView 不支持 Notification API。",
                      )
                    : t(
                        "After permission is granted, daemon events trigger desktop notifications.",
                        "授权后，daemon 事件会触发桌面通知。",
                      )}
              </dd>
            </div>
          </dl>
        </SettingsSection>
      </SettingsGroup>

      <SettingsGroup
        description={t(
          "Core lifecycle, local paths, helper capabilities and recent daemon events for troubleshooting.",
          "用于排查问题的核心生命周期、本地路径、helper 能力与最近 daemon 事件。",
        )}
        icon="terminal"
        title={t("Diagnostics", "诊断")}
      >
        <SettingsSection
          actions={
            <div className="button-row">
              <Button
                disabled={actionBusy || status.core.state === "running"}
                icon={<Icon name="activity" size={15} />}
                onClick={() => void onCore("start")}
                size="sm"
                variant="secondary"
              >
                {t("Start", "启动")}
              </Button>
              <Button
                disabled={actionBusy || status.core.state !== "running"}
                icon={<Icon name="refresh" size={15} />}
                onClick={() => void onCore("reload")}
                size="sm"
                variant="secondary"
              >
                {t("Reload config", "重载配置")}
              </Button>
              <Button
                disabled={actionBusy || status.core.state === "stopped"}
                icon={<Icon name="x" size={15} />}
                onClick={() => void onCore("stop")}
                size="sm"
                variant="danger"
              >
                {t("Stop", "停止")}
              </Button>
            </div>
          }
          description={t(
            "The fake core validates lifecycle behavior without mihomo.",
            "fake core 用于无 mihomo 环境的生命周期验证。",
          )}
          title={t("Core lifecycle", "核心生命周期")}
        >
          <div className="diagnostics-summary">
            <Badge tone={coreTone(status.core.state)}>
              {status.core.state}
            </Badge>
            <span>
              {status.core.kind}
              {status.core.pid ? ` · pid ${status.core.pid}` : ""}
              {status.core.version ? ` · ${status.core.version}` : ""}
              {status.core.managed ? ` · ${status.core.channel}` : " · external"}
            </span>
            <span className="muted">
              {status.core.message || t("No core message", "无核心消息")}
            </span>
          </div>
        </SettingsSection>

        <SettingsSection
          description={t(
            "Resolved daemon paths and core binary used by this instance.",
            "当前实例解析出的 daemon 路径与核心 binary。",
          )}
          title={t("Paths", "路径")}
        >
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
        </SettingsSection>

        <SettingsSection
          description={t(
            "Privileged operations use a fixed request enum over a Unix socket; the daemon never runs as root.",
            "特权操作通过固定枚举与 Unix socket 下发；daemon 不以 root 运行。",
          )}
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
                {helper?.system_proxy_supported
                  ? "supported"
                  : "not verified"}
              </dd>
            </div>
            <div>
              <dt>message</dt>
              <dd>{helper?.message ?? "—"}</dd>
            </div>
          </dl>
        </SettingsSection>

        <SettingsSection
          description={t(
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
        </SettingsSection>
      </SettingsGroup>

      <SettingsGroup
        description={t(
          "These operations overwrite configuration or replace binaries and require confirmation.",
          "这些操作会覆盖配置或替换二进制，执行前会再次确认。",
        )}
        icon="alert"
        title={t("Danger zone", "危险区")}
        tone="danger"
      >
        <div className="danger-list">
          <div className="danger-row">
            <div className="danger-copy">
              <strong>{t("Restore from WebDAV", "从 WebDAV 恢复")}</strong>
              <span>
                {t(
                  "Overwrites current config and profiles; a dry run is available first.",
                  "覆盖当前配置与 profile；可先执行预检。",
                )}
              </span>
            </div>
            <div className="button-row">
              <Button
                disabled={actionBusy}
                loading={action === "restore-dry"}
                onClick={() => void restoreDryRun()}
                size="sm"
                variant="secondary"
              >
                {t("Restore dry run", "恢复预检")}
              </Button>
              <Button
                disabled={actionBusy}
                icon={<Icon name="upload" size={14} />}
                onClick={() => setConfirmAction("restore")}
                size="sm"
                variant="danger"
              >
                {t("Restore", "恢复")}
              </Button>
            </div>
          </div>
          <div className="danger-row">
            <div className="danger-copy">
              <strong>{t("Roll back update", "回滚更新")}</strong>
              <span>
                {updateStatus?.backup_path
                  ? t(
                      "Restore the previously installed backup binary; it takes effect after restart.",
                      "恢复上一次安装的备份二进制，重启后生效。",
                    )
                  : t(
                      "No backup binary is available.",
                      "当前没有可用的备份二进制。",
                    )}
              </span>
            </div>
            <Button
              disabled={actionBusy || !updateStatus?.backup_path}
              icon={<Icon name="refresh" size={14} />}
              onClick={() => setConfirmAction("rollback")}
              size="sm"
              variant="danger"
            >
              {t("Roll back", "回滚")}
            </Button>
          </div>
        </div>
      </SettingsGroup>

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
