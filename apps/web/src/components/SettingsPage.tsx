import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "../api/client";
import {
  notificationSupport,
  requestNotifications,
  type NotificationSupport,
} from "../notifications";
import type {
  AppConfig,
  CoreConfig,
  HelperStatus,
  NetworkConfig,
  SystemProxyConfig,
  TunConfig,
  UpdateConfig,
  UpdateStatus,
  WebConfig,
  WebDavConfig,
} from "../api/types";
import { Badge, Card, Field, Toggle } from "./ui";

function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error ? error.message : "操作失败";
}

function updateTone(state: string): "neutral" | "green" | "blue" | "yellow" | "red" {
  if (state === "up_to_date") return "green";
  if (state === "available" || state === "ready") return "blue";
  if (state === "checking" || state === "downloading") return "yellow";
  if (state === "failed") return "red";
  return "neutral";
}

export function SettingsPage({
  config,
  helper,
  updateStatus,
  onRefresh,
  onError,
  onNotice,
}: {
  config: AppConfig;
  helper: HelperStatus | null;
  updateStatus: UpdateStatus | null;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
}) {
  const [core, setCore] = useState<CoreConfig>(config.core);
  const [network, setNetwork] = useState<NetworkConfig>(config.network);
  const [tun, setTun] = useState<TunConfig>(config.tun);
  const [proxy, setProxy] = useState<SystemProxyConfig>(config.system_proxy);
  const [web, setWeb] = useState<WebConfig>(config.web);
  const [webdav, setWebdav] = useState<WebDavConfig>(config.webdav);
  const [updates, setUpdates] = useState<UpdateConfig>(config.updates);
  const [saving, setSaving] = useState<string | null>(null);
  const [notifications, setNotifications] =
    useState<NotificationSupport>(notificationSupport());
  const configKey = JSON.stringify({
    core: config.core,
    network: config.network,
    tun: config.tun,
    system_proxy: config.system_proxy,
    web: config.web,
    webdav: config.webdav,
    updates: config.updates,
  });
  const lastConfigKey = useRef("");

  useEffect(() => {
    if (lastConfigKey.current === configKey) return;
    lastConfigKey.current = configKey;
    setCore(config.core);
    setNetwork(config.network);
    setTun(config.tun);
    setProxy(config.system_proxy);
    setWeb(config.web);
    setWebdav(config.webdav);
    setUpdates(config.updates);
  }, [config, configKey]);

  async function saveConfig(key: string, next: AppConfig) {
    setSaving(key);
    try {
      const result = await api.updateConfig(next);
      await onRefresh();
      const applied = result.applied.length
        ? `；已应用 ${result.applied.join(", ")}`
        : "";
      const restart = result.restart_required.length
        ? `；需重启 daemon：${result.restart_required.join(", ")}`
        : "";
      onNotice(`配置已保存${applied}${restart}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function saveCore() {
    await saveConfig("core", { ...config, core, network });
  }

  async function saveTun() {
    setSaving("tun");
    try {
      await api.updateTun(tun.enabled, tun);
      await onRefresh();
      onNotice("TUN 配置已保存");
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function saveProxy() {
    setSaving("proxy");
    try {
      await api.updateSystemProxy(proxy.enabled, proxy);
      await onRefresh();
      onNotice("系统代理配置已保存");
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function saveWebdav() {
    setSaving("webdav");
    try {
      await api.updateWebdav(webdav);
      await onRefresh();
      onNotice("WebDAV 配置已保存");
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function saveWeb() {
    await saveConfig("web", { ...config, web });
  }

  async function saveUpdates() {
    await saveConfig("updates", { ...config, updates });
  }

  async function backup(dryRun: boolean) {
    setSaving("backup");
    try {
      const result = await api.webdavBackup(dryRun);
      onNotice(`${dryRun ? "备份预检" : "备份"}完成：${JSON.stringify(result)}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function restore(dryRun: boolean) {
    if (!dryRun && !window.confirm("从 WebDAV 恢复会覆盖当前配置和 profile，继续？")) return;
    setSaving("restore");
    try {
      const result = await api.webdavRestore(dryRun);
      await onRefresh();
      onNotice(`${dryRun ? "恢复预检" : "恢复"}完成：${JSON.stringify(result)}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function checkUpdate() {
    setSaving("check-update");
    try {
      const result = await api.checkUpdate();
      await onRefresh();
      onNotice(`更新检查：${result.state}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function applyUpdate() {
    setSaving("apply-update");
    try {
      const result = await api.applyUpdate();
      await onRefresh();
      onNotice(`更新状态：${result.state}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function installUpdate() {
    setSaving("install-update");
    try {
      const result = await api.installUpdate();
      await onRefresh();
      onNotice(
        result.restart_required ? "更新已安装，重启后生效" : `更新状态：${result.state}`,
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function rollbackUpdate() {
    if (!window.confirm("恢复上一次安装的备份文件？重启后生效。")) return;
    setSaving("rollback-update");
    try {
      const result = await api.rollbackUpdate();
      await onRefresh();
      onNotice(result.restart_required ? "已回滚，重启后生效" : `更新状态：${result.state}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(null);
    }
  }

  async function enableNotifications() {
    setNotifications(await requestNotifications());
  }

  const bypassText = proxy.bypass.join(", ");

  return (
    <div className="page-stack">
      <div className="hero">
        <div>
          <span className="eyebrow">SETTINGS</span>
          <h1>运行设置</h1>
          <p className="muted">
            配置写入 daemon；秘密字段显示为脱敏值，未修改时保存会保留原值。
          </p>
        </div>
      </div>

      <Card
        title="Core 与网络"
        subtitle="内核进程、控制 API 与 mihomo 入口端口。"
        actions={
          <button
            className="btn btn-primary btn-small"
            disabled={saving === "core"}
            onClick={() => void saveCore()}
          >
            {saving === "core" ? "保存中…" : "保存"}
          </button>
        }
      >
        <div className="form-grid three">
          <Field label="Core kind">
            <select
              className="input"
              value={core.kind}
              onChange={(event) =>
                setCore({ ...core, kind: event.target.value as CoreConfig["kind"] })
              }
            >
              <option value="mihomo">mihomo</option>
              <option value="fake">fake</option>
            </select>
          </Field>
          <Field label="Binary">
            <input
              className="input mono"
              value={core.binary}
              onChange={(event) => setCore({ ...core, binary: event.target.value })}
            />
          </Field>
          <Field label="API host">
            <input
              className="input mono"
              value={core.api_host}
              onChange={(event) => setCore({ ...core, api_host: event.target.value })}
            />
          </Field>
          <Field label="API port">
            <input
              className="input mono"
              type="number"
              value={core.api_port}
              onChange={(event) => setCore({ ...core, api_port: Number(event.target.value) })}
            />
          </Field>
          <Field label="Mixed port">
            <input
              className="input mono"
              type="number"
              value={network.mixed_port}
              onChange={(event) =>
                setNetwork({ ...network, mixed_port: Number(event.target.value) })
              }
            />
          </Field>
          <Field label="Mode">
            <select
              className="input"
              value={network.mode}
              onChange={(event) => setNetwork({ ...network, mode: event.target.value })}
            >
              <option value="rule">rule</option>
              <option value="global">global</option>
              <option value="direct">direct</option>
            </select>
          </Field>
          <Field label="Log level">
            <select
              className="input"
              value={network.log_level}
              onChange={(event) => setNetwork({ ...network, log_level: event.target.value })}
            >
              <option value="silent">silent</option>
              <option value="error">error</option>
              <option value="warning">warning</option>
              <option value="info">info</option>
              <option value="debug">debug</option>
            </select>
          </Field>
          <Toggle
            checked={core.auto_start}
            onChange={(checked) => setCore({ ...core, auto_start: checked })}
            label="daemon 启动时自动启动 core"
          />
          <Toggle
            checked={core.auto_restart}
            onChange={(checked) => setCore({ ...core, auto_restart: checked })}
            label="core 异常退出后自动重启"
          />
          <Toggle
            checked={core.auto_close_connection}
            onChange={(checked) => setCore({ ...core, auto_close_connection: checked })}
            label="切换节点后关闭旧连接"
          />
          <Toggle
            checked={core.auto_switch_selector_group}
            onChange={(checked) =>
              setCore({ ...core, auto_switch_selector_group: checked })
            }
            label="父 Selector 自动跟随"
          />
          <Toggle
            checked={core.validate_config}
            onChange={(checked) => setCore({ ...core, validate_config: checked })}
            label="重载前执行 mihomo -t"
          />
          <Toggle
            checked={network.allow_lan}
            onChange={(checked) => setNetwork({ ...network, allow_lan: checked })}
            label="允许局域网连接"
          />
        </div>
      </Card>

      <Card
        title="WebUI"
        subtitle="bind/port 修改需要重启 daemon；token 与 allowed origins 立即生效。"
        actions={
          <button
            className="btn btn-primary btn-small"
            disabled={saving === "web"}
            onClick={() => void saveWeb()}
          >
            {saving === "web" ? "保存中…" : "保存"}
          </button>
        }
      >
        <div className="form-grid three">
          <Field label="Bind">
            <input
              className="input mono"
              value={web.bind}
              onChange={(event) => setWeb({ ...web, bind: event.target.value })}
            />
          </Field>
          <Field label="Port">
            <input
              className="input mono"
              type="number"
              value={web.port}
              onChange={(event) => setWeb({ ...web, port: Number(event.target.value) })}
            />
          </Field>
          <Toggle
            checked={web.enabled}
            onChange={(checked) => setWeb({ ...web, enabled: checked })}
            label="启用 HTTP 控制面"
          />
          <Field label="Token" hint="***redacted*** 表示保留已保存 token。">
            <input
              className="input mono"
              type="password"
              value={web.token}
              onChange={(event) => setWeb({ ...web, token: event.target.value })}
            />
          </Field>
          <Field
            label="Allowed origins"
            hint="逗号分隔；用于浏览器 Origin allowlist。"
          >
            <input
              className="input mono"
              value={web.allowed_origins.join(", ")}
              onChange={(event) =>
                setWeb({
                  ...web,
                  allowed_origins: event.target.value
                    .split(",")
                    .map((item) => item.trim())
                    .filter(Boolean),
                })
              }
            />
          </Field>
        </div>
      </Card>

      <div className="two-column">
        <Card
          title="TUN"
          subtitle="mihomo 创建设备与路由，helper 校验内核状态；mihomo 需要 CAP_NET_ADMIN。"
          actions={
            <button
              className="btn btn-primary btn-small"
              disabled={saving === "tun"}
              onClick={() => void saveTun()}
            >
              {saving === "tun" ? "保存中…" : "保存"}
            </button>
          }
        >
          <div className="toggle-row">
            <Toggle
              checked={tun.enabled}
              onChange={(checked) => setTun({ ...tun, enabled: checked })}
              label="启用 TUN"
            />
            <Badge tone={helper?.tun_supported ? "green" : "yellow"}>
              {helper?.tun_supported ? "helper ready" : "helper not verified"}
            </Badge>
          </div>
          <div className="form-grid">
            <Field label="Stack">
              <select
                className="input"
                value={tun.stack}
                onChange={(event) => setTun({ ...tun, stack: event.target.value })}
              >
                <option value="system">system</option>
                <option value="gvisor">gvisor</option>
                <option value="mixed">mixed</option>
              </select>
            </Field>
            <Field label="Device">
              <input
                className="input mono"
                value={tun.device}
                onChange={(event) => setTun({ ...tun, device: event.target.value })}
              />
            </Field>
            <Field label="MTU" hint="0 表示使用内核默认值。">
              <input
                className="input mono"
                type="number"
                value={tun.mtu}
                onChange={(event) => setTun({ ...tun, mtu: Number(event.target.value) })}
              />
            </Field>
            <Toggle
              checked={tun.auto_route}
              onChange={(checked) => setTun({ ...tun, auto_route: checked })}
              label="自动路由"
            />
            <Toggle
              checked={tun.strict_route}
              onChange={(checked) => setTun({ ...tun, strict_route: checked })}
              label="严格路由"
            />
            <Toggle
              checked={tun.dns_hijack}
              onChange={(checked) => setTun({ ...tun, dns_hijack: checked })}
              label="DNS hijack"
            />
            <Toggle
              checked={tun.auto_redirect}
              onChange={(checked) => setTun({ ...tun, auto_redirect: checked })}
              label="auto-redirect"
            />
            <Toggle
              checked={tun.auto_detect_interface}
              onChange={(checked) =>
                setTun({ ...tun, auto_detect_interface: checked })
              }
              label="auto-detect-interface"
            />
            <Field
              label="Route exclude address"
              hint="逗号分隔的 CIDR/IP；非法值会被 daemon 拒绝。"
            >
              <input
                className="input mono"
                value={tun.route_exclude_address.join(", ")}
                onChange={(event) =>
                  setTun({
                    ...tun,
                    route_exclude_address: event.target.value
                      .split(",")
                      .map((item) => item.trim())
                      .filter(Boolean),
                  })
                }
                placeholder="192.168.0.0/16, 10.0.0.0/8"
              />
            </Field>
          </div>
        </Card>

        <Card
          title="系统代理"
          subtitle="支持 GNOME 与 KDE；Auto 按当前桌面环境选择后端。"
          actions={
            <button
              className="btn btn-primary btn-small"
              disabled={saving === "proxy"}
              onClick={() => void saveProxy()}
            >
              {saving === "proxy" ? "保存中…" : "保存"}
            </button>
          }
        >
          <div className="toggle-row">
            <Toggle
              checked={proxy.enabled}
              onChange={(checked) => setProxy({ ...proxy, enabled: checked })}
              label="启用系统代理"
            />
            <Badge tone={helper?.system_proxy_supported ? "green" : "yellow"}>
              {helper?.system_proxy_supported ? "helper ready" : "helper not verified"}
            </Badge>
          </div>
          <div className="form-grid">
            <Field label="Backend">
              <select
                className="input"
                value={proxy.backend}
                onChange={(event) =>
                  setProxy({
                    ...proxy,
                    backend: event.target.value as SystemProxyConfig["backend"],
                  })
                }
              >
                <option value="auto">auto</option>
                <option value="gnome">gnome</option>
                <option value="kde">kde</option>
              </select>
            </Field>
            <Field label="Mode">
              <select
                className="input"
                value={proxy.mode}
                onChange={(event) =>
                  setProxy({ ...proxy, mode: event.target.value as SystemProxyConfig["mode"] })
                }
              >
                <option value="manual">manual</option>
                <option value="auto">auto</option>
              </select>
            </Field>
            <Field label="HTTP proxy">
              <input
                className="input mono"
                value={proxy.http_proxy}
                onChange={(event) => setProxy({ ...proxy, http_proxy: event.target.value })}
              />
            </Field>
            <Field label="HTTPS proxy">
              <input
                className="input mono"
                value={proxy.https_proxy}
                onChange={(event) => setProxy({ ...proxy, https_proxy: event.target.value })}
              />
            </Field>
            <Field label="Bypass" hint="逗号分隔的主机/域名列表。">
              <input
                className="input mono"
                value={bypassText}
                onChange={(event) =>
                  setProxy({
                    ...proxy,
                    bypass: event.target.value
                      .split(",")
                      .map((item) => item.trim())
                      .filter(Boolean),
                  })
                }
              />
            </Field>
            <Toggle
              checked={proxy.guard_enabled}
              onChange={(checked) => setProxy({ ...proxy, guard_enabled: checked })}
              label="周期重放系统代理"
            />
            <Toggle
              checked={proxy.use_default_bypass}
              onChange={(checked) =>
                setProxy({ ...proxy, use_default_bypass: checked })
              }
              label="追加默认绕过（localhost / 127.0.0.1 / ::1）"
            />
            <Field label="Guard interval" hint="最小 10 秒，默认 30 秒。">
              <input
                className="input mono"
                type="number"
                value={proxy.guard_interval_secs}
                onChange={(event) =>
                  setProxy({ ...proxy, guard_interval_secs: Number(event.target.value) })
                }
              />
            </Field>
            <Field
              label="PAC script"
              hint="mode=auto 时由 daemon loopback 提供；%mixed-port% 会替换为当前端口。"
            >
              <textarea
                className="input mono textarea"
                rows={5}
                value={proxy.pac_content}
                onChange={(event) => setProxy({ ...proxy, pac_content: event.target.value })}
              />
            </Field>
          </div>
        </Card>
      </div>

      <Card
        title="WebDAV"
        subtitle="JSON bundle 备份包含配置与 profile；恢复会覆盖本地状态。"
        actions={
          <div className="button-row">
            <button
              className="btn btn-small"
              disabled={saving === "backup"}
              onClick={() => void backup(true)}
            >
              备份预检
            </button>
            <button
              className="btn btn-small"
              disabled={saving === "backup"}
              onClick={() => void backup(false)}
            >
              备份
            </button>
            <button
              className="btn btn-small"
              disabled={saving === "restore"}
              onClick={() => void restore(true)}
            >
              恢复预检
            </button>
            <button
              className="btn btn-small btn-danger"
              disabled={saving === "restore"}
              onClick={() => void restore(false)}
            >
              恢复
            </button>
            <button
              className="btn btn-primary btn-small"
              disabled={saving === "webdav"}
              onClick={() => void saveWebdav()}
            >
              {saving === "webdav" ? "保存中…" : "保存"}
            </button>
          </div>
        }
      >
        <div className="form-grid three">
          <Toggle
            checked={webdav.enabled}
            onChange={(checked) => setWebdav({ ...webdav, enabled: checked })}
            label="启用 WebDAV"
          />
          <Field label="URL">
            <input
              className="input mono"
              value={webdav.url}
              onChange={(event) => setWebdav({ ...webdav, url: event.target.value })}
              placeholder="https://dav.example/remote.php/dav/files/user"
            />
          </Field>
          <Field label="Remote dir">
            <input
              className="input mono"
              value={webdav.remote_dir}
              onChange={(event) => setWebdav({ ...webdav, remote_dir: event.target.value })}
            />
          </Field>
          <Field label="Username">
            <input
              className="input"
              value={webdav.username}
              onChange={(event) => setWebdav({ ...webdav, username: event.target.value })}
            />
          </Field>
          <Field label="Password" hint="显示 ***redacted*** 表示保留已保存密码。">
            <input
              className="input"
              type="password"
              value={webdav.password}
              onChange={(event) => setWebdav({ ...webdav, password: event.target.value })}
            />
          </Field>
          <Field
            label="Backup passphrase"
            hint="必填；WebDAV 备份使用 PBKDF2 + CHACHA20_POLY1305 加密。"
          >
            <input
              className="input"
              type="password"
              value={webdav.backup_passphrase}
              onChange={(event) =>
                setWebdav({ ...webdav, backup_passphrase: event.target.value })
              }
            />
          </Field>
          <Toggle
            checked={webdav.auto_backup}
            onChange={(checked) => setWebdav({ ...webdav, auto_backup: checked })}
            label="自动备份"
          />
          <Toggle
            checked={webdav.auto_backup_on_change}
            onChange={(checked) =>
              setWebdav({ ...webdav, auto_backup_on_change: checked })
            }
            label="配置变更时备份"
          />
          <Field label="Backup interval" hint="小时；仅自动备份启用时生效。">
            <input
              className="input mono"
              type="number"
              value={webdav.auto_backup_interval_hours}
              onChange={(event) =>
                setWebdav({
                  ...webdav,
                  auto_backup_interval_hours: Number(event.target.value),
                })
              }
            />
          </Field>
          <Field label="Keep snapshots" hint="本地保留最近 N 份，默认 20。">
            <input
              className="input mono"
              type="number"
              value={webdav.auto_backup_keep}
              onChange={(event) =>
                setWebdav({ ...webdav, auto_backup_keep: Number(event.target.value) })
              }
            />
          </Field>
        </div>
      </Card>

      <Card
        title="自动更新"
        subtitle="下载到 staged 文件后原子替换，保留 .old 备份并可回滚；需重启生效。"
        actions={
          <div className="button-row">
            <button
              className="btn btn-small"
              disabled={saving === "check-update"}
              onClick={() => void checkUpdate()}
            >
              检查更新
            </button>
            <button
              className="btn btn-small"
              disabled={saving === "apply-update"}
              onClick={() => void applyUpdate()}
            >
              下载
            </button>
            <button
              className="btn btn-small"
              disabled={saving === "install-update" || !updateStatus?.staged_path}
              onClick={() => void installUpdate()}
            >
              安装
            </button>
            <button
              className="btn btn-small btn-danger"
              disabled={saving === "rollback-update" || !updateStatus?.backup_path}
              onClick={() => void rollbackUpdate()}
            >
              回滚
            </button>
            <button
              className="btn btn-primary btn-small"
              disabled={saving === "updates"}
              onClick={() => void saveUpdates()}
            >
              {saving === "updates" ? "保存中…" : "保存"}
            </button>
          </div>
        }
      >
        <div className="update-status">
          <Badge tone={updateTone(updateStatus?.state ?? "idle")}>
            {updateStatus?.state ?? "idle"}
          </Badge>
          <span className="muted">
            current {updateStatus?.current_version ?? "—"}
            {updateStatus?.available_version
              ? ` · available ${updateStatus.available_version}`
              : ""}
          </span>
          {updateStatus?.error && <span className="error-text">{updateStatus.error}</span>}
        </div>
        <div className="form-grid three">
          <Toggle
            checked={updates.enabled}
            onChange={(checked) => setUpdates({ ...updates, enabled: checked })}
            label="启用更新检查"
          />
          <Field label="Channel">
            <select
              className="input"
              value={updates.channel}
              onChange={(event) => setUpdates({ ...updates, channel: event.target.value })}
            >
              <option value="stable">stable</option>
              <option value="beta">beta</option>
            </select>
          </Field>
          <Field label="Manifest URL">
            <input
              className="input mono"
              value={updates.manifest_url}
              onChange={(event) => setUpdates({ ...updates, manifest_url: event.target.value })}
            />
          </Field>
          <Toggle
            checked={updates.auto_check}
            onChange={(checked) => setUpdates({ ...updates, auto_check: checked })}
            label="自动检查"
          />
          <Toggle
            checked={updates.auto_install}
            onChange={(checked) => setUpdates({ ...updates, auto_install: checked })}
            label="下载后自动安装"
          />
          <Toggle
            checked={updates.auto_restart}
            onChange={(checked) => setUpdates({ ...updates, auto_restart: checked })}
            label="安装后重启 user service"
          />
          <Field
            label="Manifest public key"
            hint="Ed25519 公钥 hex；非空时强制校验 manifest.signature。"
          >
            <input
              className="input mono"
              value={updates.public_key}
              onChange={(event) => setUpdates({ ...updates, public_key: event.target.value })}
            />
          </Field>
          {updateStatus?.notes && (
            <Field label="Notes">
              <span className="muted">{updateStatus.notes}</span>
            </Field>
          )}
        </div>
      </Card>

      <Card
        title="桌面通知"
        subtitle="由 WebUI 使用浏览器 Notification API 发送；只通知更新、核心失败和配置应用失败。"
        actions={
          <button
            className="btn btn-small"
            disabled={notifications === "granted" || notifications === "unsupported"}
            onClick={() => void enableNotifications()}
          >
            {notifications === "granted" ? "已授权" : "请求授权"}
          </button>
        }
      >
        <dl className="kv">
          <div>
            <dt>permission</dt>
            <dd>
              <Badge
                tone={
                  notifications === "granted"
                    ? "green"
                    : notifications === "denied"
                      ? "red"
                      : "yellow"
                }
              >
                {notifications}
              </Badge>
            </dd>
          </div>
          <div>
            <dt>说明</dt>
            <dd className="muted">
              {notifications === "denied"
                ? "浏览器已拒绝通知；需要在站点权限中手动恢复。"
                : notifications === "unsupported"
                  ? "当前 WebView 不支持 Notification API。"
                  : "授权后，daemon 事件会触发桌面通知。"}
            </dd>
          </div>
        </dl>
      </Card>

      <Card title="Helper" subtitle="特权操作通过固定枚举与 Unix socket 下发。">
        <dl className="kv">
          <div>
            <dt>status</dt>
            <dd>
              <Badge tone={helper?.available ? "green" : "yellow"}>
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
    </div>
  );
}
