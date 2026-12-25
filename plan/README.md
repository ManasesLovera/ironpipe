# ironpipe implementation plan

Instructions for one orchestrator agent that builds the whole app by giving tasks to worker
agents.

## Documents

| File | Purpose |
| --- | --- |
| `plan/ARCHITECTURE.md` | Contracts: format, execution rules, traits, API, security |
| `plan/STATUS.md` | Waves, dependencies, and progress. Only the orchestrator edits it |
| `plan/tasks/` | One file per task |
| `DESIGN.md` | How the editor and public pages look and behave |
| `RESEARCH.md` | Why the product works this way |

## Prerequisites

Stable Rust, Bun, Node.js 24 (for Vitest), Git, a C compiler for QuickJS and SQLite, and `just`. On the
original machine `just` was missing on 2026-12-25; ask the user before installing it.

## Orchestrator procedure

1. Read this file, `ARCHITECTURE.md`, and `STATUS.md`. After a restart, trust `STATUS.md`
   and Git over memory.
2. If there is no Git repository, run `git init -b main` and commit the existing documents.
3. Pick every task marked `todo` whose dependencies are all `done`.
4. Start one worker per task, up to the limit the machine handles well. Start with 3 on a
   machine with 8 cores and 16 GB of memory; parallel Rust builds use a lot of both.
5. Mark each task `doing` in `STATUS.md`.
6. When a worker finishes, mark the task `review` and start a reviewer on its branch.
7. If changes are needed, send them to the same worker. After 3 failed rounds, stop, find the
   root cause, and split or rewrite the task.
8. When approved, squash merge into local `main`, run `just check`, and mark it `done`.
9. Start newly unblocked tasks right away. Waves show the order; they are not barriers,
   except for the gates below.
10. Continue until task 36 is done.

Merge one branch at a time. If `main` breaks after a merge, fix or revert it before merging
anything else. Merging into local `main` is part of this plan. Never push, publish, or create
a release without the user's approval.

### Orchestrator limits

- Do not implement tasks yourself. Small merge fixes and contract changes are the exception.
- Do not mark a task `done` based on a worker's summary. Run its checks.
- Ask the user only about product decisions, installing software, paid services, or access
  you do not have.

### Contract changes

Workers may not change `ARCHITECTURE.md` or the public API of `crates/core`. When one needs
to, it stops and reports the exact change and reason. The orchestrator then:

1. Accepts it, or proposes a way to avoid it.
2. Updates `ARCHITECTURE.md` and `crates/core` in one commit on `main`.
3. Tells every active worker what changed and asks them to rebase.
4. Notes it in the change log in `STATUS.md`.

### If the harness has a task queue

If tasks can depend on only one other task, do not queue the entire plan in advance. Queue
only tasks that are ready, with the steps coder then reviewer, and add more as they merge.

## Worker prompt

Workers cannot see the orchestrator's conversation. Replace the placeholders:

```text
You are implementing one task of ironpipe, a workflow automation app in Rust.

Repository: <repo path>
Task: plan/tasks/<task file>
Branch: <branch>, created from the current main
Worktree: ~/dev/worktrees/ironpipe/<branch>

Read plan/README.md ("Rules for workers" and "Definition of done"),
plan/ARCHITECTURE.md, and your task file completely before writing code.
For interface work, also read DESIGN.md.

Implement the whole task. Edit only files your task owns. If you need another file or a
contract change, stop and report it. Do not merge or push.

Finish with: what you built, the checks you ran and their results, any deviation from the
task, and anything still open.
```

## Review prompt

```text
Review branch <branch> of ironpipe against plan/tasks/<task file>,
plan/ARCHITECTURE.md, and the "Definition of done" in plan/README.md.

Run the checks yourself. Look for: unmet acceptance criteria, contract violations, files
outside the task's ownership, missing error handling, races, leaked secrets, weakened or
meaningless tests, and placeholder code.

Reply APPROVED, or CHANGES NEEDED with a numbered list of file, problem, and expected fix.
Leave out style preferences.
```

## Rules for workers

1. Work in your own worktree under `~/dev/worktrees/ironpipe/<branch>`.
2. Edit only the paths your task owns. Task 01 creates stubs and mounts them, so shared files
   such as `lib.rs`, routers, and manifests rarely need edits.
3. If you need a new dependency, ask the orchestrator to add it on `main`.
4. Build against traits and the `core` test kit. Do not wait for another task's code unless it
   is a listed dependency.
5. Do not use `unwrap` or `expect` outside tests, unless a comment proves it cannot fail.
6. No `unsafe` code, `todo!`, ignored tests, or silent error handling.
7. Never log or return secrets. Never put real credentials in tests.
8. Tests must not need the internet or depend on real time passing. Use local mock servers and
   paused or injected clocks.
9. User-facing text follows the writing rules in `DESIGN.md`.
10. Commits follow Conventional Commits: imperative, lowercase, under 72 characters, and
    without tool attribution.
11. Markdown follows markdownlint, including language labels on code blocks.

## Definition of done

A task is done when all of these are true:

- Every acceptance item in the task file is met and covered by a test where possible.
- `just check` passes: formatting, Clippy with warnings as errors, Rust tests, and web lint,
  type check, tests, and build.
- Public Rust items have doc comments.
- The branch contains only files the task owns.
- A reviewer approved it.

## Gates

At each gate, stop merging new work that depends on it, run the listed check on `main`, and
fix any problem first.

| Gate | After tasks | Check |
| --- | --- | --- |
| A. Contracts | 01, 02 | Workspace builds, and every trait has a working fake |
| B. Engine | 03 to 08, 11, 12 | `ironpipe run examples/branching.json` works offline |
| C. Server | 13 to 16 | Create, publish, run, and read a workflow using only the API |
| D. Editor | 10, 17 to 19, 26 to 29 | Build and run a workflow in the browser |
| E. Triggers | 20 to 25 | Every trigger starts a run, and waits survive a restart |
| F. Release | 30 to 36 | Final acceptance passes on a clean machine or container |

## Product decisions used in this plan

These are defaults chosen so work can start. Change them before their task begins.

| Decision | Default | Affects |
| --- | --- | --- |
| Audience | One owner on a self-hosted server | 13, 29 |
| First external chat channel | Telegram | 25 |
| AI providers | Any OpenAI-compatible API, including Ollama | 09 |
| Run history | Kept for 30 days | 04, 34 |
| Editor on phones | View, test, and history only | 27, 28 |
| License | Not chosen; ask the user before release | 35 |
