import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const daemonUrl = process.env.VITE_DAEMON_URL ?? "http://127.0.0.1:6170";

export default defineConfig({
  base: "./",
  plugins: [react()],
  server: {
    port: 5173,
    proxy: {
      "/api": {
        target: daemonUrl,
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: "dist",
    sourcemap: true,
  },
});
