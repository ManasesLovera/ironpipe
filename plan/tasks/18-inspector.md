# Task 18: Step inspector and data viewer

Let users configure steps and see their data.

| Field | Value |
| --- | --- |
| Branch | `feat/18-inspector` |
| Wave | 3 |
| Depends on | [10](10-web-foundation.md) |
| Unblocks | [26](26-expression-editor.md), [27](27-editor-integration.md), [28](28-runs-ui.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/features/inspector/**`, `web/src/features/data-viewer/**`

## Build

- Generate the settings form from descriptors, supporting every parameter kind and `show_when`.
- Add the error, retry, timeout, always output, mock data, and notes settings.
- Show input and output as schema, table, or JSON, with copy, search, and output tabs.
- Render large data in parts without freezing the page.
- Build a cron field that explains the schedule in words and lists the next runs.
- Build credential selection with a way to create one in place.
- Build a form field designer for form triggers.
- Offer cURL import for HTTP Request.
- Provide a wide mode with input, settings, and output side by side, and a sheet for small screens.
- Accept expression editor and credential form components through a documented interface. Use simple versions until tasks 26 and 29 are done.

## Acceptance

- A test renders a form for every parameter kind and saves valid parameters.
- Hidden fields do not block saving.
- 10,000 items stay responsive.
- Labels, hints, and errors are linked for screen readers.
- Everything in the definition of done in `plan/README.md` is met.
