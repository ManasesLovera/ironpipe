# Task 37: Migrate the frontend to Preact and Bun

Move the editor and browser tests from React 19 and pnpm to Preact and Bun without changing behavior.

| Field | Value |
| --- | --- |
| Branch | `feat/37-preact-bun` |
| Wave | 7 |
| Depends on | [10](10-web-foundation.md), [17](17-canvas.md), [18](18-inspector.md), [19](19-workflow-list.md), [26](26-expression-editor.md), [27](27-editor-integration.md), [28](28-runs-ui.md), [29](29-settings-ui.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting. Read the current manifests, Vite and TypeScript configs, ESLint config, justfile, CI workflow, and Playwright config before changing them.

## Owned files

`package.json`, `bun.lock`, `bunfig.toml` (only if used), `pnpm-workspace.yaml` (delete), `pnpm-lock.yaml` (delete), `web/**`, `e2e/**`, `justfile`, `.github/workflows/ci.yml`, `scripts/**` (only if needed), `plan/ARCHITECTURE.md` (Technology table and layout lines only), `plan/README.md` (Prerequisites only), `README.md`

Do not edit `DESIGN.md`, `plan/STATUS.md`, `crates/**`, `Cargo.toml`, `Cargo.lock`, or any task file. Report the stale React stack line in `DESIGN.md` to the orchestrator instead.

## Build

- **Workspaces and lockfile:** In the root `package.json`, replace `packageManager` with the pinned `bun@<version>` that is installed and used in CI, add `"workspaces": ["web", "e2e"]`, and replace the Node engine with the Bun requirement. Delete `pnpm-workspace.yaml` and `pnpm-lock.yaml`, run `bun install`, and commit the generated text lockfile `bun.lock`. Do not hand-edit the lockfile, commit `node_modules`, or leave a second package-manager lockfile.
- **Bun runtime:** Add `bunfig.toml` with `[run] bun = true` so `bun run` executes Node-shebang CLIs such as Vite, TypeScript, ESLint, Vitest, and Playwright with Bun, and CI needs only Bun. Verify each tool under Bun. If a tool fails only under Bun, scope `--bun` to the verified scripts or keep Node only for that tool with a documented reason and a matching `actions/setup-node` step in CI; never reintroduce pnpm.
- **Justfile and root scripts:** Update every recipe in `justfile` to Bun: `install` runs `bun install --frozen-lockfile`; `dev`, `build`, `test`, and `lint` use `bun run --filter web <script>`; `e2e` uses `bun run --filter e2e test` (with `--bun` where needed). `check` keeps the same sequence and runs the web build on Bun. Update any root `package.json` scripts to Bun workspace filters, keeping `--filter` before the script name. No `pnpm` commands may remain.
- **Web manifest:** In `web/package.json`, remove `react`, `react-dom`, `@vitejs/plugin-react`, `@types/react`, `@types/react-dom`, and `@testing-library/react`; add `preact` and `@preact/preset-vite` as a dev dependency. Keep TypeScript, Vite, Tailwind v4, shadcn/ui, `radix-ui`, `@xyflow/react`, TanStack Query, Router and Virtual, CodeMirror, `cmdk`, `sonner`, `lucide-react`, `react-resizable-panels`, MSW, Vitest, Testing Library, jsdom, and axe-core. Only change another dependency version when a Preact compatibility fix requires it, and state why. Package names that contain "react" stay.
- **Vite and Vitest resolution:** In `web/vite.config.ts`, replace the React plugin with `preact()` from `@preact/preset-vite` and keep the Tailwind plugin, the `@` alias, the dev proxy, and the Vitest config. Ensure `react`, `react-dom`, `react-dom/client`, `react-dom/test-utils`, `react/jsx-runtime`, and `react/jsx-dev-runtime` resolve to `preact/compat`, `preact/compat/client`, `preact/test-utils`, and the Preact JSX runtimes in dev, build, and Vitest. The preset aliases React by default; if Vitest dependency prebundling bypasses an alias, add explicit `resolve.alias` entries or `test.deps.optimizer.web.include` for the affected libraries and note why. Do not add React as a dependency.
- **TypeScript:** In `web/tsconfig.json`, set `"jsx": "react-jsx"` and `"jsxImportSource": "preact"`, and map `react`, `react-dom`, and `react-dom/test-utils` types to `preact/compat` and `preact/test-utils`. Fix type errors from Preact compat differences while keeping the strict settings, `skipLibCheck`, and `verbatimModuleSyntax`. Replace React-only types and APIs with Preact equivalents instead of weakening the config. If a third-party declaration needs `@types/react` during typecheck only, keep it as a documented dev dependency and never import the React runtime.
- **Source APIs and behavior:** Keep existing `react` and `react-dom/client` imports resolved through the compat aliases to minimize churn, and fix only incompatibilities. Remove or replace React 19-only usage such as `use(`, `useOptimistic`, `useActionState`, and `useFormStatus`, and adjust event or component types such as `FormEvent`, `MouseEvent`, `ComponentProps`, `createRoot`, and `StrictMode`. Preserve every route in `web/src/router.tsx`, every page and component, keyboard shortcuts, ARIA roles and labels, focus handling, theme switching, design tokens, fonts, and responsive behavior. Do not redesign shadcn/ui components or change `DESIGN.md` tokens.
- **Ecosystem compatibility:** Test each library under Preact compat with real interaction tests: `radix-ui` primitives (dialog, alert-dialog, popover, dropdown-menu, tooltip, select, tabs, switch, checkbox, sheet, and command), `cmdk`, `sonner`, `lucide-react`, `@xyflow/react` (drag, zoom, pan, connect, edges), `react-resizable-panels` (inspector resizing), `@tanstack/react-query`, `@tanstack/react-router` (lazy routes and memory history), `@tanstack/react-virtual`, and CodeMirror. Preact uses native events and compat can differ from React, with known tooltip, pointer, focus, and timer issues in Radix-based controls. Fix incompatibilities in owned `web/**` with the smallest shim or documented integration. Do not remove features or replace a library without reporting the incompatibility to the orchestrator.
- **Tests:** Use `@testing-library/preact` and `preact/test-utils` `act` as the test renderer, update `web/src/test/setup.ts`, and update test imports for `render`, `screen`, `cleanup`, `configure`, `waitFor`, `within`, and `act` so they behave as before. Keep `@testing-library/jest-dom`, `@testing-library/user-event`, `jsdom`, MSW, and axe-core working. Keep the jsdom environment and setup file, and ensure Vitest transforms `.tsx` tests with the Preact JSX runtime and does not load the real React package. Do not delete, skip, ignore, or weaken tests; keep every accessibility test passing in both themes.
- **Browser tests:** In `e2e/package.json`, keep `@playwright/test` and TypeScript, and make `playwright test --pass-with-no-tests` run through Bun (`bunx --bun playwright test` or `bun run --bun --filter e2e test`, or rely on the verified `bunfig.toml` setting). Preserve `e2e/playwright.config.ts`, including `trace: "retain-on-failure"`, `screenshot: "only-on-failure"`, and `forbidOnly` in CI. Playwright 1.66 supports the Bun runtime; verify the runner starts and the empty suite passes. If Playwright needs a Node fallback, document it and report it.
- **CI:** In `.github/workflows/ci.yml`, remove `pnpm/action-setup` and the pnpm cache from `actions/setup-node`, and add `oven-sh/setup-bun@v2` (it reads the pinned version from root `packageManager` by default; you may set `bun-version-file: package.json` explicitly). Keep checkout, Rust toolchain install, `Swatinem/rust-cache`, `taiki-e/install-action` for `just`, and `just check`. Add `actions/setup-node` only for a documented tool that cannot run under Bun. Cache Bun downloads with `bun.lock` as the key if useful. Do not change other workflows.
- **Documentation:** Update `README.md` (Bun prerequisite instead of Node and pnpm, Preact editor stack, commands explaining that `just` uses Bun plus direct `bun install --frozen-lockfile` and `bun run --filter web <script>` examples, and `web` layout row), `plan/README.md` Prerequisites (Bun replaces Node and pnpm; Rust, Git, a C compiler, and `just` stay), and `plan/ARCHITECTURE.md` only in the Technology table (Editor row uses Preact; state Bun for workspaces, lockfile, scripts, and tests) and repository layout (`web/` is the Preact editor). Do not edit `DESIGN.md`; report its stale React stack line to the orchestrator.
- **Rollback safety:** Keep the migration in one branch with no Rust, HTTP API, database, or workflow format changes. Do not mix package managers or leave dual React and Preact configuration that makes a revert ambiguous.

## Acceptance

- `bun install --frozen-lockfile` succeeds from a clean checkout, `bun.lock` is committed, and `pnpm-lock.yaml` and `pnpm-workspace.yaml` are gone.
- `bun run --filter web lint`, `bun run --filter web typecheck`, `bun run --filter web test`, and `bun run --filter web build` pass, as do `just check` and `bun run --filter e2e test`; `just e2e` works with Bun.
- Every existing test, typecheck, lint rule, build, accessibility check, and screenshot or interaction convention still passes with unchanged intent. No test is skipped or weakened, and routes, UI behavior, keyboard use, themes, and the public HTTP API are unchanged.
- The production bundle contains no React runtime; Vite and Vitest resolve all React imports to Preact; no live tooling or documentation references pnpm; CI uses Bun setup with no pnpm action.
- `VITE_MOCKS=true bun run --filter web dev` starts under Bun, and the dev gallery and mock mode load in a browser. Report the check.
- Everything in the definition of done in `plan/README.md` is met.

## Verification

Run these commands from the repository root, in order:

```bash
bun --version
rm -rf node_modules web/node_modules e2e/node_modules
bun install --frozen-lockfile
bun run --filter web lint
bun run --filter web typecheck
bun run --filter web test
bun run --filter web build
bun run --filter e2e test
just check
just e2e
```

If `e2e/package.json` defines a `typecheck` script, also run `bun run --filter e2e typecheck`.

For the manual dev check, run `VITE_MOCKS=true bun run --filter web dev`, open the printed URL and the development gallery route, and stop the server.

Confirm no pnpm references remain in live tooling and docs:

```bash
git grep -n "pnpm" -- package.json justfile .github/workflows/ci.yml web e2e README.md plan/ARCHITECTURE.md plan/README.md
```

Expected: no output. Confirm the lockfile state and that no direct React runtime dependency remains:

```bash
git ls-files | grep -E "pnpm-lock|pnpm-workspace|bun.lock"
git grep -n '"react"\|"react-dom"\|@vitejs/plugin-react\|@types/react' -- package.json web/package.json e2e/package.json
```

Expected: only `bun.lock` from the first command, and no React runtime or plugin matches from the second. `eslint-plugin-react-hooks` and package names such as `lucide-react` and `@xyflow/react` are allowed.

## Rollback

- This branch changes no Rust code, HTTP API, database schema, or workflow format, so no data migration or server rollback is needed. Reverting the branch's merge commit restores `pnpm-lock.yaml`, `pnpm-workspace.yaml`, React dependencies and plugins, justfile, CI, and documentation.
- After a revert, run `pnpm install --frozen-lockfile` and `just check` to confirm the previous stack. Do not keep both lockfiles during the migration; to pause or abandon the migration, revert the branch rather than mixing package managers.
- Put any Preact compatibility shim under `web/**` so it reverts with the branch. Report a library that cannot be made compatible instead of changing server code or the public API.
