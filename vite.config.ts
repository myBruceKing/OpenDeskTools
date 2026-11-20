import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig(({ command }) => ({
  plugins: [react()],
  clearScreen: false,
  server: {
    strictPort: true,
    host: "127.0.0.1",
    port: 1420
  },
  envPrefix: ["VITE_", "TAURI_"],
  define: {
    __ODT_DEBUG_BUILD__: JSON.stringify(
      command === "serve"
        || process.env.TAURI_ENV_DEBUG === "true"
        || process.env.VITEST === "true"
    )
  }
}));
