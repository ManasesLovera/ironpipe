# ironpipe

A self-hosted workflow automation app, written in Rust with a Preact editor. The
goal is one binary with SQLite storage for a single owner.

> [!IMPORTANT]
> ironpipe is under development and cannot run workflows yet. The repository
> currently holds the workspace skeleton: crates and pages with placeholders,
> and the checks around them.

## Prerequisites

- Rust, through [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the
  version.
- A C compiler, to build QuickJS and SQLite.
- [Bun](https://bun.sh/) 1.3.14 or later (`package.json` pins the exact version).
- [Node.js](https://nodejs.org/) 24, used only to run Vitest/jsdom unit tests
  (until Bun supports the CJS `Module._load` alias used by `web/src/test/setup.ts`).
- [`just`](https://github.com/casey/just).

## Build, run, and check

```bash
just build   # build the editor with Bun, then the release binary
just dev     # start the editor's development server with Bun
just check   # formatting, lints, types, tests, and the web build
just test    # Rust and web tests only
just lint    # formatting, lints, and types only
just e2e     # browser tests (there are none yet)
```

The `just` recipes use Bun (`--bun`) for the frontend workspace, with Node 24
used only for `web test` (Vitest/jsdom). You can also run them directly:

```bash
bun install --frozen-lockfile
bun run --bun --filter web lint
bun run --bun --filter web typecheck
bun run --filter web test
bun run --bun --filter web build
```

The binary is `target/release/ironpipe`. For now it only reports its version and
help:

```bash
cargo run -p ironpipe-cli -- --version
```

`just dev` also tries to start the server with `ironpipe serve`, which is not
available yet, so only the editor comes up, at the address Vite prints.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/core` | Types, traits, errors, and the step registry |
| `crates/script` | QuickJS expressions and scripts |
| `crates/store` | SQLite storage |
| `crates/engine` | Workflow execution |
| `crates/nodes` | Built-in steps |
| `crates/ai` | LLM client and the AI step |
| `crates/triggers` | Schedules and Telegram polling |
| `crates/server` | HTTP API, services, public pages, and the embedded editor |
| `crates/cli` | The `ironpipe` binary |
| `web` | Preact editor |
| `e2e` | Playwright browser tests |
| `plan` | Architecture and implementation plan |

[`DESIGN.md`](DESIGN.md) describes the interface and
[`RESEARCH.md`](RESEARCH.md) the reasons behind the product.

## License

Licensed under either of Apache License 2.0 or the MIT license, at your option
(`MIT OR Apache-2.0`). The bundled Inter and JetBrains Mono fonts use the SIL
Open Font License; see `web/public/licenses`.
