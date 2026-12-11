# RelayDeck Desktop

Tauri 2 桌面壳，复用 `apps/web/dist` 的同一套 Web 构建。

构建顺序：

```bash
npm --prefix apps/web run build
cargo check --manifest-path apps/relaydeck-desktop/src-tauri/Cargo.toml
```

桌面壳默认连接 `http://127.0.0.1:6170` 的 daemon。自定义地址时，在构建 Web
前设置 `VITE_DAEMON_URL`。
