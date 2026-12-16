import { useCallback, useEffect, useState } from "react";
import { api } from "../api/client";
import type { AuthSessionInfo } from "../api/types";
import { errorMessage, formatDate } from "../format";
import { useI18n } from "../i18n";
import { Icon } from "./icons";
import { ConfirmDialog } from "./Modal";
import {
  Badge,
  Banner,
  Button,
  Card,
  CopyValue,
  EmptyState,
  Field,
  PageHeader,
  Spinner,
} from "./primitives";

type Confirmation =
  | { kind: "revoke"; session: AuthSessionInfo }
  | { kind: "others" }
  | null;

export function AccountPage({
  onNotice,
  onError,
  onLogout,
}: {
  onNotice: (message: string) => void;
  onError: (message: string) => void;
  onLogout: () => void;
}) {
  const { t } = useI18n();
  const [sessions, setSessions] = useState<AuthSessionInfo[] | null>(null);
  const [sessionsLoading, setSessionsLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<Confirmation>(null);
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmationPassword, setConfirmationPassword] = useState("");
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [newPasswordError, setNewPasswordError] = useState<string | null>(null);
  const [confirmPasswordError, setConfirmPasswordError] = useState<string | null>(
    null,
  );
  const [passwordBusy, setPasswordBusy] = useState(false);

  const loadSessions = useCallback(async () => {
    setSessionsLoading(true);
    try {
      const result = await api.authSessions();
      setSessions(result.sessions);
      setLoadError(null);
    } catch (error) {
      setLoadError(errorMessage(error));
    } finally {
      setSessionsLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadSessions();
  }, [loadSessions]);

  const current = sessions?.find((session) => session.current) ?? null;

  async function changePassword(event: React.FormEvent) {
    event.preventDefault();
    setPasswordError(null);
    setNewPasswordError(null);
    setConfirmPasswordError(null);
    if (newPassword.length < 8) {
      setNewPasswordError(
        t(
          "The new password must contain at least 8 characters.",
          "新密码至少需要 8 个字符。",
        ),
      );
      return;
    }
    if (newPassword !== confirmationPassword) {
      setConfirmPasswordError(
        t("The new passwords do not match.", "两次输入的新密码不一致。"),
      );
      return;
    }
    setPasswordBusy(true);
    try {
      await api.changePassword({
        current_password: currentPassword,
        new_password: newPassword,
      });
      setCurrentPassword("");
      setNewPassword("");
      setConfirmationPassword("");
      setNewPasswordError(null);
      setConfirmPasswordError(null);
      await loadSessions();
      onNotice(
        t(
          "Password changed. Other device sessions were revoked.",
          "密码已修改，其他设备会话已撤销。",
        ),
      );
    } catch (error) {
      setPasswordError(errorMessage(error));
    } finally {
      setPasswordBusy(false);
    }
  }

  async function confirmAction() {
    if (!confirmation) return;
    setBusy(confirmation.kind);
    try {
      if (confirmation.kind === "revoke") {
        const result = await api.revokeSession(confirmation.session.id);
        if (result.current) {
          onLogout();
          return;
        }
        await loadSessions();
        onNotice(t("Device session revoked.", "设备会话已撤销。"));
      } else {
        const result = await api.revokeOtherSessions();
        await loadSessions();
        onNotice(
          t(
            "Revoked {count} other device session(s).",
            "已撤销 {count} 个其他设备会话。",
            { count: result.revoked },
          ),
        );
      }
      setConfirmation(null);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="page-stack motion-view-in">
      <PageHeader
        actions={
          <Button
            icon={<Icon name="refresh" size={15} />}
            loading={sessionsLoading}
            onClick={() => void loadSessions()}
            size="sm"
            variant="secondary"
          >
            {t("Refresh sessions", "刷新会话")}
          </Button>
        }
        description={t(
          "Manage the password and device sessions for this single-user daemon.",
          "管理此单用户 daemon 的密码与设备会话。",
        )}
        eyebrow="ACCOUNT"
        title={t("Account and devices", "账户与设备")}
      />

      {loadError && (
        <Banner
          action={
            <Button
              onClick={() => void loadSessions()}
              size="sm"
              variant="secondary"
            >
              {t("Retry", "重试")}
            </Button>
          }
          onDismiss={() => setLoadError(null)}
          title={t("Cannot load device sessions", "无法加载设备会话")}
          tone="danger"
        >
          {loadError}
        </Banner>
      )}

      <div className="workbench-grid">
        <Card
          icon="server"
          subtitle={t(
            "The current browser session. Revoking it signs this device out immediately.",
            "当前浏览器会话。撤销后此设备会立即退出登录。",
          )}
          title={t("This device", "当前设备")}
        >
          {current ? (
            <dl className="kv">
              <div>
                <dt>{t("Device", "设备")}</dt>
                <dd>{current.device_name}</dd>
              </div>
              <div>
                <dt>{t("Session ID", "会话 ID")}</dt>
                <dd>
                  <CopyValue
                    label={t("Current session ID", "当前会话 ID")}
                    value={current.id}
                  />
                </dd>
              </div>
              <div>
                <dt>{t("Signed in", "登录时间")}</dt>
                <dd>{formatDate(current.created_at)}</dd>
              </div>
              <div>
                <dt>{t("Last active", "最后活跃")}</dt>
                <dd>{formatDate(current.last_seen_at)}</dd>
              </div>
              <div>
                <dt>{t("Expires", "到期时间")}</dt>
                <dd>{formatDate(current.expires_at)}</dd>
              </div>
            </dl>
          ) : sessionsLoading ? (
            <Spinner label={t("Loading current device…", "正在读取当前设备…")} />
          ) : (
            <EmptyState
              action={
                <Button
                  onClick={() => void loadSessions()}
                  size="sm"
                  variant="secondary"
                >
                  {t("Retry", "重试")}
                </Button>
              }
              hint={t(
                "Confirm the daemon is reachable, then retry.",
                "请确认 daemon 可访问后重试。",
              )}
              title={t("Current device unavailable", "当前设备不可用")}
            />
          )}
        </Card>

        <Card
          icon="shield"
          subtitle={t(
            "Changing the password keeps this device signed in and revokes every other session.",
            "修改密码会保留当前设备登录，并撤销其他所有会话。",
          )}
          title={t("Change password", "修改密码")}
        >
          <form className="account-form" onSubmit={changePassword}>
            <Field
              htmlFor="account-current-password"
              label={t("Current password", "当前密码")}
            >
              <input
                autoComplete="current-password"
                className="input"
                id="account-current-password"
                onChange={(event) => setCurrentPassword(event.target.value)}
                type="password"
                value={currentPassword}
              />
            </Field>
            <Field
              error={newPasswordError}
              hint={t("At least 8 characters.", "至少 8 个字符。")}
              htmlFor="account-new-password"
              label={t("New password", "新密码")}
            >
              <input
                autoComplete="new-password"
                className="input"
                id="account-new-password"
                onChange={(event) => {
                  setNewPassword(event.target.value);
                  setNewPasswordError(null);
                  setConfirmPasswordError(null);
                }}
                type="password"
                value={newPassword}
              />
            </Field>
            <Field
              error={confirmPasswordError}
              htmlFor="account-confirm-password"
              label={t("Confirm new password", "确认新密码")}
            >
              <input
                autoComplete="new-password"
                className="input"
                id="account-confirm-password"
                onChange={(event) => {
                  setConfirmationPassword(event.target.value);
                  setConfirmPasswordError(null);
                }}
                type="password"
                value={confirmationPassword}
              />
            </Field>
            {passwordError && (
              <Banner
                onDismiss={() => setPasswordError(null)}
                title={t("Password change failed", "修改密码失败")}
                tone="danger"
              >
                {passwordError}
              </Banner>
            )}
            <Button
              disabled={!currentPassword || !newPassword}
              loading={passwordBusy}
              type="submit"
              variant="primary"
            >
              {t("Change password", "修改密码")}
            </Button>
          </form>
        </Card>

        <Card
          actions={
            <Button
              disabled={!sessions || sessions.length < 2}
              icon={<Icon name="logout" size={15} />}
              onClick={() => setConfirmation({ kind: "others" })}
              size="sm"
              variant="secondary"
            >
              {t("Sign out other devices", "登出其他设备")}
            </Button>
          }
          icon="activity"
          subtitle={t(
            "Sessions expire after 180 days without activity. Every authenticated request renews the current device.",
            "会话在 180 天无活动后失效。每次通过认证的请求都会为当前设备续期。",
          )}
          title={t("Device sessions", "设备会话")}
        >
          {sessionsLoading && sessions === null ? (
            <Spinner label={t("Loading device sessions…", "正在加载设备会话…")} />
          ) : sessions === null ? (
            <EmptyState
              action={
                <Button
                  onClick={() => void loadSessions()}
                  size="sm"
                  variant="secondary"
                >
                  {t("Retry", "重试")}
                </Button>
              }
              hint={t(
                "Confirm the daemon is reachable, then retry.",
                "请确认 daemon 可访问后重试。",
              )}
              title={t("Cannot load device sessions", "无法加载设备会话")}
            />
          ) : sessions.length === 0 ? (
            <EmptyState
              hint={t(
                "Sign in again to create a new device session.",
                "请重新登录以创建设备会话。",
              )}
              title={t("No active sessions", "没有活动会话")}
            />
          ) : (
            <div className="session-list">
              {sessions.map((session) => (
                <div className="session-row" key={session.id}>
                  <div className="session-main">
                    <div className="session-title">
                      <strong>{session.device_name}</strong>
                      {session.current && (
                        <Badge tone="accent">{t("This device", "当前设备")}</Badge>
                      )}
                    </div>
                    <span className="session-meta">
                      {t("Last active", "最后活跃")} {formatDate(session.last_seen_at)} ·{" "}
                      {t("expires", "到期")} {formatDate(session.expires_at)}
                    </span>
                    <CopyValue
                      className="session-id"
                      label={t("Session ID for {device}", "设备 {device} 的会话 ID", {
                        device: session.device_name,
                      })}
                      value={session.id}
                    />
                  </div>
                  <Button
                    disabled={busy !== null}
                    onClick={() => setConfirmation({ kind: "revoke", session })}
                    size="sm"
                    variant="danger"
                  >
                    {session.current
                      ? t("Sign out", "退出登录")
                      : t("Revoke", "撤销")}
                  </Button>
                </div>
              ))}
            </div>
          )}
        </Card>
      </div>

      <ConfirmDialog
        busy={busy !== null}
        confirmLabel={
          confirmation?.kind === "revoke"
            ? confirmation.session.current
              ? t("Sign out", "退出登录")
              : t("Revoke", "撤销")
            : t("Sign out other devices", "登出其他设备")
        }
        description={
          confirmation?.kind === "revoke"
            ? confirmation.session.current
              ? t(
                  "This browser will be signed out immediately.",
                  "此浏览器会立即退出登录。",
                )
              : t(
                  "The selected device must sign in again to regain access.",
                  "所选设备需要重新登录才能恢复访问。",
                )
            : t(
                "Every device except this one will need to sign in again.",
                "除当前设备外的所有设备都需要重新登录。",
              )
        }
        onCancel={() => setConfirmation(null)}
        onConfirm={() => void confirmAction()}
        open={confirmation !== null}
        title={
          confirmation?.kind === "revoke"
            ? confirmation.session.current
              ? t("Sign out this device?", "退出当前设备？")
              : t("Revoke this device session?", "撤销此设备会话？")
            : t("Sign out other devices?", "登出其他设备？")
        }
      />
    </div>
  );
}
