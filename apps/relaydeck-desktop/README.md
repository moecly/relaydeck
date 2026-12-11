# RelayDeck Desktop

Tauri 2 桌面壳，复用 `apps/web/dist` 的同一套 Web 构建。

Linux Wayland 会话中，桌面壳会在未显式设置环境变量时禁用 WebKitGTK DMABUF 渲染；如果 `DISPLAY` 可用，还会使用 X11/XWayland 后端，规避登录页按字符换行或空白。显式设置 `GDK_BACKEND` 或 `WEBKIT_DISABLE_DMABUF_RENDERER` 可覆盖默认行为。

构建顺序：

```bash
npm --prefix apps/web run build
cargo check --manifest-path apps/relaydeck-desktop/src-tauri/Cargo.toml
```

桌面壳默认连接 `http://127.0.0.1:6170` 的 daemon。自定义地址时，在构建 Web
前设置 `VITE_DAEMON_URL`。
