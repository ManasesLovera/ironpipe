# Task 46: Agent public chat page and embeddable widget

Serve a polished public chat page and widget for agents.

| Field | Value |
| --- | --- |
| Branch | `feat/46-agent-public-chat` |
| Wave | 15 |
| Depends on | 42 |
| Unblocks | 48 |

Read `plan/README.md`, `plan/AGENTS.md` ("Public routes", "Channels", "Streaming
chat events", "Security"), `DESIGN.md` ("Agent public chat and widget"), and the
existing public chat route, page, and widget code before starting.

## Owned files

`crates/server/src/pages/agent_chat.rs`, `crates/server/src/pages/mod.rs` (module
line only), `crates/server/src/routes/agent_chat.rs`,
`crates/server/src/routes/mod.rs` (router merge only), `crates/server/tests/agents_public_chat/**`,
`.github/pr-assets/46/**`

Do not edit web, core, store, ai, or other plan files.

## Build

- **Routes:** Add public `/agent/{slug}`, `POST /agent/{slug}/message`,
  `GET /agent/{slug}/widget.js`, and `POST /agent/{slug}/unlock`, served only when
  the agent exists and its `web` channel is enabled and the agent has a model
  configured (otherwise 404 or a clear setup message on the page). Follow the
  existing `/chat/{path}` patterns for visitor cookies, shared-password unlock
  cookies, origin checks, CSP, `frame-ancestors`, and rate limits.
- **Access:** `public` serves the chat directly. `password` requires a valid unlock
  cookie for the channel; compare the submitted password in constant time with the
  `bearer` credential token and rate limit 5 attempts per minute. Message requests
  must be same-origin or from an allowed origin, return 403 otherwise, use a 16 KiB
  body limit, 4,000-character messages, 20 messages per minute per visitor, and a
  65 second timeout. Rate limit responses include `Retry-After`.
- **Session and streaming:** Identify visitors with an HMAC-signed `HttpOnly`
  `SameSite=Lax` cookie (secure when the public URL is HTTPS, cross-site when
  allowed origins are configured, like the workflow chat). Session key is
  `web:{visitor}`, channel `web`. `POST /message` validates `message` and returns
  `text/event-stream` using the streaming chat events in `plan/AGENTS.md`; client
  disconnect cancels the turn. Show saved conversation history on page load for the
  same visitor. Resets are not required.
- **Page and widget design:** Implement the page and `widget.js` exactly as
  described in `DESIGN.md` section "Agent public chat and widget": centered column,
  left assistant bubbles and right visitor bubbles, safe Markdown rendering after
  escaping, streaming caret, three-dot waiting indicator with reduced-motion
  behavior, growing composer, Enter/Shift+Enter, inline retry preserving text, light
  and dark themes, phone safe areas, `aria-live` announcements, and a strict CSP
  without inline event handlers. `?embed=1` removes the header and background.
  `widget.js` injects a 56px round bottom-right button that opens a 380px by 600px
  iframe panel (full width on small viewports), with an accessible label and a close
  button, and enforces allowed origins like the existing chat widget script.
  Reuse styling patterns from the workflow chat page rather than duplicating CSS
  blindly; keep all user and model text escaped.
- **Tests:** Server tests using the real state, store, and mock AI server: page and
  widget availability, disabled channel, password unlock and rate limit, origin
  rejection, body and message limits, visitor cookie session reuse, history render,
  SSE streaming order, cancellation, CSP headers, `frame-ancestors` with allowed
  origins, escaping of model and user text (script tags, markdown), and widget
  script content. Add browser-level checks with Playwright against a temp server and
  mock AI server for sending a message, streaming text, retry, embed mode, widget
  open/close, keyboard use, and light/dark themes; do not commit the capture script.
- **Screenshots:** Commit PNGs under `.github/pr-assets/46/` for the chat page at
  390, 820, and 1440 wide in light and 1440 in dark, plus the widget panel open at
  1440 light and dark, named `<view>-mobile.png`, `<view>-tablet.png`,
  `<view>-desktop.png`, and `<view>-desktop-dark.png`.

## Acceptance

- The public page, message endpoint, unlock endpoint, and widget script work with
  streaming, history, access modes, origin checks, rate limits, and escaping.
- The page and widget match the design section in both themes, on phones, and with
  keyboard use and reduced motion; screenshots look right.
- Server tests and browser checks pass against a temp server and mock AI; existing
  workflow chat behavior is unchanged.
- `cargo test` for the server crate, `just check`, and the relevant browser checks
  pass. Everything in the definition of done in `plan/README.md` is met.
