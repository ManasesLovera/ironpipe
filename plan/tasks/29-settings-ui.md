# Task 29: Credentials, variables, and settings screens

Provide all configuration screens.

| Field | Value |
| --- | --- |
| Branch | `feat/29-settings-ui` |
| Wave | 6 |
| Depends on | [10](10-web-foundation.md), [16](16-config-api.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/pages/{credentials,variables,settings}/**`, `web/src/features/credential-form/**`

## Build

- Build credential list and forms from the credential types, with connection test and usage.
- Never show stored secrets. Offer to replace them instead.
- Build variables with inline editing and duplicate checks.
- Build settings for timezone, retention, public URL, theme, password, sessions, and API tokens.
- Show an API token once, with a copy button and a clear warning.
- Export the credential form for use inside the inspector, following the interface from task 18.
- Add an about section with version, data location, and database size.

## Acceptance

- Browser tests confirm that stored secrets never reach the page.
- Deleting a used credential names the affected workflows.
- Unsaved settings are protected when leaving the page.
- Everything in the definition of done in `plan/README.md` is met.
