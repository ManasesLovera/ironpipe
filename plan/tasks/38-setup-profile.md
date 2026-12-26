# Task 38: Setup asks for full name and email

Ask new owners for their full name and email at setup and keep the profile editable.

| Field | Value |
| --- | --- |
| Branch | `feat/38-setup-profile` |
| Wave | 12 |
| Depends on | None |
| Unblocks | None |

Read `plan/README.md`, `plan/ARCHITECTURE.md`, `plan/AGENTS.md` ("Setup profile"), and
`DESIGN.md` before starting.

## Owned files

`crates/core/src/store/auth.rs`, `crates/core/src/store/mod.rs`,
`crates/core/src/testkit/**`, `crates/store/migrations/0002_owner_profile.sql`,
`crates/store/src/auth.rs`, `crates/store/tests/**`, `crates/server/src/routes/setup.rs`,
`crates/server/src/routes/auth.rs`, `crates/server/tests/base/setup.rs`,
`crates/server/tests/profile/**`, `web/**`, `e2e/tests/support/server.ts`,
`e2e/tests/specs/01-setup-auth.spec.ts`, `e2e/tests/specs/07-a11y.spec.ts`,
`.github/pr-assets/38/**`

Do not edit other plan files, task files, or unrelated routes.

## Build

- **Owner record:** Add `full_name` and `email` to `Owner`. Add an `AuthStore` method
  to update the profile, with fake and SQLite implementations and conformance
  coverage. The migration adds both columns as `TEXT NOT NULL DEFAULT ''`, so
  existing databases open with empty values.
- **Setup API:** `POST /api/setup` takes `full_name`, `email`, `password`, `timezone`,
  and the optional setup code. Trim and validate: full name 1 to 120 characters and
  email 3 to 254 characters with a local part, `@`, and a domain containing a dot.
  Missing or invalid values return 422 with issue paths `full_name` and `email`.
  Keep the existing setup-code, rate-limit, and first-run rules.
- **Profile API:** `GET /api/me` returns `full_name` and `email` beside `timezone`
  (snake_case, like other API fields). Add `PUT /api/me` that updates full name and
  email with the same validation, returns the updated `Me`, and requires the normal
  cookie or API-token authentication and `Origin` check for cookie writes. Do not
  allow it to change the password, timezone, or setup state.
- **SQLite:** store and read both fields; update the in-memory test fixture and
  existing tests that build `Owner`.
- **Setup page:** Add Full name and Email fields above Password, with browser
  validation hints, server error mapping to field errors, autocomplete `name` and
  `email`, and the existing setup-code, password, confirm, and timezone fields.
  Update the page description ("Create the owner account for this server.") and
  keep the one primary action.
- **Settings page:** Add an Account card at the top of Settings showing editable full
  name and email with a Save profile button and inline success or error feedback.
  Show the saved values from `/api/me`; do not ask for the password.
- **Web tests and mocks:** Update the API client, MSW handlers, fixtures, and
  `useMe` types; add tests for required/invalid setup fields, successful setup,
  profile save, and error display. Keep existing setup and sign-in tests passing
  (sign-in stays password-only).
- **Screenshots:** Capture setup and the settings Account section at 390, 820, and
  1440 wide in light and 1440 wide in dark under `.github/pr-assets/38/`, named
  `<view>-mobile.png`, `<view>-tablet.png`, `<view>-desktop.png`, and
  `<view>-desktop-dark.png`. Do not commit the capture script.
- **E2E:** Update `e2e/tests/support/server.ts` `setup()` to send a default full name
  and email, and update the setup/auth and accessibility specs for the new fields.
  Do not weaken or delete assertions.

## Acceptance

- New setup without full name or email fails with 422 and issue paths `full_name`
  or `email`; valid input creates the owner, signs in, and returns both fields from
  `/api/me`.
- `PUT /api/me` requires authentication, rejects invalid values with 422, enforces
  the origin rule for cookie writes, and persists updates in SQLite.
- An existing database migrated with an empty owner profile still opens, signs in,
  and lets the owner set the profile in Settings.
- Setup requires full name and email in the browser, Settings can edit them, and
  all existing sign-in, password, and setup-code behavior is unchanged.
- Web unit tests, server tests, `just check`, the updated e2e setup spec, and the
  screenshots pass/look right. Everything in the definition of done in
  `plan/README.md` is met.
