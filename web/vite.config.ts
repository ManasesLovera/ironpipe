import { fileURLToPath, URL } from "node:url";

import preact from "@preact/preset-vite";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vitest/config";

// The browser test of the dev setup points the proxy at a server on a free port.
const server = process.env.IRONPIPE_DEV_SERVER ?? "http://127.0.0.1:7878";

const preactCompatPath = fileURLToPath(new URL("./src/lib/preact-compat.ts", import.meta.url));

const preactAliases = [
  { find: /^react$/, replacement: preactCompatPath },
  { find: /^react-dom\/test-utils$/, replacement: "preact/test-utils" },
  { find: /^react-dom\/client$/, replacement: "preact/compat/client" },
  { find: /^react-dom$/, replacement: preactCompatPath },
  { find: /^react\/jsx-runtime$/, replacement: "preact/jsx-runtime" },
  { find: /^react\/jsx-dev-runtime$/, replacement: "preact/jsx-dev-runtime" },
];

const preactIdPlugin = {
  name: "ironpipe-preact-unique-id",
  enforce: "pre" as const,
  resolveId(id: string, importer?: string) {
    if (importer === preactCompatPath) return null;
    if (id === "react" || id === "react-dom") return preactCompatPath;
    return null;
  },
};

export default defineConfig({
  plugins: [preactIdPlugin, preact({ reactAliasesEnabled: false }), tailwindcss()],
  resolve: {
    alias: [
      { find: "@", replacement: fileURLToPath(new URL("./src", import.meta.url)) },
      ...preactAliases,
    ],
    dedupe: ["preact"],
  },
  server: {
    // `just dev` starts the server with this public URL, so its Origin check accepts Vite writes.
    port: 5173,
    strictPort: true,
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
