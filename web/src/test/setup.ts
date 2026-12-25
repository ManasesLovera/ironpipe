import "@testing-library/jest-dom/vitest";

import Module from "node:module";
import * as preactCompat from "@/lib/preact-compat";
import * as preactCompatClient from "preact/compat/client";
import * as preactJsxDevRuntime from "preact/jsx-dev-runtime";
import * as preactJsxRuntime from "preact/jsx-runtime";
import * as preactTestUtils from "preact/test-utils";
import { cleanup } from "@testing-library/preact";
import { afterEach } from "vitest";

// Some transitive CJS dependencies (such as use-sync-external-store) call
// require("react") directly inside Vitest's runner, bypassing Vite's alias.
// Return the same ESM Preact module instances so only one Preact runtime loads.
const compatModules = new Map<string, unknown>([
  ["react", preactCompat],
  ["react-dom", preactCompat],
  ["react-dom/client", preactCompatClient],
  ["react-dom/test-utils", preactTestUtils],
  ["react/jsx-runtime", preactJsxRuntime],
  ["react/jsx-dev-runtime", preactJsxDevRuntime],
]);
const nodeModule = Module as unknown as {
  _load: (request: string, parent: unknown, isMain: boolean) => unknown;
};
const originalLoad = nodeModule._load;
nodeModule._load = function (request, parent, isMain) {
  if (compatModules.has(request)) return compatModules.get(request);
  return originalLoad.call(this, request, parent, isMain);
};

afterEach(cleanup);
