# Wait

Pauses until a time, a webhook call, or a form submission. Settings:
[Wait reference](../../reference/steps/logic-wait.md). Input `main`,
outputs `main` and `timeout`.

## Modes

- **A duration** (`duration`): waits `duration_ms` milliseconds. The run
  status becomes `waiting`; the input items pass to `main`.
- **Until a time** (`until`): waits until an absolute time with its
  offset, such as `2026-12-31T09:00:00-04:00`. A time in the past passes
  the items through immediately.
- **A webhook call** (`webhook`): creates a resume link at
  `/resume/{token}`. A `GET` only shows a page, so link previews are
  harmless. A `POST` with JSON, form fields, or UTF-8 text continues the
  run and returns `{ "ok": true }`. The submitted values are merged into
  each input item; a non-object body is added as `submitted`.
- **A form submission** (`form`): creates a resume form page with
  `fields` (same shapes as the Form trigger) and `submit_label`. A
  successful submission continues the run with the values merged into
  the items.

The durations and times count active run time only; waiting time does not
count toward the workflow timeout.

## Timeouts and resume links

`timeout_ms` applies to webhook and form waits. `0` waits without a
timeout. When a timeout expires, the input items go to the `timeout`
output.

The resume link is always added to the step log and shown in the run
detail. **Send the resume link** (`notify`) can also deliver it:

- `detail`: run detail only.
- `webhook`: include it in the response to a waiting webhook trigger.
- `http`: POST JSON with `resume_url`, `run_id`, `step_id`, `kind`, and
  `expires_at` to `notify_url`, optionally with basic, bearer, or header
  credentials.

Tokens are single-use and stored hashed. Waiting runs survive restarts.

## Example

```json
{
  "id": "wait",
  "type": "logic.wait",
  "type_version": 1,
  "name": "Wait one hour",
  "params": {
    "mode": "duration",
    "duration_ms": 3600000,
    "timeout_ms": 0,
    "notify": "detail"
  }
}
```
