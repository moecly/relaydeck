import { useEffect, useState } from "react";
import { api } from "../api/client";
import type {
  AppConfig,
  CoreUpdateStatus,
  DnsConfig,
  GeoConfig,
  GeoStatus,
  TunPermissionStatus,
} from "../api/types";
import { errorMessage } from "../format";
import { useI18n } from "../i18n";
import { Icon } from "./icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  CopyValue,
  Field,
  SettingsSection,
  Toggle,
  copyToClipboard,
} from "./primitives";
import { SelectField } from "./SelectField";

function coreStateTone(state: CoreUpdateStatus["state"]) {
  if (state === "failed") return "danger" as const;
  if (state === "available") return "warning" as const;
  if (state === "up_to_date" || state === "ready") return "success" as const;
  return "neutral" as const;
}

export function CoreManagerCard({
  config,
  onRefresh,
  onNotice,
  embedded = false,
}: {
  config: AppConfig;
  onRefresh: () => Promise<void>;
  onNotice: (message: string) => void;
  embedded?: boolean;
}) {
  const { t } = useI18n();
  const [status, setStatus] = useState<CoreUpdateStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function load() {
    try {
      setStatus(await api.coreUpdateStatus());
      setError(null);
    } catch (nextError) {
      setError(errorMessage(nextError));
    }
  }

  useEffect(() => {
    void load();
  }, []);

  async function check() {
    setBusy("check");
    setError(null);
    try {
      const next = await api.checkCoreUpdate();
      setStatus(next);
      onNotice(
        next.available_version
          ? t(
              "Core version {version} is available.",
              "可用内核版本 {version}。",
              { version: next.available_version },
            )
          : t("Core check complete.", "内核检查完成。"),
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function install(force: boolean) {
    setBusy(force ? "reinstall" : "install");
    setError(null);
    try {
      const next = await api.installCore({ version: null, force });
      setStatus(next);
      await onRefresh();
      onNotice(
        t("Core installed: {version}", "内核已安装：{version}", {
          version: next.current_version ?? t("unknown", "未知"),
        }),
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function rollback() {
    setBusy("rollback");
    setError(null);
    try {
      const next = await api.rollbackCore({ version: null });
      setStatus(next);
      await onRefresh();
      onNotice(
        t("Core rolled back: {version}", "内核已回滚：{version}", {
          version: next.current_version ?? t("unknown", "未知"),
        }),
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  const hasRollback = (status?.versions.length ?? 0) > 1;
  const systemdManaged = status?.source === "systemd";
  const bundled = status?.source === "bundled";
  const title = t("Managed core", "托管内核");
  const description = t(
    "Packages include a static mihomo fallback; managed updates download and verify newer versions at runtime. Default channel: stable.",
    "安装包内置静态 mihomo 作为兜底；托管更新会在运行时下载并校验新版本。默认 stable。",
  );
  const actions = (
    <div className="button-row">
      <Badge tone={coreStateTone(status?.state ?? "idle")}>
        {status?.state ?? "idle"}
      </Badge>
      <Button
        disabled={busy !== null || systemdManaged}
        icon={<Icon name="refresh" size={14} />}
        onClick={() => void check()}
        size="sm"
        variant="secondary"
      >
        {t("Check for updates", "检查更新")}
      </Button>
    </div>
  );
  const content = (
    <>
      {error && (
        <Banner
          onDismiss={() => setError(null)}
          title={t("Core operation failed", "内核操作失败")}
          tone="danger"
        >
          {error}
        </Banner>
      )}
      <dl className="kv">
        <div>
          <dt>source</dt>
          <dd>
            <Badge tone={status?.source === "managed" || bundled ? "success" : "neutral"}>
              {status?.source ?? "unknown"}
            </Badge>
          </dd>
        </div>
        <div>
          <dt>{t("current", "当前")}</dt>
          <dd className="mono">
            {status?.current_version ??
              (bundled ? t("bundled", "内置") : t("not installed", "未安装"))}
          </dd>
        </div>
        <div>
          <dt>{t("available", "可用")}</dt>
          <dd className="mono">{status?.available_version ?? "—"}</dd>
        </div>
        <div>
          <dt>binary</dt>
          <dd>
            {status?.binary ? (
              <CopyValue
                label={t("Core binary path", "内核 binary 路径")}
                value={status.binary}
              />
            ) : (
              "—"
            )}
          </dd>
        </div>
        <div>
          <dt>managed</dt>
          <dd>
            {config.core.managed ? t("on", "开") : t("off", "关")} ·{" "}
            {config.core.channel}
          </dd>
        </div>
        <div>
          <dt>{t("last check", "最后检查")}</dt>
          <dd>{status?.last_checked ?? "—"}</dd>
        </div>
      </dl>
      <div className="button-row">
        <Button
          disabled={busy !== null || !config.core.managed || systemdManaged}
          loading={busy === "install"}
          onClick={() => void install(false)}
          size="sm"
          variant="secondary"
        >
          {status?.current_version
            ? t("Install / update", "安装 / 更新")
            : t("Install stable", "安装 stable")}
        </Button>
        <Button
          disabled={busy !== null || !config.core.managed || systemdManaged}
          loading={busy === "reinstall"}
          onClick={() => void install(true)}
          size="sm"
          variant="secondary"
        >
          {t("Force reinstall", "强制重装")}
        </Button>
        <Button
          disabled={busy !== null || !hasRollback || systemdManaged}
          loading={busy === "rollback"}
          onClick={() => void rollback()}
          size="sm"
          variant="secondary"
        >
          {t("Roll back one version", "回滚上一版本")}
        </Button>
      </div>
      {!config.core.managed && (
        <p className="section-note">
          {t(
            "Managed mode is disabled. Enable it in the Core and network section, or use an external binary.",
            "当前关闭了 managed；请在 Core 与网络分区启用托管内核，或使用外部 binary。",
          )}
        </p>
      )}
      {systemdManaged && (
        <p className="section-note">
          {t(
            "The core is managed by a systemd unit. Update it through RelayDeck/NixOS packages; managed install and rollback are unavailable here.",
            "内核由 systemd unit 管理；请通过 RelayDeck/NixOS 包更新，托管安装和回滚在这里不可用。",
          )}
        </p>
      )}
      {status && status.versions.length > 0 && (
        <div className="table-wrap">
          <table className="data-table">
            <caption className="sr-only">
              {t("Installed core versions", "已安装内核版本")}
            </caption>
            <thead>
              <tr>
                <th scope="col">{t("Version", "版本")}</th>
                <th className="num" scope="col">
                  {t("Size", "大小")}
                </th>
                <th scope="col">{t("Status", "状态")}</th>
                <th scope="col">{t("Path", "路径")}</th>
              </tr>
            </thead>
            <tbody>
              {status.versions.map((version) => (
                <tr key={version.version}>
                  <td className="mono">{version.version}</td>
                  <td className="mono num">{formatSize(version.size)}</td>
                  <td>
                    <Badge tone={version.active ? "success" : "neutral"}>
                      {version.active ? t("active", "当前") : t("installed", "已安装")}
                    </Badge>
                  </td>
                  <td>
                    <CopyValue
                      label={t("Installed core path", "已安装内核路径")}
                      value={version.path}
                    />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );

  if (embedded) {
    return (
      <SettingsSection actions={actions} description={description} title={title}>
        {content}
      </SettingsSection>
    );
  }

  return (
    <Card actions={actions} icon="download" subtitle={description} title={title}>
      {content}
    </Card>
  );
}

export function TunPermissionCard({
  onError,
  onNotice,
  embedded = false,
}: {
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  embedded?: boolean;
}) {
  const { t } = useI18n();
  const [status, setStatus] = useState<TunPermissionStatus | null>(null);
  const [busy, setBusy] = useState(false);

  async function load() {
    setBusy(true);
    try {
      setStatus(await api.tunPermission());
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    void load();
  }, []);

  async function copy() {
    if (!status?.command) return;
    const copied = await copyToClipboard(status.command);
    if (copied) {
      onNotice(t("Authorization command copied.", "授权命令已复制。"));
    } else {
      onError(t("Copy command failed.", "复制命令失败。"));
    }
  }

  const ready =
    status?.root || (status?.cap_net_admin && status?.cap_net_raw);
  const title = t("TUN on-demand authorization", "TUN 按需授权");
  const description = t(
    "The daemon never elevates privileges; it only shows the fixed setcap command for the user to run.",
    "daemon 不自动提权；只展示固定 setcap 命令，由用户确认执行。",
  );
  const actions = (
    <Button
      disabled={busy}
      icon={<Icon name="refresh" size={14} />}
      loading={busy}
      onClick={() => void load()}
      size="sm"
      variant="secondary"
    >
      {t("Check again", "重新检测")}
    </Button>
  );
  const content = (
    <>
      <div className="section-toggle-head">
        <Badge tone={ready ? "success" : "warning"}>
          {ready
            ? t("capability ready", "能力已就绪")
            : t("authorization required", "需要授权")}
        </Badge>
        <span className="muted">
          {status?.message ?? t("Checking…", "检测中…")}
        </span>
      </div>
      <dl className="kv">
        <div>
          <dt>binary</dt>
          <dd>
            {status?.binary ? (
              <CopyValue
                label={t("Core binary path", "内核 binary 路径")}
                value={status.binary}
              />
            ) : (
              t("not installed", "未安装")
            )}
          </dd>
        </div>
        <div>
          <dt>CAP_NET_ADMIN</dt>
          <dd>{status?.cap_net_admin ? "yes" : "no"}</dd>
        </div>
        <div>
          <dt>CAP_NET_RAW</dt>
          <dd>{status?.cap_net_raw ? "yes" : "no"}</dd>
        </div>
        <div>
          <dt>root</dt>
          <dd>{status?.root ? "yes" : "no"}</dd>
        </div>
      </dl>
      {status?.command && (
        <>
          <pre className="mono command-block">{status.command}</pre>
          <div className="button-row">
            <Button onClick={() => void copy()} size="sm" variant="secondary">
              {t("Copy command", "复制命令")}
            </Button>
          </div>
          <p className="section-note">
            {t(
              "Run it in a terminal, then select Check again. Authorization applies to the current mihomo binary and must be repeated after a core upgrade.",
              "在终端执行后点击“重新检测”。授权只作用于当前 mihomo 二进制；升级内核后需要重新执行。",
            )}
          </p>
        </>
      )}
    </>
  );

  if (embedded) {
    return (
      <SettingsSection actions={actions} description={description} title={title}>
        {content}
      </SettingsSection>
    );
  }

  return (
    <Card actions={actions} icon="shield" subtitle={description} title={title}>
      {content}
    </Card>
  );
}

function StringListEditor({
  values,
  onChange,
  placeholder,
  addLabel,
  label,
}: {
  values: string[];
  onChange: (values: string[]) => void;
  placeholder?: string;
  addLabel: string;
  label: string;
}) {
  const { t } = useI18n();
  return (
    <div className="list-editor">
      {values.map((value, index) => (
        <div className="list-editor-row" key={index}>
          <input
            aria-label={`${label} ${index + 1}`}
            className="input mono"
            onChange={(event) =>
              onChange(
                values.map((item, itemIndex) =>
                  itemIndex === index ? event.target.value : item,
                ),
              )
            }
            placeholder={placeholder}
            type="text"
            value={value}
          />
          <Button
            onClick={() => onChange(values.filter((_, itemIndex) => itemIndex !== index))}
            size="sm"
            variant="ghost"
          >
            {t("Delete", "删除")}
          </Button>
        </div>
      ))}
      <Button
        onClick={() => onChange([...values, ""])}
        size="sm"
        variant="secondary"
      >
        {addLabel}
      </Button>
    </div>
  );
}

export function DnsSettingsCard({
  value,
  tunEnabled = false,
  dirty,
  disabled,
  onReset,
  onChange,
  embedded = false,
}: {
  value: DnsConfig;
  tunEnabled?: boolean;
  dirty: boolean;
  disabled: boolean;
  onReset: () => void;
  onChange: (updater: (current: DnsConfig) => DnsConfig) => void;
  embedded?: boolean;
}) {
  const { t } = useI18n();
  const effectiveManaged = value.enabled || tunEnabled;
  const [policyText, setPolicyText] = useState(() =>
    formatPolicy(value.nameserver_policy),
  );

  useEffect(() => {
    setPolicyText(formatPolicy(value.nameserver_policy));
  }, [value.nameserver_policy]);

  function commitPolicy(text: string) {
    setPolicyText(text);
    onChange((current) => ({
      ...current,
      nameserver_policy: parsePolicy(text),
    }));
  }

  const title = "DNS";
  const description = t(
    "When TUN is enabled or DNS management is on, the daemon overrides the profile DNS after Merge/Script. Otherwise the profile DNS is preserved.",
    "TUN 开启或启用接管时，由 daemon 在 Merge/Script 之后覆盖 profile DNS；否则保留 profile 原有 DNS。",
  );
  const actions = (
    <div className="button-row">
      <Badge tone={dirty ? "warning" : "neutral"}>
        {dirty ? t("unsaved", "未保存") : t("saved", "已保存")}
      </Badge>
      <Button disabled={!dirty || disabled} onClick={onReset} size="sm" variant="secondary">
        {t("Reset", "重置")}
      </Button>
    </div>
  );
  const content = (
    <>
      <div className="section-toggle-head">
        <Toggle
          checked={value.enabled}
          label={t("Manage DNS", "接管 DNS")}
          onChange={(checked) =>
            onChange((current) => ({ ...current, enabled: checked }))
          }
        />
        <Badge tone={effectiveManaged ? "success" : "neutral"}>
          {effectiveManaged ? t("managed", "托管") : t("profile", "profile")}
        </Badge>
      </div>
      {tunEnabled && !value.enabled && (
        <p className="section-note">
          {t(
            "TUN is enabled, so DNS is managed automatically to keep fake-IP and node resolution working.",
            "TUN 已开启，DNS 会自动托管，确保 fake-IP 与节点域名解析正常工作。",
          )}
        </p>
      )}
      <fieldset className="settings-fieldset" disabled={disabled}>
        <div className="form-grid three">
          <Field htmlFor="settings-dns-listen" label="Listen">
            <input
              className="input mono"
              id="settings-dns-listen"
              onChange={(event) =>
                onChange((current) => ({ ...current, listen: event.target.value }))
              }
              value={value.listen}
            />
          </Field>
          <Field htmlFor="settings-dns-mode" label="Enhanced mode">
            <SelectField
              id="settings-dns-mode"
              onChange={(next) =>
                onChange((current) => ({ ...current, enhanced_mode: next }))
              }
              options={[
                { value: "fake-ip", label: "fake-ip" },
                { value: "redir-host", label: "redir-host" },
              ]}
              value={value.enhanced_mode}
            />
          </Field>
          <Field htmlFor="settings-dns-range" label="Fake-IP range">
            <input
              className="input mono"
              id="settings-dns-range"
              onChange={(event) =>
                onChange((current) => ({
                  ...current,
                  fake_ip_range: event.target.value,
                }))
              }
              value={value.fake_ip_range}
            />
          </Field>
          <Field htmlFor="settings-dns-range6" label="Fake-IP range6">
            <input
              className="input mono"
              id="settings-dns-range6"
              onChange={(event) =>
                onChange((current) => ({
                  ...current,
                  fake_ip_range6: event.target.value,
                }))
              }
              placeholder="fdfe:dcba:9876::1/64"
              value={value.fake_ip_range6}
            />
          </Field>
          <Field htmlFor="settings-dns-filter-mode" label="Fake-IP filter mode">
            <SelectField
              id="settings-dns-filter-mode"
              onChange={(next) =>
                onChange((current) => ({
                  ...current,
                  fake_ip_filter_mode: next,
                }))
              }
              options={[
                { value: "blacklist", label: "blacklist" },
                { value: "whitelist", label: "whitelist" },
              ]}
              value={value.fake_ip_filter_mode}
            />
          </Field>
          <Toggle
            checked={value.ipv6}
            label="DNS IPv6"
            onChange={(checked) => onChange((current) => ({ ...current, ipv6: checked }))}
          />
          <Toggle
            checked={value.prefer_h3}
            label={t("Prefer H3", "优先 H3")}
            onChange={(checked) =>
              onChange((current) => ({ ...current, prefer_h3: checked }))
            }
          />
          <Toggle
            checked={value.use_hosts}
            label={t("Use hosts", "使用 hosts")}
            onChange={(checked) =>
              onChange((current) => ({ ...current, use_hosts: checked }))
            }
          />
          <Toggle
            checked={value.use_system_hosts}
            label={t("Use system hosts", "使用系统 hosts")}
            onChange={(checked) =>
              onChange((current) => ({ ...current, use_system_hosts: checked }))
            }
          />
          <Toggle
            checked={value.respect_rules}
            label={t("Respect rules", "遵循 rules")}
            onChange={(checked) =>
              onChange((current) => ({ ...current, respect_rules: checked }))
            }
          />
          <Toggle
            checked={value.direct_nameserver_follow_policy}
            label={t(
              "Direct nameserver follows policy",
              "直连 nameserver 遵循策略",
            )}
            onChange={(checked) =>
              onChange((current) => ({
                ...current,
                direct_nameserver_follow_policy: checked,
              }))
            }
          />
        </div>

        <div className="form-grid">
          <Field
            className="span-full"
            hint={t(
              "One server per line; the daemon rejects empty lists.",
              "每行一个服务器；daemon 会拒绝空列表。",
            )}
            label="Nameserver"
          >
            <StringListEditor
              addLabel={t("Add nameserver", "添加 nameserver")}
              label="Nameserver"
              onChange={(values) =>
                onChange((current) => ({ ...current, nameserver: values }))
              }
              placeholder="https://doh.example/dns-query"
              values={value.nameserver}
            />
          </Field>
          <Field className="span-full" label="Default nameserver">
            <StringListEditor
              addLabel={t("Add default nameserver", "添加 default nameserver")}
              label="Default nameserver"
              onChange={(values) =>
                onChange((current) => ({ ...current, default_nameserver: values }))
              }
              placeholder="223.5.5.5"
              values={value.default_nameserver}
            />
          </Field>
          <Field className="span-full" label="Fallback">
            <StringListEditor
              addLabel={t("Add fallback", "添加 fallback")}
              label="Fallback"
              onChange={(values) =>
                onChange((current) => ({ ...current, fallback: values }))
              }
              placeholder="tls://1.1.1.1:853"
              values={value.fallback}
            />
          </Field>
          <Field className="span-full" label="Fake-IP filter">
            <StringListEditor
              addLabel={t("Add filter rule", "添加过滤规则")}
              label="Fake-IP filter"
              onChange={(values) =>
                onChange((current) => ({ ...current, fake_ip_filter: values }))
              }
              placeholder="*.lan"
              values={value.fake_ip_filter}
            />
          </Field>
          <Field className="span-full" label="Proxy server nameserver">
            <StringListEditor
              addLabel={t("Add proxy server DNS", "添加代理服务器 DNS")}
              label="Proxy server nameserver"
              onChange={(values) =>
                onChange((current) => ({
                  ...current,
                  proxy_server_nameserver: values,
                }))
              }
              placeholder="223.5.5.5"
              values={value.proxy_server_nameserver}
            />
          </Field>
          <Field className="span-full" label="Direct nameserver">
            <StringListEditor
              addLabel={t("Add direct nameserver", "添加 direct nameserver")}
              label="Direct nameserver"
              onChange={(values) =>
                onChange((current) => ({
                  ...current,
                  direct_nameserver: values,
                }))
              }
              placeholder="223.5.5.5"
              values={value.direct_nameserver}
            />
          </Field>
        </div>

        <div className="section-divider" />
        <div className="form-grid three">
          <Toggle
            checked={value.fallback_filter.geoip}
            label="fallback-filter geoip"
            onChange={(checked) =>
              onChange((current) => ({
                ...current,
                fallback_filter: { ...current.fallback_filter, geoip: checked },
              }))
            }
          />
          <Field htmlFor="settings-dns-geoip-code" label="GeoIP code">
            <input
              className="input mono"
              id="settings-dns-geoip-code"
              onChange={(event) =>
                onChange((current) => ({
                  ...current,
                  fallback_filter: {
                    ...current.fallback_filter,
                    geoip_code: event.target.value,
                  },
                }))
              }
              value={value.fallback_filter.geoip_code}
            />
          </Field>
        </div>
        <div className="form-grid">
          <Field className="span-full" label="fallback-filter ipcidr">
            <StringListEditor
              addLabel={t("Add CIDR", "添加 CIDR")}
              label="fallback-filter ipcidr"
              onChange={(values) =>
                onChange((current) => ({
                  ...current,
                  fallback_filter: {
                    ...current.fallback_filter,
                    ipcidr: values,
                  },
                }))
              }
              placeholder="240.0.0.0/4"
              values={value.fallback_filter.ipcidr}
            />
          </Field>
          <Field className="span-full" label="fallback-filter domain">
            <StringListEditor
              addLabel={t("Add domain", "添加域名")}
              label="fallback-filter domain"
              onChange={(values) =>
                onChange((current) => ({
                  ...current,
                  fallback_filter: {
                    ...current.fallback_filter,
                    domain: values,
                  },
                }))
              }
              placeholder="+.example.com"
              values={value.fallback_filter.domain}
            />
          </Field>
          <Field
            className="span-full"
            hint={t(
              "One domain=server1,server2 entry per line; the daemon validates on save.",
              "每行 domain=server1,server2；保存时由 daemon 校验。",
            )}
            htmlFor="settings-dns-policy"
            label="Nameserver policy"
          >
            <textarea
              className="input mono textarea"
              id="settings-dns-policy"
              onBlur={(event) => commitPolicy(event.target.value)}
              onChange={(event) => setPolicyText(event.target.value)}
              rows={4}
              value={policyText}
            />
          </Field>
        </div>
      </fieldset>
    </>
  );

  if (embedded) {
    return (
      <SettingsSection actions={actions} description={description} title={title}>
        {content}
      </SettingsSection>
    );
  }

  return (
    <Card actions={actions} icon="server" subtitle={description} title={title}>
      {content}
    </Card>
  );
}

export function GeoSettingsCard({
  value,
  dirty,
  disabled,
  onReset,
  onChange,
  onError,
  onNotice,
  embedded = false,
}: {
  value: GeoConfig;
  dirty: boolean;
  disabled: boolean;
  onReset: () => void;
  onChange: (updater: (current: GeoConfig) => GeoConfig) => void;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  embedded?: boolean;
}) {
  const { t } = useI18n();
  const [status, setStatus] = useState<GeoStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function load() {
    try {
      setStatus(await api.geoStatus());
    } catch (nextError) {
      setError(errorMessage(nextError));
    }
  }

  useEffect(() => {
    void load();
  }, []);

  async function update() {
    setBusy("update");
    setError(null);
    try {
      const result = await api.updateGeo();
      setStatus(result.status);
      onNotice(
        t("Geo updated: {files}", "Geo 已更新：{files}", {
          files: result.updated.join(t(", ", "、")),
        }),
      );
    } catch (nextError) {
      setError(errorMessage(nextError));
      onError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  async function rollback() {
    setBusy("rollback");
    setError(null);
    try {
      setStatus(await api.rollbackGeo());
      onNotice(t("Geo rolled back to the previous data.", "Geo 已回滚到上一份数据。"));
    } catch (nextError) {
      setError(errorMessage(nextError));
      onError(errorMessage(nextError));
    } finally {
      setBusy(null);
    }
  }

  const title = t("Geo data", "Geo 数据");
  const description = t(
    "Geo files are written to the mihomo -d home; missing or empty files are seeded from the package snapshot on core start. When disabled, the profile geodata fields are untouched.",
    "Geo 文件写入 mihomo -d home；启动核心时缺失或空的文件会从安装包内置快照补齐；关闭时不修改 profile 的 geodata 字段。",
  );
  const actions = (
    <div className="button-row">
      <Badge tone={status?.all_present ? "success" : "warning"}>
        {status?.all_present ? t("ready", "就绪") : t("incomplete", "不完整")}
      </Badge>
      <Button
        disabled={!dirty || disabled}
        onClick={onReset}
        size="sm"
        variant="secondary"
      >
        {t("Reset", "重置")}
      </Button>
      <Button disabled={busy !== null} onClick={() => void load()} size="sm" variant="secondary">
        {t("Refresh status", "刷新状态")}
      </Button>
    </div>
  );
  const content = (
    <>
      {error && (
        <Banner
          onDismiss={() => setError(null)}
          title={t("Geo operation failed", "Geo 操作失败")}
          tone="danger"
        >
          {error}
        </Banner>
      )}
      <div className="section-toggle-head">
        <Toggle
          checked={value.enabled}
          label={t("Enable managed Geo", "启用托管 Geo")}
          onChange={(checked) =>
            onChange((current) => ({ ...current, enabled: checked }))
          }
        />
        <Badge tone={status?.enabled ? "success" : "neutral"}>
          {status?.message ?? t("status unknown", "状态未知")}
        </Badge>
      </div>
      <fieldset className="settings-fieldset" disabled={disabled}>
        <div className="form-grid three">
          <Field className="span-full" htmlFor="settings-geo-geoip" label="GeoIP URL">
            <input
              className="input mono"
              id="settings-geo-geoip"
              onChange={(event) =>
                onChange((current) => ({ ...current, geoip_url: event.target.value }))
              }
              value={value.geoip_url}
            />
          </Field>
          <Field className="span-full" htmlFor="settings-geo-geosite" label="GeoSite URL">
            <input
              className="input mono"
              id="settings-geo-geosite"
              onChange={(event) =>
                onChange((current) => ({ ...current, geosite_url: event.target.value }))
              }
              value={value.geosite_url}
            />
          </Field>
          <Field className="span-full" htmlFor="settings-geo-mmdb" label="Country MMDB URL">
            <input
              className="input mono"
              id="settings-geo-mmdb"
              onChange={(event) =>
                onChange((current) => ({ ...current, mmdb_url: event.target.value }))
              }
              value={value.mmdb_url}
            />
          </Field>
          <Field className="span-full" htmlFor="settings-geo-asn" label="ASN MMDB URL">
            <input
              className="input mono"
              id="settings-geo-asn"
              onChange={(event) =>
                onChange((current) => ({ ...current, asn_url: event.target.value }))
              }
              value={value.asn_url}
            />
          </Field>
        </div>
      </fieldset>
      <div className="button-row">
        <Button
          disabled={busy !== null || dirty || !value.enabled}
          loading={busy === "update"}
          onClick={() => void update()}
          size="sm"
          variant="secondary"
        >
          {t("Download and replace", "下载并替换")}
        </Button>
        <Button
          disabled={busy !== null || !status?.files.some((file) => file.backup)}
          loading={busy === "rollback"}
          onClick={() => void rollback()}
          size="sm"
          variant="secondary"
        >
          {t("Roll back Geo", "回滚 Geo")}
        </Button>
      </div>
      {dirty && (
        <p className="section-note">
          {t(
            "Save the Geo settings before downloading data.",
            "先保存 Geo 设置，再下载数据。",
          )}
        </p>
      )}
      {status && status.files.length > 0 && (
        <div className="table-wrap">
          <table className="data-table">
            <caption className="sr-only">
              {t("Geo data files", "Geo 数据文件")}
            </caption>
            <thead>
              <tr>
                <th scope="col">{t("File", "文件")}</th>
                <th scope="col">{t("Status", "状态")}</th>
                <th className="num" scope="col">
                  {t("Size", "大小")}
                </th>
                <th scope="col">{t("Backup", "备份")}</th>
              </tr>
            </thead>
            <tbody>
              {status.files.map((file) => (
                <tr key={file.name}>
                  <td className="mono">{file.name}</td>
                  <td>
                    <Badge tone={file.present ? "success" : "warning"}>
                      {file.present ? t("present", "存在") : t("missing", "缺失")}
                    </Badge>
                  </td>
                  <td className="mono num">{formatSize(file.size)}</td>
                  <td>{file.backup ? t("yes", "是") : t("no", "否")}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );

  if (embedded) {
    return (
      <SettingsSection actions={actions} description={description} title={title}>
        {content}
      </SettingsSection>
    );
  }

  return (
    <Card actions={actions} icon="cloud" subtitle={description} title={title}>
      {content}
    </Card>
  );
}

function formatSize(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

function formatPolicy(policy: Record<string, string[]>) {
  return Object.entries(policy)
    .map(([domain, servers]) => `${domain}=${servers.join(",")}`)
    .join("\n");
}

function parsePolicy(text: string) {
  const policy: Record<string, string[]> = {};
  for (const line of text.split("\n")) {
    const [domain, servers] = line.split("=");
    if (!domain?.trim() || !servers?.trim()) continue;
    const values = servers
      .split(",")
      .map((value) => value.trim())
      .filter(Boolean);
    if (values.length > 0) policy[domain.trim()] = values;
  }
  return policy;
}
