import { fileURLToPath, URL } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const server = "http://127.0.0.1:7878";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) },
  },
  server: {
    // The Origin header must match the server's, so keep the browser's Host.
    proxy: Object.fromEntries(
      ["/api", "/healthz", "/hook", "/hook-test", "/form", "/chat", "/resume"].map(
        (path) => [`^${path}(/|$|\\?)`, server],
      ),
    ),
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
  },
});
