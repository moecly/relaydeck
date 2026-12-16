import { useState } from "react";
import { useI18n } from "../i18n";
import { AppearanceMenu } from "./AppearanceMenu";
import { BrandMark } from "./BrandMark";
import { Icon } from "./icons";
import {
  Banner,
  Button,
  Field,
  IconButton,
  LanguageToggle,
} from "./primitives";

export interface LoginSubmission {
  password: string;
  deviceName: string;
}

type LoginValidation = {
  field: "password" | "confirm";
  message: string;
};

function defaultDeviceName() {
  if (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>)
  ) {
    return "RelayDeck desktop";
  }
  const userAgent = navigator.userAgent;
  const browser =
    /Edg\//.test(userAgent)
      ? "Edge"
      : /Firefox\//.test(userAgent)
        ? "Firefox"
        : /Chrome\//.test(userAgent)
          ? "Chrome"
          : /Safari\//.test(userAgent)
            ? "Safari"
            : "Web browser";
  const platform =
    /Windows/.test(userAgent)
      ? "Windows"
      : /Macintosh|Mac OS X/.test(userAgent)
        ? "macOS"
        : /Android/.test(userAgent)
          ? "Android"
          : /Linux/.test(userAgent)
            ? "Linux"
            : "Unknown OS";
  return `${browser} on ${platform}`;
}

export function LoginScreen({
  configured,
  onSubmit,
  error,
  busy,
}: {
  configured: boolean;
  onSubmit: (request: LoginSubmission) => Promise<void>;
  error: string | null;
  busy: boolean;
}) {
  const { t } = useI18n();
  const [password, setPassword] = useState("");
  const [confirmation, setConfirmation] = useState("");
  const [deviceName, setDeviceName] = useState(defaultDeviceName);
  const [visible, setVisible] = useState(false);
  const [validation, setValidation] = useState<LoginValidation | null>(null);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (password.length < 8) {
      setValidation({
        field: "password",
        message: t(
          "Password must contain at least 8 characters.",
          "密码至少需要 8 个字符。",
        ),
      });
      return;
    }
    if (!configured && password !== confirmation) {
      setValidation({
        field: "confirm",
        message: t("Passwords do not match.", "两次输入的密码不一致。"),
      });
      return;
    }
    setValidation(null);
    await onSubmit({
      password,
      deviceName: deviceName.trim() || defaultDeviceName(),
    });
  }

  return (
    <div className="login-shell">
      <div className="login-theme">
        <LanguageToggle />
        <AppearanceMenu />
      </div>
      <main className="login-panel">
        <div className="login-brand">
          <span aria-hidden="true" className="brand-mark">
            <BrandMark />
          </span>
          <span className="brand-copy">
            <strong>RelayDeck</strong>
            <span>{t("daemon control plane", "daemon 控制面")}</span>
          </span>
        </div>
        <h1>
          {configured
            ? t("Sign in", "登录")
            : t("Create a password", "创建密码")}
        </h1>
        <p className="login-copy">
          {configured
            ? t(
                "Use the password configured for this daemon. A successful sign-in creates a device session stored only in this browser.",
                "使用为当前 daemon 配置的密码登录。登录成功后会创建一个仅保存在此浏览器中的设备会话。",
              )
            : t(
                "Create the first password for this daemon. Password setup is only available from the local device.",
                "为当前 daemon 创建首个密码。密码设置仅允许在当前设备上完成。",
              )}
        </p>
        <form className="login-form" onSubmit={submit}>
          <Field
            error={
              validation?.field === "password"
                ? validation.message
                : undefined
            }
            hint={t(
              "At least 8 characters. The password is never stored in the browser.",
              "至少 8 个字符。密码不会保存在浏览器中。",
            )}
            htmlFor="login-password"
            label={t("Password", "密码")}
          >
            <span className="password-field">
              <input
                aria-describedby={
                  validation?.field === "password"
                    ? "login-password-hint login-password-error"
                    : "login-password-hint"
                }
                aria-invalid={validation?.field === "password" || undefined}
                autoCapitalize="none"
                autoComplete={configured ? "current-password" : "new-password"}
                autoCorrect="off"
                autoFocus
                className="input mono"
                id="login-password"
                onChange={(event) => setPassword(event.target.value)}
                placeholder={
                  configured
                    ? t("Enter password", "输入密码")
                    : t("Create password", "创建密码")
                }
                spellCheck={false}
                type={visible ? "text" : "password"}
                value={password}
              />
              <IconButton
                className="password-toggle"
                label={
                  visible
                    ? t("Hide password", "隐藏密码")
                    : t("Show password", "显示密码")
                }
                onClick={() => setVisible((current) => !current)}
                size="sm"
              >
                <Icon name={visible ? "eye-off" : "eye"} size={16} />
              </IconButton>
            </span>
          </Field>
          {!configured && (
            <Field
              error={
                validation?.field === "confirm"
                  ? validation.message
                  : undefined
              }
              htmlFor="login-confirm"
              label={t("Confirm password", "确认密码")}
            >
              <input
                autoComplete="new-password"
                className="input mono"
                id="login-confirm"
                onChange={(event) => setConfirmation(event.target.value)}
                placeholder={t("Repeat password", "再次输入密码")}
                type={visible ? "text" : "password"}
                value={confirmation}
              />
            </Field>
          )}
          <Field
            hint={t(
              "Shown in Account so you can recognize and revoke this device.",
              "该名称会显示在账户页，便于识别和撤销当前设备。",
            )}
            htmlFor="login-device"
            label={t("Device name", "设备名称")}
          >
            <input
              autoComplete="off"
              className="input"
              id="login-device"
              maxLength={80}
              onChange={(event) => setDeviceName(event.target.value)}
              value={deviceName}
            />
          </Field>
          {error && (
            <Banner
              title={
                configured
                  ? t("Sign-in failed", "登录失败")
                  : t("Setup failed", "设置失败")
              }
              tone="danger"
            >
              {error}
            </Banner>
          )}
          <Button block loading={busy} type="submit" variant="primary">
            {busy
              ? configured
                ? t("Signing in…", "登录中…")
                : t("Creating password…", "正在创建密码…")
              : configured
                ? t("Sign in", "登录")
                : t("Create password", "创建密码")}
          </Button>
        </form>
        <div className="login-hint">
          <span>
            {t(
              "Sessions expire after 180 days without activity. Signing in again renews the current device.",
              "会话在 180 天无活动后失效。再次登录会重新计算当前设备的有效期。",
            )}
          </span>
        </div>
      </main>
    </div>
  );
}
