import { useState } from "react";
import { Icon } from "./icons";
import {
  Banner,
  Button,
  Field,
  IconButton,
  ThemeToggle,
} from "./primitives";

export function LoginScreen({
  onSubmit,
  error,
  busy,
}: {
  onSubmit: (token: string) => Promise<void>;
  error: string | null;
  busy: boolean;
}) {
  const [token, setToken] = useState("");
  const [visible, setVisible] = useState(false);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = token.trim();
    if (!trimmed) return;
    await onSubmit(trimmed);
  }

  return (
    <div className="login-shell">
      <div className="login-theme">
        <ThemeToggle />
      </div>
      <main className="login-panel">
        <div className="login-brand">
          <span aria-hidden="true" className="brand-mark">
            RD
          </span>
          <span className="brand-copy">
            <strong>RelayDeck</strong>
            <span>daemon control plane</span>
          </span>
        </div>
        <h1>连接控制面</h1>
        <p className="login-copy">
          输入 daemon 的访问 token。token 只保存在当前浏览器的 localStorage；
          一次性链接中的 token 位于 URL fragment，读取后会立即清除。
        </p>
        <form className="login-form" onSubmit={submit}>
          <Field
            hint="可通过 relaydeck web url 获取带 token 的一次性链接。"
            htmlFor="login-token"
            label="Access token"
          >
            <span className="password-field">
              <input
                autoCapitalize="none"
                autoComplete="off"
                autoCorrect="off"
                autoFocus
                className="input mono"
                id="login-token"
                onChange={(event) => setToken(event.target.value)}
                placeholder="粘贴访问 token"
                spellCheck={false}
                type={visible ? "text" : "password"}
                value={token}
              />
              <IconButton
                className="password-toggle"
                label={visible ? "隐藏 token" : "显示 token"}
                onClick={() => setVisible((current) => !current)}
                size="sm"
              >
                <Icon name={visible ? "eye-off" : "eye"} size={16} />
              </IconButton>
            </span>
          </Field>
          {error && (
            <Banner title="连接失败" tone="danger">
              {error}
            </Banner>
          )}
          <Button block loading={busy} type="submit" variant="primary">
            {busy ? "连接中…" : "连接"}
          </Button>
        </form>
        <div className="login-hint">
          <span>获取 token：</span>
          <code>relaydeck web url</code>
        </div>
      </main>
    </div>
  );
}
