# RelayDeck Desktop

Tauri 2 桌面壳，复用 `apps/web/dist` 的同一套 Web 构建。

桌面壳不再自动设置 `WEBKIT_DISABLE_DMABUF_RENDERER` 或 `GDK_BACKEND`，默认使用当前桌面会话的原生 WebKitGTK/GTK 渲染路径；需要兼容旧显卡或特定 Wayland 环境时由用户自行设置环境变量。

构建顺序：

```bash
npm --prefix apps/web run build
cargo check --manifest-path apps/relaydeck-desktop/src-tauri/Cargo.toml
```

桌面壳默认连接 `http://127.0.0.1:6170` 的 daemon。自定义地址时，在构建 Web
前设置 `VITE_DAEMON_URL`。
