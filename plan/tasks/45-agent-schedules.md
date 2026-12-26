# Task 45: Agent schedules

Run agents on a cron schedule with a prompt.

| Field | Value |
| --- | --- |
| Branch | `feat/45-agent-schedules` |
| Wave | 15 |
| Depends on | 42 |
| Unblocks | 48 |

Read `plan/README.md`, `plan/AGENTS.md` ("Schedule" and "Agent shapes"), and
`crates/server/src/services/scheduler.rs` before starting.

## Owned files

`crates/server/src/services/agent_scheduler.rs`, `crates/server/src/services/mod.rs`,
`crates/server/src/agents/mod.rs` (runtime accessor only if missing),
`crates/server/src/state.rs` (only if a handle is needed),
`crates/server/tests/agents_schedule/**`

Do not edit web, core, store, ai, or other plan files. Schedule validation in the
agent API is already part of task 42.

## Build

- **Service:** Add `services/agent_scheduler.rs` and start it from `services/mod.rs`.
  It watches agents whose schedule is enabled and runs them in the workspace
  timezone using five-field cron expressions from `ironpipe_triggers::schedule`.
  Model the loop on the existing workflow scheduler and use the injected clock so
  tests control time; subscribe to the agent change broadcast so edits apply
  without a restart.
- **Due times:** On startup load the enabled schedules and their stored last fire
  times; times missed while stopped are skipped (no catch-up). Sleep until the
  nearest next fire time; a fire at most 60 seconds late counts as on time and runs.
  Save the fire time before starting the turn so a restart never repeats it.
- **Turn:** A fire starts a turn with the schedule `prompt` as the user input in a
  new session with channel `schedule` and session key
  `schedule:{agent_id}:{fire_ms}`, then stores the reply for monitoring. Schedules
  obey memory, knowledge, tools, guardrails, and budget from the agent runtime and
  never send to external channels. A failed turn is logged without secrets and
  must not stop the loop.
- **Tests:** Use paused time, a fake clock, the real store, and a local mock AI
  server. Cover next-time calculation, disabled and invalid schedules skipped,
  editing a schedule, startup skipping missed times, on-time grace, saving last
  fired time, no duplicate run across a simulated restart, the exact session key
  and stored messages, prompt handling, and a failing turn not stopping later
  runs.

## Acceptance

- Enabled agents run at their cron times in the workspace timezone, store their
  results under the schedule session, save their last fire time, and are skipped
  while disabled and after downtime.
- Agent changes apply without a restart; tests use no real time passing and no
  network.
- `cargo test` for the server crate, Clippy with warnings as errors, and `just check`
  pass. Everything in the definition of done in `plan/README.md` is met.
