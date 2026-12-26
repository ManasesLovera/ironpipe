# Changelog

All notable changes to ironpipe are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-25

First release.

### Added

- Self-hosted workflow automation server in one binary with SQLite storage:
  triggers for manual runs, webhooks, schedules, forms, chat, Telegram,
  workflow calls, and error workflows.
- Steps for Set, If, Switch, Filter, Merge, Wait, Approval, JavaScript, HTTP
  Request, AI, Respond, Run workflow, Telegram message, and Stop with error.
- Preact web editor embedded in the binary: workflow canvas, step inspector,
  data viewer, version history, run history, and workspace settings.
- QuickJS expressions and scripts with time, memory, output, and sandbox limits.
- Credentials encrypted at rest, workspace variables, API tokens, and setup
  codes for first-run ownership.
- Operations: online backups, offline restore, pre-migration snapshots,
  retention, Prometheus metrics, structured logs, and `ironpipe doctor`.
- Documentation, example workflows, and a generated step reference.
- Packaging: release archives for Linux x86-64 and ARM64, macOS, and Windows
  where supported; a non-root Alpine container image with a health check and
  data volume; a hardened systemd unit; checksum, SBOM, and third-party
  license notice generation; and a release workflow that runs only by hand or
  from a version tag and does not publish.
- Dual license under `MIT OR Apache-2.0` with `LICENSE-MIT` and
  `LICENSE-APACHE`.
