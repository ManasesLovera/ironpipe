# Task 01: Scaffold the repository

Create a building workspace with every file later tasks need, so parallel agents never compete for shared files.

| Field | Value |
| --- | --- |
| Branch | `chore/01-scaffold` |
| Wave | 1 |
| Depends on | None |
| Unblocks | [02](02-core-contracts.md), [10](10-web-foundation.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

Everything outside `plan/`, `DESIGN.md`, `RESEARCH.md`, and `designs.html`

## Build

- Create the Cargo workspace and all nine crates from the repository layout, with shared lints, `unsafe_code = forbid`, and a pinned stable toolchain.
- Declare all dependencies from the technology table in workspace dependencies and in the crates that need them. Commit `Cargo.lock`.
- In `crates/nodes/src/`, add one stub module per step type and list them all in `lib.rs`. Keep the full list in place so later tasks edit only their own module.
- In `crates/server/src/routes/`, add one module per API area: `setup`, `auth`, `node_types`, `workflows`, `runs`, `events`, `credentials`, `config`, `tools`, `schedules`, `hooks`, `forms`, `chat`, `resume`, `assets`. Each exports a `router()` that is already mounted.
- In `crates/server/src/services/`, add stub modules `scheduler`, `telegram`, `timers`, `listen`, `error_workflows`, and `retention`, each with a start function called at startup.
- Add and declare stub modules `pages` and `ops` in the server crate, and `serve`, `backup`, and `doctor` in the CLI crate.
- Scaffold `web/` with Vite, React, strict TypeScript, Tailwind v4, shadcn/ui, routing, linting, Vitest, and all listed libraries. Commit the lockfile.
- Add placeholder pages and routes for sign-in, setup, workflow list, editor, runs, credentials, variables, and settings.
- Bundle Inter and JetBrains Mono locally with their licenses.
- Add a `justfile` with `dev`, `build`, `test`, `lint`, `check`, and `e2e`.
- Add a CI workflow file that runs `just check`, plus `.gitignore` and `.editorconfig`.
- Make the server crate build when `web/dist` does not exist yet.

## Acceptance

- `just check` passes on a clean clone.
- Every module and route named above exists and is wired.
- `cargo run -p ironpipe-cli -- --version` prints a version.
- The dependency direction in the architecture file is respected.
- Everything in the definition of done in `plan/README.md` is met.
