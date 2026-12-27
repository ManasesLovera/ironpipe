# ironpipe status

Only the orchestrator edits this file. Status is `todo`, `doing`, `review`, `blocked`, or
`done`.

## Waves

Tasks in one wave can run in parallel. A task may start as soon as its dependencies are done,
without waiting for the rest of the earlier wave.

| Wave | Tasks | Parallel tasks |
| --- | --- | --- |
| 1 | 01 | 1 |
| 2 | 02, 10 | 2 |
| 3 | 03, 04, 05, 06, 07, 08, 09, 17, 18, 19 | 10 |
| 4 | 11, 12, 13 | 3 |
| 5 | 14, 15, 16 | 3 |
| 6 | 20, 21, 22, 23, 25, 26, 27, 28, 29 | 9 |
| 7 | 24, 37 | 2 |
| 8 | 30, 34 | 2 |
| 9 | 31, 32, 33 | 3 |
| 10 | 35 | 1 |
| 11 | 36 | 1 |
| 12 | 38, 39 | 2 |
| 13 | 40, 41 | 2 |
| 14 | 42 | 1 |
| 15 | 43, 45, 46 | 3 |
| 16 | 44 | 1 |
| 17 | 47 | 1 |
| 18 | 48 | 1 |
| 19 | 49 | 1 |
| 20 | 50 | 1 |
| 21 | 51 | 1 |

## Tasks

| ID | Task | Wave | Depends on | Branch | Status |
| --- | --- | --- | --- | --- | --- |
| [01](tasks/01-scaffold.md) | Scaffold the repository | 1 | None | `feat/01-scaffold-the-repository` | done |
| [02](tasks/02-core-contracts.md) | Core types, traits, and test kit | 2 | 01 | `feat/02-core-types-traits-and-test-kit` | done |
| [10](tasks/10-web-foundation.md) | Web design system and app shell | 2 | 01 | `feat/10-web-design-system-and-app-shell` | done |
| [03](tasks/03-script-engine.md) | QuickJS script engine | 3 | 02 | `feat/03-quickjs-script-engine` | done |
| [04](tasks/04-sqlite-store.md) | SQLite storage | 3 | 02 | `feat/04-sqlite-storage` | done |
| [05](tasks/05-engine.md) | Workflow execution engine | 3 | 02 | `feat/05-workflow-execution-engine` | done |
| [06](tasks/06-logic-nodes.md) | Trigger and logic steps | 3 | 02 | `feat/06-trigger-and-logic-steps` | done |
| [07](tasks/07-script-node.md) | JavaScript step | 3 | 02 | `feat/07-javascript-step` | done |
| [08](tasks/08-http-node.md) | HTTP Request step | 3 | 02 | `feat/08-http-request-step` | done |
| [09](tasks/09-ai-step.md) | AI client and AI step | 3 | 02 | `feat/09-ai-client-and-ai-step` | done |
| [17](tasks/17-canvas.md) | Workflow canvas | 3 | 10 | `feat/17-workflow-canvas` | done |
| [18](tasks/18-inspector.md) | Step inspector and data viewer | 3 | 10 | `feat/18-step-inspector-and-data-viewer` | done |
| [19](tasks/19-workflow-list.md) | Workflow list and version screens | 3 | 10 | `feat/19-workflow-list-and-version-screens` | done |
| [11](tasks/11-durability.md) | Suspend, resume, recovery, and sub-workflows | 4 | 04, 05 | `feat/11-durability-suspend-recovery-sub-workf` | done |
| [12](tasks/12-cli-run.md) | Offline command line | 4 | 03, 04, 05, 06, 07, 08 | `feat/12-offline-command-line` | done |
| [13](tasks/13-server-base.md) | Server, authentication, and setup | 4 | 04, 05 | `feat/13-server-authentication-and-setup` | done |
| [14](tasks/14-workflow-api.md) | Workflow and version API | 5 | 06, 13 | `feat/14-workflow-and-version-api` | done |
| [15](tasks/15-runs-api.md) | Runs API and live events | 5 | 08, 13 | `feat/15-runs-api-and-live-events` | done |
| [16](tasks/16-config-api.md) | Credentials, variables, and settings API | 5 | 08, 09, 13 | `feat/16-credentials-variables-and-settings-ap` | done |
| [20](tasks/20-webhook-trigger.md) | Webhook trigger and Respond step | 6 | 14, 15 | `feat/20-webhook-trigger-and-respond-step` | done |
| [21](tasks/21-scheduler.md) | Schedule trigger | 6 | 14 | `feat/21-schedule-trigger` | done |
| [22](tasks/22-forms-chat.md) | Form and chat triggers | 6 | 09, 14, 15 | `feat/22-form-and-chat-triggers` | done |
| [23](tasks/23-error-workflows.md) | Error workflows and Run workflow step | 6 | 11, 14 | `feat/23-error-workflows-finish` | done |
| [25](tasks/25-telegram.md) | Telegram trigger and message step | 6 | 14, 16 | `feat/25-telegram-trigger-and-message-step` | done |
| [26](tasks/26-expression-editor.md) | Expression and code editors | 6 | 15, 18 | `feat/26-expression-editor-finish` | done |
| [27](tasks/27-editor-integration.md) | Complete the editor | 6 | 14, 15, 17, 18 | `feat/27-complete-the-editor` | done |
| [28](tasks/28-runs-ui.md) | Run history and debugging | 6 | 15, 17, 18 | `feat/28-run-history-and-debugging-2` | done |
| [29](tasks/29-settings-ui.md) | Credentials, variables, and settings screens | 6 | 10, 16 | `feat/29-credentials-variables-and-settings-sc` | done |
| [24](tasks/24-wait-approval.md) | Wait and Approval steps | 7 | 11, 13, 22 | `feat/24-wait-and-approval-steps` | done |
| [37](tasks/37-preact-bun.md) | Migrate frontend to Preact and Bun | 7 | 10, 17, 18, 19, 26, 27, 28, 29 | `feat/37-migrate-frontend-to-preact-and-bun` | done |
| [30](tasks/30-e2e.md) | End-to-end tests | 8 | 12, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 37 | `feat/30-end-to-end-tests` | done |
| [34](tasks/34-operations.md) | Backup, retention, and monitoring | 8 | 12, 13, 15, 24 | `feat/34-backup-retention-and-monitoring` | done |
| [31](tasks/31-security.md) | Security review and fixes | 9 | 30 | `feat/31-security-review-and-fixes` | done |
| [32](tasks/32-performance.md) | Performance and resource limits | 9 | 30 | `feat/32-performance-and-resource-limits` | done |
| [33](tasks/33-examples-docs.md) | Documentation and example workflows | 9 | 30 | `feat/33-documentation-and-example-workflows` | done |
| [35](tasks/35-packaging.md) | Packaging and release files | 10 | 31, 32, 33, 34 | `feat/35-packaging-and-release-files` | done |
| [36](tasks/36-acceptance.md) | Final acceptance | 11 | 35 | `docs/36-acceptance` | doing |
| [38](tasks/38-setup-profile.md) | Setup asks for full name and email | 12 | None | `feat/38-setup-profile` | done |
| [39](tasks/39-agent-core-storage.md) | Agent core types and storage | 12 | None | `feat/39-agent-core-storage` | done |
| [40](tasks/40-agent-runtime.md) | Agent runtime | 13 | 39 | `feat/40-agent-runtime` | done |
| [41](tasks/41-agent-knowledge.md) | Agent knowledge conversion and chunking | 13 | 39 | `feat/41-agent-knowledge` | done |
| [42](tasks/42-agent-api.md) | Agent API and OpenAI-compatible endpoint | 14 | 40, 41 | `feat/42-agent-api` | done |
| [43](tasks/43-agent-meta-channels.md) | Agent channels for WhatsApp Cloud and Instagram | 15 | 42 | `feat/43-agent-meta-channels` | doing |
| [44](tasks/44-agent-whatsapp-web.md) | WhatsApp Web channel with QR pairing | 16 | 43 | `feat/44-agent-whatsapp-web` | todo |
| [45](tasks/45-agent-schedules.md) | Agent schedules | 15 | 42 | `feat/45-agent-schedules` | doing |
| [46](tasks/46-agent-public-chat.md) | Agent public chat page and widget | 15 | 42 | `feat/46-agent-public-chat` | doing |
| [47](tasks/47-agents-ui.md) | Agents section in the editor | 17 | 42, 43, 44 | `feat/47-agents-ui` | todo |
| [48](tasks/48-agents-e2e-docs.md) | Agent end-to-end tests and documentation | 18 | 43, 44, 45, 46, 47 | `feat/48-agents-e2e-docs` | todo |
| [49](tasks/49-acceptance-round-2.md) | Final acceptance round 2 | 19 | 48 | `docs/49-acceptance` | todo |
| [50](tasks/50-security-readme.md) | Security audit and final README | 20 | 49 | `docs/50-security-readme` | todo |
| [51](tasks/51-fix-phase1-defects.md) | Fix phase 1 acceptance defects | 21 | None | `feat/51-fix-acceptance-defects` | done |

## Decisions

- Each task is a pull request on GitHub, squash merged by the orchestrator after review. This
  replaces the local merges described in `plan/README.md`.
- The harness names the branches, so they can differ from the ones planned here.
- License: MIT OR Apache-2.0.
- Dates and times stay on `chrono`, because `croner` builds on it.
- Task 36 final acceptance was restarted and found four high defects (D-01 to D-04); task 51 fixes them with Opus as coder, then task 36 is rerun. Task 49 remains final acceptance round 2 after phase 2.
- Phase 2 agents are separate from workflows; workflow tools run published workflow versions.
- Model choices use existing OpenAI-compatible `ai` credentials with ordered fallbacks; provider
  presets are base URLs, not new adapter code.
- Agent budgets count tokens (UTC day/month) because provider prices vary and change.
- WhatsApp and Instagram use Meta's official APIs first; WhatsApp Web uses an unofficial Rust
  client with a clear account-suspension warning.

## Contract changes

- 2026-12-25: added the stored shape of every parameter kind, the condition operators, and the
  credential types, and clarified `$items` and `$steps`. Rust signatures did not change.
- 2026-12-25: added `logs` to `ScriptError`, so `console.log` lines written before a script fails
  reach the step log.
- 2026-12-25: phase 2 adds first-class agents; the full contract (shapes, storage, runtime, API,
  channels, security, and UI) is in `plan/AGENTS.md`. `ARCHITECTURE.md` points to it, adds the
  `exa`, `whatsapp_cloud`, and `instagram` credential types, the `crates/knowledge` crate, the
  `PUT /api/me` route, and the Exa/Meta base-URL overrides.
- 2026-12-25: the owner profile gains `full_name` and `email`; existing rows migrate to empty
  strings and setup requires both. Dependency additions approved for phase 2: `regex` (guardrails),
  `zip` and `quick-xml` (Office knowledge files), `whatsapp-rust` or an equivalent maintained
  Rust WhatsApp Web crate (channel 44, subject to the no-duplicate-SQLite check), and one QR
  rendering package in the web app if needed.

## Open problems

- Task 32 owns a top-level `benches/`, but the workspace only includes `crates/*`. Decide where
  benchmarks live before it starts.
- `chrono` and `chrono-tz` have maintenance notices (RUSTSEC-2026-0543 and 0555). Task 31 reviews
  them again.
