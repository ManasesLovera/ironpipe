# Phase 1 final acceptance (task 36)

- Date: 2026-12-27 (UTC-04:00)
- Base commit: `fca7d57597e4c02a17774949a6aa3a5f3b60ba9a` (`main`)
- Branch: `feat/36-final-acceptance` (the task file says `docs/36-acceptance`)

## Verdict

**No critical or high defect found. Accept after the reviewer's visual check.**

- `just check` exited 0 from the clean clone on attempts 3 and 4; attempt 4
  had no overrides. Attempts 1 and 2 exited 101 on Rust test failures (D-19).
- `just e2e` passed 5 consecutive runs, 46 of 46 each.
- D-01 to D-04 from the previous run are fixed.
- The visual review is **not complete**: the author cannot open image files.
  The screenshots and measurements are ready for review.
- Two medium defects are new (D-17, D-19), and one low one (D-18).

Per-item results for tasks 01 to 35: 121 pass, 0 fail, 46 not
verified, 167 in total.

The base commit also contains phase 2 work (agent storage, agent runtime and
knowledge conversion). This report does not accept that work. `main` moved on
while this task ran; later commits were not tested.

## Environment and method

- HP ProBook 650 G1, Linux 7.0.0-48, 8 threads, 15 GiB RAM with swap full,
  shared with other work. rustc 1.97.1, Bun 1.3.14, Node.js 24.13.0.
- Clean clone from GitHub: `~/.cache/ironpipe-orch/36-final/clone`, with its
  own `target`. Builds used `CARGO_BUILD_JOBS=2`.
- The walkthrough used a copy of the release binary, a new data directory,
  free ports and local AI and HTTP mocks. Ports 7878, 5173 and 5678 were not
  used.
- "By hand" means Playwright (Chromium 1259, headless) driving the editor's
  controls step by step. No workflow was created or published through the API.

## Automated checks

### just check

Each attempt was the single command `just check`.

| Attempt | Settings | Exit | Result | Time |
| --- | --- | --- | --- | --- |
| 1 | `TMPDIR` on disk | 101 | 6 engine durability tests failed | 02:09 to 02:40 |
| 2 | default `TMPDIR` | 101 | 3 server `pages` chat tests failed | 03:09 to 03:13 |
| 3 | `RUST_TEST_THREADS=2` | 0 | all passed | 03:29 to 03:37 |
| 4 | none | 0 | all passed | 05:06 to 05:16 |

Totals, the same in attempts 3 and 4:

- Rust: 788 passed, 0 failed, 0 ignored.
- Vitest: 30 of 30 files, 462 of 462 tests.
- Docs: 224 local links in 58 files, 9 examples, 9 templates, markdownlint
  clean. Format, Clippy with `-D warnings`, web lint, type check and build
  passed.
- Noise: `runs.test.tsx`, "loads a run's data into the draft as mock data after
  confirmation", prints an uncaught `TypeError` and still passes.

Reruns of the failed test binaries (details under D-19):

| Command | Result |
| --- | --- |
| engine `durability`, `TMPDIR` on disk, default threads | 1 of 3 passed (46, 43 and 48 of 48 tests), 68 to 113 s |
| engine `durability`, `TMPDIR` on disk, `--test-threads=2` | 0 of 2 passed (47 and 45 of 48), 215 to 255 s |
| engine `durability`, default `TMPDIR` (tmpfs) | 5 of 5 passed, 2.2 to 2.4 s |
| server `pages`, chat tests only | 20 of 20 passed |
| server `pages`, whole binary | 40 of 40 sequential and 80 of 80 eight-way parallel runs passed |

### just e2e

Five consecutive runs, default workers, no retries, with nothing else from this
task running.

| Run | Exit | Tests passed | Seconds | Load at start and end |
| --- | --- | --- | --- | --- |
| 1 | 0 | 46 of 46 | 927 (includes release build) | 5.1, 9.3 |
| 2 | 0 | 46 of 46 | 202 | 9.3, 10.0 |
| 3 | 0 | 46 of 46 | 177 | 10.0, 9.5 |
| 4 | 0 | 46 of 46 | 161 | 9.5, 10.7 |
| 5 | 0 | 46 of 46 | 166 | 10.7, 9.8 |

Logs are in `~/.cache/ironpipe-orch/36-final/`.

### Other checks

- CI run 52063732137 on the base commit: `check` and `fuzz` succeeded.
- `cargo audit`: exit 0 with 2 allowed warnings, RUSTSEC-2026-0543 (`chrono`)
  and 0555 (`chrono-tz`), both accepted in `docs/security.md`.
- `bun audit`: exit 1, see D-13.
- `ironpipe validate` on all 9 examples, `run` on `hello` and `branching`,
  exit codes 2 and 3, `doctor`, `backup --include-key`, `restore`,
  `reset-password --password-stdin`, then sign-in on the restored data.
- `smoke-binary.mjs`, with and without `--upgrade-from` a build of `805280e`,
  and `smoke-container.mjs` on a fresh image: all passed.
- Release build: no mock worker, gallery or placeholder text found in
  `web/dist` (the one `TODO` string is a third-party shim), and no `todo!`,
  `unimplemented!` or ignored test in `crates`.

### Performance

| Measure | Target | Result | Verdict |
| --- | --- | --- | --- |
| Idle memory (30 s) | under 60 MB | 24.9 MiB | met |
| Release binary | under 50 MB | 42,013,576 bytes (40.1 MiB) | met |
| Webhook with script, median of 20, data on disk | under 15 ms | 139 ms (p95 941 ms) | missed |
| Same, data on tmpfs | under 15 ms | 5.4 ms (p95 7.4 ms) | for comparison only |
| Cold start, median of 5, three attempts | under 500 ms | 297, 297, 676 ms | missed once |
| Warm restart, median | none set | 19, 20, 18 ms | n/a |
| Canvas pan and zoom, 250 nodes | smooth | 60 FPS | dragging not measured |

The disk was stalling tasks (`/proc/pressure/io` 8 to 40 percent) during the
session. The tmpfs figure shows that the webhook miss is disk sync time, the
trade-off already described in `docs/performance.md`.

## Examples built by hand

All four were built in the editor, published and exercised.

- **Support chatbot:** Chat trigger (`support`), AI step with a mock credential
  and memory keyed by `{{ $json.session }}`. Two messages got replies, the
  second request carried both, history survived a reload, and a second visitor
  saw only its own message. Then shared-password access was published: a wrong
  password was refused and the right one opened the chat.
- **Contact form:** Form trigger with three required fields, Approval, HTTP
  Request on `approved`, Set on `rejected`. The browser blocked empty and
  malformed input; a direct POST returned 422 with field errors; a reload after
  submitting kept the confirmation.
- **Schedule (Daily report):** cron `0 8 * * *` showed "At 08:00 AM" and five
  next runs in `America/Santo_Domingo`. Then HTTP, JavaScript and HTTP steps
  were published on a 2 second interval. Scheduled runs posted to the mock
  about 2 s apart. The first version's script read the wrong field (the
  author's mistake: the response is under `body`); it was fixed, published as
  version 2, and posted the right text. After each deactivation no report
  arrived for 6 s.
- **Webhook transformation:** total 650 returned 200 with
  `needs_review: true`, total 10 returned `false`, GET returned 405, an unknown
  path 404, and invalid JSON 400.

Also by hand: an imported `support-chatbot.json` published and replied after
its AI credential was chosen.

### Approval restart

With the run waiting, the server was stopped and started on the same data. Ten
GETs of the resume link each returned 200 and the mock received nothing.
**Approve** with a comment completed the run and the mock received the reply
once. A second POST returned 410 and the page said "Link already used". A
second submission was rejected: the Set step ran, the HTTP step was skipped,
and no second reply was sent.

## Visual review against DESIGN.md

**Not done by the author, who cannot open image files.** A reviewer must look
at the images before task 36 is accepted.

What was captured and measured:

- 89 light and dark pairs in `~/.cache/ironpipe-orch/36-shots/`, captured
  with `page.emulateMedia({ colorScheme })`. No pair has identical hashes
  (list: `36-final/shots.sha256`). Differing hashes do not show that a screen
  looks right.
- For the captures made through the helper, the body background was `#0c0c0d`
  in dark and `#f5f5f6` in light, and no page overflowed horizontally.
- No horizontal overflow at 360 px on the form, chat and link pages.
- `settings-middle` and `settings-bottom` show the parts of Settings below the
  fold; full-page capture cannot, because the app scrolls inside a container.

Each name below has a `-light.png` and a `-dark.png` file.

```text
add-step-picker-desktop component-gallery-desktop credential-dialog-desktop
credential-dialog-phone credentials-desktop credentials-empty-desktop
credentials-phone deactivate-dialog-desktop delete-credential-dialog-desktop
delete-credential-dialog-phone editor-chatbot-desktop editor-chatbot-phone
editor-contact-form-desktop editor-contact-form-phone
editor-empty-input-run-desktop editor-form-fields-desktop
editor-readonly-phone editor-schedule-cron-desktop editor-schedule-desktop
editor-schedule-phone editor-webhook-desktop editor-webhook-phone
examples-tab-desktop examples-tab-phone import-credentials-desktop
import-invalid-desktop import-invalid-phone inline-credential-dialog-desktop
navigation-sheet-phone new-workflow-dialog-desktop new-workflow-dialog-phone
public-approval-confirmation-desktop public-approval-confirmation-phone
public-approval-desktop public-approval-phone public-approval-used-desktop
public-approval-used-phone public-chat-conversation-desktop
public-chat-conversation-phone public-chat-password-desktop
public-chat-password-error-desktop public-chat-password-error-phone
public-chat-password-phone public-chat-welcome-desktop
public-chat-welcome-phone public-form-confirmation-desktop
public-form-confirmation-phone public-form-desktop
public-form-errors-desktop public-form-errors-phone public-form-phone
public-link-not-found-desktop public-link-not-found-phone
publish-dialog-desktop run-detail-failed-desktop run-detail-failed-phone
run-detail-success-desktop run-detail-success-phone
run-detail-waiting-desktop run-detail-waiting-phone runs-all-desktop
runs-all-phone runs-workflow-desktop runs-workflow-phone
settings-bottom-desktop settings-bottom-phone settings-desktop
settings-middle-desktop settings-middle-phone settings-phone setup-desktop
setup-phone sign-in-desktop sign-in-error-desktop sign-in-error-phone
sign-in-phone test-run-chat-dialog-desktop test-run-dialog-desktop
variables-desktop variables-empty-desktop variables-phone
version-history-desktop workflow-settings-desktop workflows-empty-desktop
workflows-empty-phone workflows-list-desktop workflows-list-failed-desktop
workflows-list-failed-phone workflows-list-phone
```

## Comparison with RESEARCH.md

| Decision | Result | Evidence |
| --- | --- | --- |
| Per-step retries and on-error setting | present | `time::*`, `failures::*` tests |
| Error workflows | present | `error_workflows::*` tests |
| Draft and published versions | present | by hand, two versions and history |
| Mock data for steps | present | `mock_output_applies_only_to_manual_runs_of_a_draft` |
| Variables and full version history | present | variable added and history opened by hand |
| Timezone question at setup | present | setup detected `America/Santo_Domingo` |
| Run ID in webhook error responses | field present | error bodies carry `run_id`; a failed run's ID was not exercised by hand |
| One AI step with model and memory settings | present | chatbot above |
| Save state after each step; waits resume | present | restart above, `crash::*` tests |
| Signed resume URLs | present as 64-hex single-use tokens | restart above, `links::*` tests |
| QuickJS in-process with limits | present | script tests |
| Missed-run policy | present | `missed::*` tests |
| Item counts, timing and errors per step | present | run detail by hand |
| Left for later: agents, evaluations, marketplace, distributed workers | agents are now phase 2 | `plan/AGENTS.md` |

The n8n performance comparison was not rerun.

## Defects

No critical or high defect was found.

### D-05 (medium): unknown step parameter keys are accepted

- Reproduce: give a `logic.set` step `"params": {"bogus": 1}` and run
  `ironpipe validate`. It prints "Valid workflow", exit 0.
- Expected: rejected, as `docs/guide/troubleshooting.md` says.
- File: `crates/core/src/validate.rs`.

### D-17 (medium): edge buttons cannot be clicked next to a selected step

- Reproduce: connect two steps, click one of them, hover the connection and
  click **Delete the connection** or **Insert a step**. The connection's own
  hit area covers the button, so nothing happens. With no step selected both
  work.
- Workaround: click empty canvas first. Overlapping connections can cause the
  same, or show the buttons of the other connection.
- Files: `web/src/features/canvas/StepEdge.tsx`, `WorkflowCanvas.tsx` (edges
  are raised above labels on selection; cause inferred, not confirmed).

### D-19 (medium): `just check` fails intermittently on a loaded host

- Seen: attempts 1 and 2 above.
- Engine `durability`: the tests keep SQLite files under `TMPDIR` and wait
  with real 5 s deadlines. On the stalling disk they failed in 4 of 5 reruns;
  on tmpfs they passed 5 of 5. This points to disk latency. Rule 8 of
  `plan/README.md` says tests must not depend on real time passing. File:
  `crates/engine/tests/durability/harness.rs` (`wait_status`).
- Server `pages`: in attempt 2, three chat tests got an empty reply or
  `error=send_failed`. 140 later runs did not reproduce it. **The cause is
  unknown**, so a product fault under load is not ruled out. A guess, not
  tested: the 250 ms wall-clock limit on the reply expression. File:
  `crates/server/tests/pages/chat.rs` (lines 190, 740 and 803).
- CI passed on the same commit.

### Low defects

All were reproduced on this build.

| ID | Problem and reproduction | File hints |
| --- | --- | --- |
| D-06 | `GET /favicon.ico` returns 404, a console error in the app | `web/index.html`, server assets |
| D-07 | Public form loads no bundled font (`document.fonts` is empty) | `crates/server/src/pages/layout.rs` |
| D-08 | Public page titles are 22 px at 390 px; the title token is 26 px | same file, `max-width: 480px` |
| D-09 | Editor **Test run** and **Publish** are 28 px high and inspector tabs 25 px; buttons should be 34 px | `EditorWorkspace.tsx`, `ui/button.tsx`, `ui/tabs.tsx` |
| D-10 | `check-docs.mjs` fails without `markdownlint`, which `README.md` does not list as a prerequisite | `README.md` |
| D-11 | Hints say "milliseconds" beside a selector set to seconds or hours (HTTP timeout, Approval timeout, Schedule interval) | `action/http.rs`, `triggers/schedule.rs`, `logic/approval.rs`, `logic/wait.rs` in `crates/nodes/src` |
| D-12 | The data viewer says "1 items" | `web/src/features/data-viewer/DataViewer.tsx` |
| D-13 | `bun audit`: 2 high and 7 moderate advisories in `css-what` and `domutils`, reached through the dev dependency `@preact/preset-vite` (build time) | `web/package.json`, `bun.lock` |
| D-14 | At 390 px, the Workflows and Runs tables need sideways scrolling to show their last columns | `ui/table.tsx`, `pages/workflows/index.tsx`, `features/run-detail/RunListPage.tsx` |
| D-15 | With a step selected, **Publish** and **Test step** are both primary buttons; DESIGN.md allows one per view | `EditorWorkspace.tsx`, `features/inspector/Inspector.tsx` |
| D-16 | On Approval, the `approved` and `timeout` labels sit 1 px apart and read as one block (measured; needs a visual check) | `features/canvas/StepEdge.tsx`, `StepNode.tsx` |
| D-18 | After **Deactivate**, Version history says the draft has unpublished changes although it matches the last version | `web/src/features/versions/diff.ts` (`hasUnpublishedChanges`) |

## Not tested

- The visual review of the screenshots.
- Real AI, Telegram or internet services; only local mocks.
- Browsers other than Chromium, real phones, screen readers, zoom.
- ARM64, macOS, Windows, and the systemd unit under systemd.
- The one-hour load test, the n8n comparison, node dragging speed, and local
  fuzzing.
- A published phase 2 feature of any kind.

## Open points for the user

1. Decide whether D-19 needs a fix task before release. It can fail the
   required check, and one of its causes is unknown.
2. Decide which of D-05, D-17 and the low defects to fix.
3. The webhook latency miss on disk still needs the durability decision in
   `docs/performance.md`.

## Evidence for every acceptance item

"Not verified" includes items where tests pass but do not prove the whole
sentence ("every", "each"). Rust test names passed in attempts 3 and 4; web test files
are under `web/src`.

| Item | Acceptance item | Result | Evidence |
| --- | --- | --- | --- |
| 01.1 | `just check` passes on a clean clone. | Pass | `just check` from the clean clone: exit 0 on attempts 3 and 4 (4 with no overrides); attempts 1 and 2 exited 101, see Automated checks |
| 01.2 | Every module and route named above exists and is wired. | Pass | Scaffold routes, services, `pages`, `ops` and CLI modules present and referenced (`ls`/`grep`); the nine phase 1 crates, plus the phase 2 `knowledge` crate |
| 01.3 | `cargo run -p ironpipe-cli -- --version` prints a version. | Pass | `cargo run -p ironpipe-cli -- --version` printed `ironpipe 0.1.0`, exit 0 |
| 01.4 | The dependency direction in the architecture file is respected. | Pass | `crates_depend_only_downwards` |
| 01.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 02.1 | The example in the architecture file parses and round-trips with the same meaning. | Pass | `the_architecture_example_parses_and_round_trips` |
| 02.2 | Every validation rule has a passing and a failing test. | Not verified | Rule tests exist (`known_types_and_versions`, `no_cycles`, `retry_limits`, `trigger_rules`); a passing and failing case for every rule was not audited. Unknown `params` keys are still accepted (D-05) |
| 02.3 | Property tests show that random invalid JSON never panics. | Pass | `random_text_never_panics`, `damaged_workflows_never_panic` |
| 02.4 | The fakes pass the conformance suite. | Pass | `memory_store_conforms` |
| 02.5 | No type prints a credential value through `Debug` or `Display`. | Pass | `secrets_never_print`, `debug_output_redacts_the_key` |
| 02.6 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 03.1 | Infinite loops, huge allocations, deep recursion, and huge output end with a clear error, and the next script works. | Pass | `infinite_loop_regex_and_promise_jobs_timeout_and_recover`, `memory_recursion_and_output_limits_recover` |
| 03.2 | Tests prove that files, network, process, and environment are unreachable. | Pass | `sandbox_blocks_files_network_process_and_modules`, `injection::expression_and_script_sandboxes_have_no_process_file_or_network_access`; environment access not checked separately by hand |
| 03.3 | Two concurrent scripts cannot see each other's globals. | Pass | `concurrent_scripts_are_isolated` |
| 03.4 | A benchmark covers a small expression and a script over 1,000 items. | Pass | `crates/script/benches/script_bench.rs` has `small_expression` and `script_1000_items`; compiled by Clippy `--all-targets`, not run |
| 03.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 04.1 | The conformance suite passes on a temporary file database. | Pass | `conforms_to_store_suite` (`crates/store/tests/sqlite.rs`) |
| 04.2 | A test with 50 concurrent writers finishes without lock errors. | Pass | `fifty_concurrent_writers_finish_without_lock_errors` |
| 04.3 | Data survives reopening after an abrupt drop. | Pass | `data_survives_abrupt_drop_and_reopen` |
| 04.4 | Query plans for the main lists use indexes. | Pass | `query_plans_use_indexes` |
| 04.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 05.1 | Tests cover linear, branching, joining, diamond, skipped, disabled, and multi-trigger graphs. | Pass | `graphs::linear_run_passes_items_along`, `graphs::a_diamond_runs_its_join_once`, `graphs::a_disabled_step_passes_its_main_input_through`, `graphs::a_run_follows_only_the_chosen_trigger` |
| 05.2 | Property tests on random graphs show that every run ends and no step runs twice without a retry. | Pass | `properties::every_run_ends_and_no_step_runs_twice` |
| 05.3 | Retry and timeout tests use paused time. | Pass | `time::*` tests such as `time::fixed_backoff_waits_between_attempts` |
| 05.4 | A credential value echoed by a step is stored redacted. | Pass | `redaction::an_echoed_credential_is_stored_redacted_everywhere` |
| 05.5 | The final state matches the sequence of events. | Pass | `graphs::the_event_stream_replays_to_the_stored_state` |
| 05.6 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 06.1 | Each step has tests for normal, empty, missing-field, and wrong-type input. | Not verified | Unit tests exist for If, Filter, Merge, Set, Switch, Stop and Wait; the four cases for every step were not audited |
| 06.2 | Comparisons never silently convert types; the error says how to fix it. | Pass | `conditions::tests::equals_and_not_equals_strict_types`; error wording not reviewed by hand |
| 06.3 | Dot paths such as `__proto__` cannot change object prototypes when data reaches scripts. | Pass | `conditions::tests::dot_path_rejects_prototype_keys`, `logic::set::tests::rejects_proto_pollution_and_empty_or_wrong_types`, `proto_and_constructor_keys_stay_plain_data` |
| 06.4 | Descriptor snapshots are committed. | Pass | `logic::*::tests::descriptor_snapshot` tests and `snapshots/` directories |
| 06.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 07.1 | Both modes are tested through the node context, including errors and empty input. | Pass | `action::script::tests::all_mode_runs_once_with_every_item_and_accepts_both_output_shapes`, `action::script::tests::each_mode_runs_per_item_in_order`, `action::script::tests::empty_input_returns_no_items_in_both_modes_without_running_code` |
| 07.2 | Returning a number, text, null, or a nested array gives a clear error. | Pass | `action::script::tests::invalid_return_values_name_the_received_type_and_an_example` |
| 07.3 | Script errors include the line number. | Pass | `action::script::tests::script_errors_keep_their_line_number` |
| 07.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 08.1 | Tests use a local mock server and cover every body type, authentication type, retry class, and limit. | Pass | `action::http::tests::every_body_type_is_encoded`, `action::http::tests::every_authentication_type_sets_its_header`, `action::http::tests::statuses_mark_retry_classes_and_respect_retry_after`, `action::http::tests::timeout_and_response_size_limits_fail_with_clear_errors` |
| 08.2 | Blocking tests cover IPv4, IPv6, mapped addresses, and a redirect to a private address. | Pass | `action::http::tests::blocking_classifies_ipv4_ipv6_mapped_and_embedded_addresses`, `action::http::tests::blocking_client_blocks_a_redirect_target_before_connecting` |
| 08.3 | cURL parsing has table tests with quotes and line continuations. | Pass | `action::http::tests::curl_import_handles_quotes_escapes_and_line_continuations` |
| 08.4 | Errors never include authorization headers. | Pass | `action::http::tests::credential_problems_are_reported_without_values`, `secrets::known_secrets_never_appear_in_database_logs_exports_or_backups` |
| 08.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 09.1 | A mock server covers success, streaming, malformed chunks, rate limits, cancellation, and wrong keys. | Pass | `crates/ai/tests`: `malformed_stream_chunks_return_protocol_errors`, `rate_limits_are_retryable_and_keep_retry_after`, `cancellation_during_a_stream_stops_and_reports_cancelled`, `wrong_key_is_non_retryable_and_never_leaks_the_key` |
| 09.2 | Sessions and workflows never see each other's memory. | Pass | `memory_loads_and_saves_per_session_without_crossing_sessions_or_workflows`; a second chat visitor saw only its own history |
| 09.3 | Failed structured output shows the validation problem. | Pass | `structured_failure_after_repair_saves_no_memory_and_shows_the_problem` |
| 09.4 | No test needs a real model. An optional manual test for Ollama is documented. | Pass | Suite passed against mocks; `crates/ai/examples/ollama.rs` documents the manual check (not run) |
| 09.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 10.1 | A component gallery route, available only in development, shows all components and states. | Pass | Opened `/gallery` under the Vite dev server: buttons, fields, statuses, overlays, tabs, table, empty, loading and error states; it imports every `components/ui` file directly or through a wrapper. Route is registered only under `import.meta.env.DEV` |
| 10.2 | Automated accessibility checks pass in both themes. | Pass | `07-a11y.spec.ts` (every app and public page, both themes) passed in all 5 e2e runs |
| 10.3 | Keyboard-only use works for menus, dialogs, and the command menu. | Pass | `src/components/ui/dropdown-menu.test.tsx`, `src/components/app/screens.test.tsx`, e2e keyboard test |
| 10.4 | API types cover every route and event in the architecture file. | Pass | Compared `web/src/lib/api/client.ts` and `events.ts` with the architecture route table route by route, and the 8 `RunEventKind` variants with `types.ts`; `last_run` is now sent (D-04 fixed) |
| 10.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 11.1 | Tests stop the engine at every save point and check the result after a restart. | Pass | `crash::stopping_the_engine_at_every_save_point_recovers_to_the_same_result` |
| 11.2 | 100 concurrent resumes of one token continue the run once. | Pass | `resume::one_hundred_concurrent_resumes_continue_the_run_once` |
| 11.3 | An interrupted HTTP step is not repeated; an interrupted Set step is. | Pass | `recovery::an_interrupted_http_step_is_not_repeated`, `recovery::an_interrupted_set_step_runs_again` |
| 11.4 | A parent and child both waiting survive a restart. | Pass | `subworkflows::a_parent_and_child_both_waiting_survive_a_restart` |
| 11.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 12.1 | End-to-end command tests cover every exit code. | Pass | Codes 0, 1, 2, 3, 4 and 130 each tested: `hello_runs_offline_with_stable_json_shape`, `failed_run_exits_1_with_error_in_run_report`, `wrong_usage_exits_2`, `invalid_workflow_exits_3_with_json_and_human_errors`, `missing_credentials_file_is_a_local_error_exit_4`, `ctrl_c_cancels_a_running_workflow_with_exit_130` |
| 12.2 | `--json` output has a documented, stable shape. | Pass | `runs::hello_runs_offline_with_stable_json_shape`; `docs/guide/cli.md` |
| 12.3 | All three examples pass validation, and the first two run offline. | Pass | All 9 `examples/*.json` validate; `hello` and `branching` ran offline |
| 12.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 13.1 | Tests cover setup races, wrong passwords, expired sessions, revoked tokens, and requests from other origins. | Pass | `setup::concurrent_setup_succeeds_only_once`, `auth::expired_sessions_are_rejected_and_removed`, `auth::guessed_session_and_api_tokens_are_rejected_with_one_error`, `security::cookie_requests_changing_data_need_a_matching_origin` |
| 13.2 | Every `/api` route is private unless listed as public. A test checks the whole router. | Pass | `security::every_api_route_is_private_unless_public` |
| 13.3 | Key and database files have private permissions. | Pass | `ironpipe doctor`: directory 700, database and key 600 |
| 13.4 | Swapping two encrypted values in the database makes decryption fail. | Pass | `secrets::swapping_two_encrypted_values_makes_decryption_fail` |
| 13.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 14.1 | API tests cover the whole life of a workflow and each error code. | Not verified | `lifecycle::workflow_life_cycle` and `errors::*` pass; coverage of each error code not audited |
| 14.2 | Two concurrent saves with one revision give one success and one conflict. | Pass | `concurrency::concurrent_saves_give_one_success_and_one_conflict`, `concurrency::concurrent_saves_conflict_on_sqlite_too` |
| 14.3 | An archived workflow has no active triggers. | Pass | `lifecycle::archived_workflow_loses_its_active_triggers` |
| 14.4 | An exported workflow can be imported and published after connecting credentials. | Pass | `export_import_publish_round_trip_replaces_used_paths`; by hand: imported `support-chatbot.json`, chose the AI credential, published, and the chat replied |
| 14.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 15.1 | A client that disconnects and reconnects ends with the correct final state. | Pass | `events::reconnecting_after_a_disconnect_ends_with_the_final_state` |
| 15.2 | A finished run's event stream gives a snapshot and closes. | Pass | `events::finished_run_stream_gives_a_snapshot_and_closes` |
| 15.3 | Deleting an active run returns a conflict. | Pass | `runs::deleting_and_cancelling_runs` |
| 15.4 | Expression preview cannot read credentials. | Pass | `tools::expression_preview_cannot_read_credentials` |
| 15.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 16.1 | Tests search every response and log for a known secret and find nothing. | Pass | `credentials::no_response_or_log_contains_a_known_secret`; the entered API key was not in the page HTML |
| 16.2 | Invalid settings are rejected without a partial save. | Pass | `settings::invalid_settings_are_rejected_without_a_partial_save` |
| 16.3 | Each credential type with a connection test has a passing and a failing case against a mock server. | Pass | The two testable types, `ai` and `telegram`: `ai_connection_test_and_model_list_use_the_mock_server` (pass, 401, unreachable), `telegram_test_passes_against_a_mock_server`, `telegram_test_fails_with_a_safe_message_against_a_mock_server` |
| 16.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 17.1 | State logic has unit tests, including undo across every operation. | Not verified | `src/features/editor-state/editor-state.test.ts` (42 tests) passes; undo for every operation not audited |
| 17.2 | 200 nodes can be panned and dragged smoothly; record the measurement. | Not verified | `perf.mjs canvas`: 250 nodes pan/zoom 60 FPS, load 493 ms, select 459 ms; dragging was not measured |
| 17.3 | Every canvas operation works with only the keyboard. | Not verified | e2e keyboard test (add, rename, move, disable, connect, duplicate, delete, undo, run) passed 5/5; not every canvas operation |
| 17.4 | Searching for http lists HTTP Request first. | Pass | By hand: searching `http` listed HTTP Request first, then Respond and Webhook |
| 17.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 18.1 | A test renders a form for every parameter kind and saves valid parameters. | Pass | `Inspector.test.tsx`: renders every parameter kind and saves the documented shapes |
| 18.2 | Hidden fields do not block saving. | Pass | `Inspector.test.tsx`: does not let hidden fields block saving or testing |
| 18.3 | 10,000 items stay responsive. | Pass | `DataViewer.test.tsx`: draws only the rows on screen for 10,000 items, in every view |
| 18.4 | Labels, hints, and errors are linked for screen readers. | Pass | `Inspector.test.tsx`: links labels, hints, and errors, and validates on blur. Some hints give the wrong unit (D-11) |
| 18.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 19.1 | Component tests cover empty, loading, error, and long lists. | Pass | `workflows.test.tsx` loading, empty, error and long list tests; by hand the last run showed `Failed` (D-04 fixed) |
| 19.2 | Invalid files show their problems and create nothing. | Pass | By hand: invalid file showed `missing field type_version (nodes[0])`; `workflows.test.tsx` checks nothing is created |
| 19.3 | Restore warns when the draft has unpublished changes. | Pass | `versions.test.tsx`: warns before restoring over unpublished changes |
| 19.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 20.1 | Tests cover each response mode, authentication type, body type, and limit. | Pass | Modes: `immediate_mode_returns_202_and_starts_the_run`, `last_step_mode_returns_the_last_output`, `respond_step_supports_every_body_kind`. Auth: `basic_authentication_rejects_missing_and_wrong_credentials`, `header_token_authentication_checks_and_removes_the_header`, `hmac_authentication_verifies_the_raw_body`, `none_authentication_accepts_requests_without_credentials`. Bodies and limits: `parses_json_form_text_and_empty_bodies`, `oversized_bodies_use_the_shared_error_format`, `rate_limit_is_per_path_and_resets_after_the_window`, `wait_limit_returns_202_with_run_id` |
| 20.2 | Publishing or unpublishing takes effect immediately. | Pass | `modes::publishing_and_unpublishing_take_effect_immediately`; by hand publish served 200 at once |
| 20.3 | If a run ends without responding, the caller gets a clear response instead of a timeout. | Pass | `modes::run_ending_without_a_response_gives_a_clear_error` |
| 20.4 | HMAC tests include a changed body and a missing signature. | Pass | `hmac_authentication_verifies_the_raw_body` sends a missing signature, a changed body and a re-spaced body; each returns 401 |
| 20.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 21.1 | Fake clock tests cover both daylight saving changes, leap days, restarts, and clock jumps. | Pass | `dst::spring_forward_skipped_time_runs_once_at_the_next_valid_time`, `dst::fall_back_repeated_time_runs_once`, `dst::leap_day_fires_on_the_day`, `restart::restart_applies_the_missed_run_policy`, `missed::clock_jump_backward_does_not_repeat_a_fire` |
| 21.2 | 1,000 schedules use almost no processor time while idle; record the measurement. | Pass | `a_thousand_idle_schedules_sleep_until_the_next_event`: 0 CPU ticks over 1.2 s with 1,000 schedules |
| 21.3 | Intervals do not drift. | Pass | `fires::interval_fires_without_drift_and_passes_the_scheduled_time` |
| 21.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 22.1 | Script injection tests cover every field, title, option, and chat message. | Pass | `form_renders_every_field_type_and_escapes_all_owner_text` (title, description, labels, placeholders, options, messages), `chat_page_history_escaping_sessions_and_new_conversation` (welcome and visitor messages; the chat trigger has no title setting) |
| 22.2 | Pages pass accessibility checks and work at 360px wide. | Pass | `07-a11y.spec.ts` passed; by hand no horizontal overflow at 360 px on the form, chat password, chat with a long message, used and unknown link pages |
| 22.3 | Refreshing after submission does not submit again. | Pass | By hand: reload after submit kept the confirmation and added no run |
| 22.4 | One visitor cannot read another session. | Pass | `chat::chat_page_history_escaping_sessions_and_new_conversation`; second visitor saw only its own messages |
| 22.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 23.1 | Tests prove that error workflows cannot loop. | Pass | `error_workflows::failing_error_workflow_cannot_loop`, `error_workflows::failures_of_two_error_workflows_cannot_loop_through_each_other` |
| 23.2 | Child errors name the child run and step. | Pass | `run_workflow::child_failure_names_the_child_run_and_step` |
| 23.3 | Per-item results keep the input order. | Pass | `run_workflow::per_item_results_keep_input_order_when_children_finish_out_of_order` |
| 23.4 | Continuing without waiting still links the parent and child runs. | Pass | `run_workflow::continuing_without_waiting_links_parent_and_child_runs` |
| 23.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 24.1 | Every wait type survives a restart. | Pass | `every_wait_type_survives_a_restart_and_due_timers_wake_after_it`; approval restart done by hand |
| 24.2 | Opening an approval link 10 times changes nothing; submitting it twice acts once. | Pass | `links::approval_get_ten_times_changes_nothing_and_submit_twice_acts_once`; by hand 10 GETs, approve once, reuse 410 |
| 24.3 | Unknown and used tokens reveal nothing about the workflow. | Pass | `links::unknown_and_used_tokens_reveal_nothing_about_the_workflow`; by hand both pages were generic |
| 24.4 | 10,000 waiting timers do not delay a due one noticeably; record the measurement. | Pass | `ten_thousand_waiting_timers_do_not_delay_a_due_one`: 2.3 ms alone, 4.6 ms with 10,000 waiting |
| 24.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 25.1 | A mock Telegram server covers duplicates, restarts, rate limits, wrong tokens, and conflicts. | Pass | `tests::duplicate_updates_do_not_start_duplicate_runs`, `tests::restart_resumes_from_the_saved_offset_and_ignores_redelivery`, `tests::rate_limits_wait_before_retrying`, `tests::webhook_and_second_poller_conflicts_are_explained` |
| 25.2 | Bot tokens never appear in errors or logs, including request URLs. | Pass | `tests::wrong_tokens_log_a_clear_error_without_the_token`; request URL handling covered by the same suite, not inspected |
| 25.3 | Unpublishing the last workflow stops the poller. | Pass | `tests::unpublishing_the_last_workflow_stops_the_poller` |
| 25.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 26.1 | Suggestions list only steps that come before the current one. | Pass | `ExpressionEditor.test.tsx`: suggests only steps before the current one and their real fields |
| 26.2 | Field names with spaces or quotes produce valid expressions. | Pass | `paths.test.ts`: uses dots for identifiers and quoted brackets otherwise |
| 26.3 | Fast typing sends few preview requests, and old replies never replace new ones. | Pass | `ExpressionEditor.test.tsx`: debounces fast typing into few preview requests; ignores an older reply that arrives after a newer one |
| 26.4 | The keyboard can always leave the editor, and the page says how. | Pass | `ExpressionEditor.test.tsx`: leaves the editor with Escape / with Tab |
| 26.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 27.1 | Tests cover a lost connection during a save and a run. | Pass | `editor.test.tsx`: lost connection while saving, and reconnects after losing the connection during a run |
| 27.2 | Two tabs editing one workflow never overwrite each other silently. | Pass | `editor.test.tsx`: never lets a second tab overwrite silently |
| 27.3 | Undo still works after automatic saves. | Pass | `autosave.test.ts`: waits for a pause, then saves and keeps undo working |
| 27.4 | The live view matches the run detail after every run. | Pass | `editor.test.tsx`: reconciles the live view with the run detail |
| 27.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 28.1 | Filters survive a refresh and the back button. | Pass | `runs.test.tsx` calls `router.history.back()` and checks the filters return |
| 28.2 | Runs open with the workflow version they used, even if the draft changed. | Pass | `runs.test.tsx`: opens the version the run used even after the draft changed |
| 28.3 | Lists with 10,000 runs load by page. | Pass | `runs.test.tsx`: loads 10,000 runs by page |
| 28.4 | The screens work on phones. | Not verified | At 390 px no page overflows; the Workflows and Runs tables scroll sideways inside their container, so Updated, Actions, Workflow, Trigger and Mode are off screen until scrolled (D-14). Images not reviewed by the author |
| 28.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 29.1 | Browser tests confirm that stored secrets never reach the page. | Not verified | No browser (e2e) spec checks this. `credentials.test.tsx` (jsdom) passes, and by hand in Chromium the saved key was not in the page HTML |
| 29.2 | Deleting a used credential names the affected workflows. | Pass | By hand: delete dialog said `Used by Support chatbot` |
| 29.3 | Unsaved settings are protected when leaving the page. | Pass | `settings.test.tsx`: protects unsaved settings from leaving the page |
| 29.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 30.1 | `just e2e` passes 5 times in a row without retries. | Pass | 5 consecutive `just e2e` runs, 46 of 46 each, exit 0, no flaky or retried tests |
| 30.2 | Tests need no internet and can run in parallel. | Pass | e2e sources use only `127.0.0.1` and `localhost`; `fullyParallel` with default workers |
| 30.3 | App bugs found here are reported to the orchestrator, not hidden by changing the test. | Not verified | Historical process item; the earlier editor race was not fixed or hidden in the test |
| 30.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 31.1 | Every finding has a severity, a reproduction, and a fix or a written reason for accepting it. | Pass | `docs/security.md`: F-01 to F-03 fixed, A-01 to A-08 with reasons for accepting |
| 31.2 | No critical or high finding stays open. | Pass | No critical or high finding listed in `docs/security.md`; `cargo audit` shows only RUSTSEC-2026-0543 and 0555 (accepted, A-01) |
| 31.3 | Every fix has a regression test. | Pass | `auth::public_state_changing_routes_reject_foreign_origins`, `resource::public_webhook_requests_time_out_on_a_stalled_body`, `resource::webhook_rate_limit_table_stays_bounded_across_clients` |
| 31.4 | Fuzz targets run in CI for a short, fixed time. | Pass | CI run 52063732137 on `fca7d57`: `check` and `fuzz` jobs succeeded |
| 31.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 32.1 | Targets: idle memory under 60 MB, webhook with script under 15 ms median, startup under 500 ms, and binary under 50 MB. Report honestly if one is missed. | Pass | Targets measured and the misses reported (see Performance): memory and size met, webhook median missed, cold start missed in 1 of 3 runs |
| 32.2 | Memory is stable during the long test. | Not verified | One-hour load test not rerun; `benches/results/load-1h.json` is the earlier record |
| 32.3 | Results include hardware, versions, commands, and raw numbers. | Pass | `docs/performance.md` and `benches/results/*.json` |
| 32.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 33.1 | Every command in the docs was run, and every example passes validation in CI. | Not verified | Main CLI commands run here; not every documented command. 9 examples validate in `just check` |
| 33.2 | Links are checked automatically. | Pass | `just check`: `Documentation checks passed: 224 local links in 58 files` |
| 33.3 | Markdown passes markdownlint. | Pass | `just check`: markdownlint clean |
| 33.4 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 34.1 | A backup taken during active runs restores to a working app. | Pass | `backup_restore::backup_during_active_runs_restores_to_a_working_app`; by hand backup, restore, sign-in (no active run) |
| 34.2 | Restore refuses to overwrite data without confirmation. | Pass | By hand: restore without `--yes` exit 1, data unchanged |
| 34.3 | Metrics and logs contain no workflow data or secrets. | Pass | `monitoring::metrics_are_off_by_default_and_never_expose_workflow_data_or_secrets`, `monitoring::failed_requests_and_run_errors_do_not_log_workflow_data_or_secrets` |
| 34.4 | Retention does not noticeably slow active runs. | Pass | `retention::retention_does_not_noticeably_slow_an_active_run` |
| 34.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
| 35.1 | The Linux binary and container start from nothing and complete setup. | Pass | `smoke-binary.mjs` on the release binary and `smoke-container.mjs` on an image built from the base commit (`linux/amd64`): setup and a workflow run |
| 35.2 | Data survives replacing the container. | Pass | `smoke-container.mjs`: owner, workflow and runs survived replacing the container |
| 35.3 | An upgrade from a database created by an earlier build works. | Pass | `smoke-binary.mjs --upgrade-from` a build of `805280e`: schema v1 to v3, pre-migration backup written, old data readable |
| 35.4 | Platforms that could not be tested are listed as untested. | Pass | `packaging/README.md` lists ARM64 Linux, both macOS targets and Windows as untested |
| 35.5 | Everything in the definition of done in `plan/README.md` is met. | Not verified | `just check` exit 0 (includes `missing_docs` under `-D warnings`); branch ownership and reviewer approval of the original task not re-verified |
