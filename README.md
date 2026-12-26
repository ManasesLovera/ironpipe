# ironpipe

A self-hosted workflow automation app: one Rust binary, SQLite storage,
and a web editor for building and debugging workflows.

![ironpipe editor with a workflow open](.github/pr-assets/27/editor-desktop.png)

## What it does

- **Triggers**: manual, webhook, schedule, form, chat, Telegram,
  workflow call, and error.
- **Steps**: Set, If, Switch, Filter, Merge, Wait, Approval, JavaScript,
  HTTP Request, AI, Respond, Run workflow, Telegram, and Stop with error.
- **Data**: see the input and output of every step, inspect runs live,
  and keep a version history with publish and restore.
- **Self-hosted**: credentials encrypted at rest, workspace variables,
  API tokens, Prometheus metrics, backups, and retention in one data
  directory.

![Run history and run detail](.github/pr-assets/28/run-detail-desktop.png)

## Documentation

- [Quick start](docs/guide/getting-started.md): build, start, and run a
  workflow.
- [Guide index](docs/guide/README.md): concepts, expressions, scripts,
  API, CLI, troubleshooting, and n8n migration ideas.
- [Step reference](docs/reference/steps.md): generated from the step
  descriptors.
- [Examples](docs/guide/examples.md): support chatbot with memory,
  contact form with approval, daily report, webhook transformation,
  Telegram bot, and error alert.
- [Operations](docs/operations.md): backups, restores, retention,
  monitoring, reverse proxies, and disaster recovery.

## Build and run

You need Rust through [rustup](https://rustup.rs/), a C compiler for
QuickJS and SQLite, [Bun](https://bun.sh/) 1.3.14 or later, Node.js 24
for the web unit tests, and [`just`](https://github.com/casey/just).

```bash
just build
./target/release/ironpipe serve --data-dir ./ironpipe-data
```

Then open <http://localhost:7878>. You can also run workflows without a
server:

```bash
./target/release/ironpipe validate examples/hello.json
./target/release/ironpipe run examples/hello.json \
  --input '{"name":"Ada"}'
```

For development, `just dev` runs the server and the editor with live
reload; open <http://localhost:5173>.

Checks are available as `just check` and `just e2e`. See the
[quick start](docs/guide/getting-started.md) and
[command line](docs/guide/cli.md) for all commands and flags.

## Screenshots

![Workflow list](.github/pr-assets/19-workflow-list/workflow-list-desktop.png)

![Editor in dark mode](.github/pr-assets/27/editor-desktop-dark.png)

![Expression editor](.github/pr-assets/26/expression-desktop.png)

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
| `crates/server` | HTTP API, services, public pages, embedded editor |
| `crates/cli` | The `ironpipe` binary |
| `web` | Preact editor |
| `e2e` | Playwright browser tests |
| `examples` | Example workflow files |
| `docs` | User documentation |
| `plan` | Architecture and implementation plan |

[`DESIGN.md`](DESIGN.md) describes the interface and
[`RESEARCH.md`](RESEARCH.md) the reasons behind the product.

## License

Licensed under either of Apache License 2.0 or the MIT license, at your
option (`MIT OR Apache-2.0`). The bundled Inter and JetBrains Mono fonts
use the SIL Open Font License; see `web/public/licenses`.
