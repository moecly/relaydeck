import { useState } from "react";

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

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = token.trim();
    if (!trimmed) return;
    await onSubmit(trimmed);
  }

  return (
    <div className="login-shell">
      <div className="login-card">
        <div className="brand brand-large">
          <span className="brand-mark">RD</span>
          <div>
            <strong>RelayDeck</strong>
            <span className="muted">daemon control plane</span>
          </div>
        </div>
        <h1>连接控制面</h1>
        <p className="muted">
          输入 daemon 的访问 token。token 只保存在当前浏览器的 localStorage，
          不会出现在 URL 或日志中。
        </p>
        <form onSubmit={submit} className="login-form">
          <label className="field">
            <span className="field-label">Access token</span>
            <input
              className="input mono"
              type="password"
              value={token}
              onChange={(event) => setToken(event.target.value)}
              placeholder="粘贴 relaydeck web token 的输出"
              autoFocus
              autoComplete="off"
            />
          </label>
          {error && <div className="banner banner-error">{error}</div>}
          <button className="btn btn-primary btn-block" disabled={busy || !token.trim()}>
            {busy ? "连接中…" : "连接"}
          </button>
        </form>
        <div className="login-hint">
          <span className="muted">获取 token：</span>
          <code>relaydeck web token</code>
        </div>
      </div>
    </div>
  );
}
