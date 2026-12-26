# Task 48: Agent end-to-end tests and documentation

Cover the new agent features in browser tests and document every part for users.

| Field | Value |
| --- | --- |
| Branch | `feat/48-agents-e2e-docs` |
| Wave | 18 |
| Depends on | 43, 44, 45, 46, 47 |
| Unblocks | 49 |

Read `plan/README.md`, `plan/AGENTS.md`, `DESIGN.md`, the user docs under `docs/`, and
the existing e2e support helpers and specs before starting.

## Owned files

`e2e/**`, `docs/**`, `examples/**`, `justfile` (only if a docs or e2e recipe needs
the new docs), `.github/pr-assets/48/**` (not needed)

Do not edit `README.md`, `CHANGELOG.md`, Rust, or web application code unless a
test reveals a defect; report defects instead of changing other tasks' files.

## Build

- **E2E support:** Extend the Playwright support server/helpers so a test can run
  the real binary against a temp data directory with a local mock AI HTTP server,
  data for credentials, and a mock Graph API when needed. No test uses the real
  internet or a real provider. Keep tests deterministic and stop all servers.
- **Browser scenarios:** Add a spec (or specs) covering:
  - Create an agent in the builder, pick a mock model, edit instructions, and
    save; reload and see saved values.
  - Test chat streaming through the panel; model and token usage shown.
  - Knowledge upload of a `.txt`/`.md` and a `.csv` file; delete a file.
  - A workflow tool: the mock provider returns a tool call, the server runs a
    published workflow, and the final answer uses its result.
  - Fallback: first provider endpoint returns 503 and the fallback answers.
  - Guardrail blocked keyword blocks a message and budget exceeded blocks a later
    message, both visible in the transcript.
  - Sessions tab shows sessions, transcript, tool details, and delete works.
  - Public chat page streams a reply, shows history after reload, and the widget
    opens its panel when embedded (including an allowed origin case).
  - OpenAI-compatible API via HTTP with an API token returns JSON and streamed
    chunks; wrong token returns 401.
  - WhatsApp Web pairing panel shows pairing state and QR from a controlled fake
    endpoint if the service exposes one for tests; otherwise cover the status view
    with an API mock and note the live path as untested. Meta webhooks are covered
    by server tests; do not call Meta.
  - Setup asks for full name and email and Settings shows the profile.
- **User documentation:** Add `docs/guide/agents.md` (and update the guide index)
  covering:
  - What agents are and how they differ from workflows.
  - Creating an agent and choosing any OpenAI-compatible provider, model lists,
    manual model names, and ordered fallbacks, with copyable base URL presets for
    OpenAI, Anthropic-compatible, Gemini OpenAI-compatible, OpenRouter, Groq,
    Mistral, and Ollama where accurate.
  - Instructions, memory, knowledge formats and limits, tools and workflow tools,
    web search with Exa, every guardrail rule, budgets and token estimates, and
    schedules (cron, timezone, missed runs).
  - Channels: web page and access modes, embeddable widget snippet and allowed
    origins, OpenAI-compatible API base URL with curl JSON and streaming examples
    and API-token creation, WhatsApp Cloud API and Instagram Messaging setup with
    webhook verify tokens, signatures, and Graph API credentials, and WhatsApp Web
    QR pairing with a clear unofficial-client/account-suspension warning.
  - Sessions monitoring and data retention, security limits, and what is untested
    live (real Meta accounts, real WhatsApp Web scanning, real providers).
- **Reference updates:** Add the agent API routes to `docs/guide/api.md` or a linked
  reference page, update `docs/guide/getting-started.md` if setup fields are shown
  there, and keep links and Markdown lint passing under `just docs` / `just check`.
  Add one small example workflow used as a tool if it helps the guide and keep
  examples valid.
- **Review:** Walk the docs against the real UI and API and correct mismatches.

## Acceptance

- The new Playwright specs pass under `just e2e` without network access and fail
  for the right reason if a feature regresses.
- Documentation covers every feature in `plan/AGENTS.md` and the user request,
  uses accurate names and limits, and passes the documentation checks.
- No skipped or weakened existing test; no placeholder text; no secrets in docs.
- `just check` and `just e2e` pass. Everything in the definition of done in
  `plan/README.md` is met.
