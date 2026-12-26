# Task 47: Agents section in the editor

Build the Agents section, builder, test chat, knowledge, sessions, and channels UI.

| Field | Value |
| --- | --- |
| Branch | `feat/47-agents-ui` |
| Wave | 17 |
| Depends on | 42, 43, 44 |
| Unblocks | 48 |

Read `plan/README.md`, `plan/AGENTS.md` (shapes, HTTP API, channels, schedule),
`DESIGN.md` ("Agents screens" and the rest), and the existing web routes, sidebar,
editor save/conflict patterns, settings forms, and test setup before starting.

## Owned files

`web/**`, `.github/pr-assets/47/**`

You may add one QR-code rendering package to `web/package.json` (with `bun.lock`
updated through Bun) if needed; report its license. Do not edit server, core, or
other plan files.

## Build

- **Navigation and routes:** Add `/agents` and `/agents/$agentId` routes in the
  router, and an **Agents** item with the `bot` icon after Workflows in `AppShell`
  (it is picked up by the command menu automatically). Highlight it for both
  routes. Keep the existing shell and responsive navigation.
- **API client and types:** Add typed methods in `web/src/lib/api.ts` for every
  route in `plan/AGENTS.md`: list/create/read/update/delete agents, test chat SSE,
  sessions list/read/delete, knowledge list/upload/read/delete, WhatsApp Web
  pair/status/logout, and `/api/schedules/preview`. Include a streaming helper that
  POSTs JSON, reads `text/event-stream`, and dispatches the `text`, `tool_start`,
  `tool_end`, `done`, and `error` events with cancellation support. Do not put
  secret values in URLs or query strings.
- **Agent list:** `/agents` shows agent rows with name, description, channel
  badges, and last updated, an empty state, and one **Create agent** action. Create
  asks for a name and instructions, calls `POST /api/agents`, and navigates to the
  builder. Show loading, error, and retry states like other pages.
- **Agent builder:** Header with back link, editable name, save status, and
  **Test chat**. Tabs **Build**, **Knowledge**, **Sessions**, **Settings** using
  the underline tab style. Save the aggregate with `PUT /api/agents/{id}`, keeping a
  revision, debouncing auto-save like the workflow editor, showing saved/unsaved/
  error state, and handling 409 with the existing conflict dialog pattern (reload
  or keep local copy and retry). Never send partial/invalid data that silently drops
  fields.
- **Build tab:**
  - Instructions textarea with character count.
  - Model card: primary credential picker (from `GET /api/credentials` filtered to
    type `ai`), model picker with **Load models** from
    `GET /api/credentials/{id}/models` plus manual model entry, temperature and
    max output fields, reorderable fallbacks with add/remove, memory switch and
    limit, web search switch with `exa` credential picker and result count.
  - Triggers card: Web, API, WhatsApp Cloud, Instagram, and WhatsApp Web. Each has
    an enable switch and its fields. Web has title, welcome message, access
    (`public`/`password`), password credential picker filtered to `bearer`, and
    allowed origins. Meta channels pick a credential of the matching type and show
    a copyable `${origin}/agent-hook/${channel.id}` webhook URL once the channel is
    saved. API shows the base URL `${origin}/v1/{slug}` and a copy button.
    WhatsApp Web shows state (`disconnected`, `pairing`, `connected`), a
    **Connect** button calling `pair`, a QR image rendered from the returned string
    that refreshes on status polling, **Disconnect** calling `logout`, and a short
    note that unofficial WhatsApp Web clients can suspend accounts.
  - Tools card: list of tools with name, description, workflow picker, trigger
    node picker (from the selected workflow's versions/detail), JSON parameters
    editor with parse validation and a default schema, enable toggle, and delete;
    **Add tool** dialog with inline name/schema errors. Link to create/open a
    workflow when none exist.
  - Guardrails card: input and output columns/rows (stacked on phones) with a
    switch and fields for every rule in `plan/AGENTS.md`: blocked keywords and
    action, jailbreak, NSFW words, PII action, secrets action, topical alignment
    topics, URL control mode and domains, max chars, plus the shared block message.
    Use textareas with one entry per line for lists.
  - Budget card: enable switch, daily and monthly token limits, and today/month
    usage bars from the detail's `usage`.
  - Schedule card: enable switch, cron field with next run times from
    `/api/schedules/preview` (debounced, showing server errors under the field),
    and the prompt textarea.
- **Knowledge tab:** Upload control accepting `.md`, `.markdown`, `.txt`, `.csv`,
  `.docx`, `.xlsx`; read as base64 and POST; show upload progress/error messages;
  list files with name, format, size, view (dialog with Markdown text) and delete;
  show the 2 MiB/20 files/20 MiB limits in help text.
- **Sessions tab:** Channel filter and a session table (channel, user or key,
  messages, tokens, updated). Selecting a session opens its transcript with role
  bubbles, collapsible tool-call JSON, model/token metadata, error labels, and
  delete. Poll or refetch while visible; keep empty and error states.
- **Settings tab:** Slug with live public URL preview and pattern hint, name,
  description, and delete agent behind a confirmation dialog that returns to
  `/agents`.
- **Test chat panel:** A 360px right panel on wide screens and a full-height sheet
  on small screens. It shows bubbles matching the public chat, streams text deltas,
  shows tool rows with running/done/failed labels, the answering model, token usage
  from `done`, error text with a retry action, a **New conversation** button, and
  keeps the session id returned/used by the API so test sessions appear in
  Sessions. Enter sends, Shift+Enter adds a line.
- **Accessibility and responsive design:** Labels for every control, visible focus
  rings, keyboard-operable tabs, switches, dialogs, and QR panel, `aria-live` for
  streaming replies and save status, and layouts that work from 390 to 1440 pixels
  in both themes. Look at the screenshots and fix problems.
- **Tests and mocks:** Extend MSW handlers/data and add Vitest tests covering list
  and empty state, builder rendering and edits for each card, fallback reorder,
  channel add/remove and webhook URL, tool dialog validation, guardrails fields,
  budget usage, schedule preview errors, knowledge upload/delete, sessions
  transcript, test chat SSE streaming and tool events, save conflict, delete
  confirmation, keyboard use, and accessibility. Keep existing tests passing.
- **Screenshots:** Capture the agents list, builder Build tab, Knowledge tab,
  Sessions tab with a transcript, and test chat open at 390, 820, and 1440 wide in
  light and 1440 in dark, in `.github/pr-assets/47/` named
  `<view>-mobile.png`, `<view>-tablet.png`, `<view>-desktop.png`, and
  `<view>-desktop-dark.png`. Use the mock mode or a temp server; do not commit the
  capture script.

## Acceptance

- Every screen, control, and API interaction in `plan/AGENTS.md` and `DESIGN.md`
  section "Agents screens" exists, saves correctly, and shows errors in plain words
  without losing typed input.
- All new and existing web tests, lint, typecheck, and build pass; no secret is
  shown or logged.
- Screenshots at all required sizes and themes look right with no clipping,
  overflow, contrast, or focus problems.
- `just check` passes. Everything in the definition of done in `plan/README.md` is
  met.
