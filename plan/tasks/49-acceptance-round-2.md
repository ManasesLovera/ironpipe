# Task 49: Final acceptance round 2

Confirm that the whole app, including agents, matches the plan and the user's request.

| Field | Value |
| --- | --- |
| Branch | `docs/49-acceptance` |
| Wave | 19 |
| Depends on | 48 |
| Unblocks | 50 |

Read `plan/README.md`, `plan/ARCHITECTURE.md`, `plan/AGENTS.md`, `DESIGN.md`, and the
existing `plan/ACCEPTANCE.md` before starting.

## Owned files

`plan/ACCEPTANCE.md`

## Build

- **Clean start:** Clone the repository fresh under `~/.cache/ironpipe-orch/`, build
  from the documented steps, and follow only the user documentation. Never use the
  main checkout's build directory for the clean build and never touch the user's
  dev instance on ports 7878/5173.
- **Automated checks:** Run `just check` and `just e2e` from the clean clone. Run
  `just e2e` five consecutive times if time permits and record every result,
  including any flake.
- **Re-verify every acceptance item:** Review every acceptance item in every task
  file, including task 38 (full name and email at setup and editable profile) and
  tasks 39 to 48, and record evidence (commands, HTTP results, or observations).
- **Manual agent flows:** With a local mock AI provider and mock Exa/Meta where
  needed, exercise in a real browser:
  - Create an agent, choose primary and fallback models, edit instructions,
    memory, web search, tools, guardrails, budget, schedule, and channels.
  - Test chat streaming, sessions monitoring, knowledge uploads (.md, .txt, .csv,
    .docx, .xlsx), a workflow tool call, guardrail block, budget block, and
    fallback.
  - Public chat page (public and password), widget embed, OpenAI-compatible JSON
    and streaming API.
  - Meta webhook verification/signature/dedupe/reply against a local mock Graph API
    and the WhatsApp Web QR pairing UI state with a fake or recorded transport.
  - Restart the server and confirm agents, sessions, knowledge, schedule state, and
    stored WhatsApp session files persist.
  - Record which things were not tested live (real provider keys, real Meta
    accounts, real WhatsApp phone pairing) and why.
- **Design review:** Review every new screen (agent list, builder tabs, test chat,
  public chat, widget, setup/profile) against `DESIGN.md` in both themes at
  desktop and phone sizes. Also compare the result with `RESEARCH.md` decisions.
- **Defect list:** List defects by severity with reproduction steps and file hints.
  The orchestrator creates fix tasks and repeats this task until no critical or
  high defect is open. Stop and report instead of editing code outside the owned
  file.

## Acceptance

- `just check` and `just e2e` pass from the clean clone; repeated e2e results are
  recorded.
- Every acceptance item in tasks 01 to 48 is re-checked with evidence; no critical
  or high defect is open and remaining ones are listed for the user.
- No placeholder text, mock data, or unfinished screen is left in the release
  build.
- The report clearly separates what was tested from what was not.
- Everything in the definition of done in `plan/README.md` is met.
