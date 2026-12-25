import { fileURLToPath, URL } from "node:url";

import preact from "@preact/preset-vite";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vitest/config";

const server = "http://127.0.0.1:7878";

const preactAliases = [
  { find: /^react$/, replacement: "preact/compat" },
  { find: /^react-dom\/test-utils$/, replacement: "preact/test-utils" },
  { find: /^react-dom\/client$/, replacement: "preact/compat/client" },
  { find: /^react-dom$/, replacement: "preact/compat" },
  { find: /^react\/jsx-runtime$/, replacement: "preact/jsx-runtime" },
  { find: /^react\/jsx-dev-runtime$/, replacement: "preact/jsx-dev-runtime" },
];

export default defineConfig({
  plugins: [preact(), tailwindcss()],
  resolve: {
    alias: [
      { find: "@", replacement: fileURLToPath(new URL("./src", import.meta.url)) },
      ...preactAliases,
    ],
    dedupe: ["preact"],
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
    alias: preactAliases,
    server: {
      deps: {
        inline: [
          /^preact/,
          "@testing-library/preact",
          "@tanstack/react-query",
          "@tanstack/react-router",
          "@tanstack/react-store",
          "@tanstack/react-virtual",
          "@xyflow/react",
          "radix-ui",
          /@radix-ui\//,
          /@floating-ui\//,
          "cmdk",
          "sonner",
          "lucide-react",
          "react-resizable-panels",
          "react-remove-scroll",
          "react-remove-scroll-bar",
          "react-style-singleton",
          "use-callback-ref",
          "use-sidecar",
          "use-sync-external-store",
          "zustand",
        ],
      },
    },
  },
});
