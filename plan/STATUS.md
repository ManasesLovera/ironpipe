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
| [36](tasks/36-acceptance.md) | Final acceptance | 11 | 35 | `docs/36-acceptance` | todo |

## Decisions

- Each task is a pull request on GitHub, squash merged by the orchestrator after review. This
  replaces the local merges described in `plan/README.md`.
- The harness names the branches, so they can differ from the ones planned here.
- License: MIT OR Apache-2.0.
- Dates and times stay on `chrono`, because `croner` builds on it.

## Contract changes

- 2026-12-25: added the stored shape of every parameter kind, the condition operators, and the
  credential types, and clarified `$items` and `$steps`. Rust signatures did not change.
- 2026-12-25: added `logs` to `ScriptError`, so `console.log` lines written before a script fails
  reach the step log.

## Open problems

- Task 32 owns a top-level `benches/`, but the workspace only includes `crates/*`. Decide where
  benchmarks live before it starts.
- `chrono` and `chrono-tz` have maintenance notices (RUSTSEC-2026-0543 and 0555). Task 31 reviews
  them again.
