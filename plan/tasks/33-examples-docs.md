# Task 33: Documentation and example workflows

Help a new user succeed without asking anyone.

| Field | Value |
| --- | --- |
| Branch | `docs/33-examples-docs` |
| Wave | 9 |
| Depends on | [30](30-e2e.md) |
| Unblocks | [35](35-packaging.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`docs/guide/**`, `docs/reference/**`, `examples/**`, `README.md`

## Build

- Write a quick start, concepts, a page for every trigger and step, expressions, scripts, API, CLI, and troubleshooting.
- Generate the step reference from descriptors so it cannot become outdated.
- Add examples: support chatbot with memory, contact form with approval, daily report, webhook transformation, Telegram bot, and error alert.
- Make the examples available as templates in the app through the existing import path.
- Describe migration ideas from n8n, without claiming that its files can be imported.
- Create a short project README with accurate screenshots.

## Acceptance

- Every command in the docs was run, and every example passes validation in CI.
- Links are checked automatically.
- Markdown passes markdownlint.
- Everything in the definition of done in `plan/README.md` is met.
