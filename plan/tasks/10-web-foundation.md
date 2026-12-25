# Task 10: Web design system and app shell

Build the base that every screen uses.

| Field | Value |
| --- | --- |
| Branch | `feat/10-web-foundation` |
| Wave | 2 |
| Depends on | [01](01-scaffold.md) |
| Unblocks | [17](17-canvas.md), [18](18-inspector.md), [19](19-workflow-list.md), [29](29-settings-ui.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/styles/**`, `web/src/components/ui/**`, `web/src/components/app/**`, `web/src/lib/**`, `web/src/mocks/**`, `web/src/pages/{signin,setup}/**`

## Build

- Add the tokens from `DESIGN.md` exactly, with light, dark, and system themes.
- Restyle the shadcn/ui components to match, and add status label, empty state, page header, confirm dialog, and data table.
- Build the app shell with navigation, theme switch, and a command menu that other screens can extend.
- Write TypeScript types and a typed client for the whole HTTP API, including errors and server-sent events with reconnect.
- Add realistic mock API handlers so all screens can be built before the server exists.
- Build the sign-in and first-run setup screens, with timezone detected from the browser.
- Add shared handling for loading, errors, expired sessions, and lost connection.

## Acceptance

- A component gallery route, available only in development, shows all components and states.
- Automated accessibility checks pass in both themes.
- Keyboard-only use works for menus, dialogs, and the command menu.
- API types cover every route and event in the architecture file.
- Everything in the definition of done in `plan/README.md` is met.
