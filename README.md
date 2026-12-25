# ironpipe

A self-hosted workflow automation app, written in Rust with a React editor. The
goal is one binary with SQLite storage for a single owner.

> [!IMPORTANT]
> ironpipe is under development and cannot run workflows yet. The repository
> currently holds the workspace skeleton: crates and pages with placeholders,
> and the checks around them.

## Prerequisites

- Rust, through [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the
  version.
- A C compiler, to build QuickJS and SQLite.
- [Node.js](https://nodejs.org/) 24.13 or later and [pnpm](https://pnpm.io/) 11.
- [`just`](https://github.com/casey/just).

## Build, run, and check

```bash
just build   # build the editor, then the release binary
just dev     # start the editor's development server
just check   # formatting, lints, types, tests, and the web build
just test    # Rust and web tests only
just lint    # formatting, lints, and types only
just e2e     # browser tests (there are none yet)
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
| `web` | React editor |
| `e2e` | Playwright browser tests |
| `plan` | Architecture and implementation plan |

[`DESIGN.md`](DESIGN.md) describes the interface and
[`RESEARCH.md`](RESEARCH.md) the reasons behind the product.

## License

Licensed under either of Apache License 2.0 or the MIT license, at your option
(`MIT OR Apache-2.0`). The bundled Inter and JetBrains Mono fonts use the SIL
Open Font License; see `web/public/licenses`.
