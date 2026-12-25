# Error trigger

Starts a workflow when another published workflow fails. Settings:
[Error trigger reference](../../reference/steps/trigger-error.md).

To use it, publish a workflow that starts with an Error trigger, then
set another workflow's `error_workflow` setting to that workflow's ID.
The error workflow receives one item with details about the failure.

## Input

| Field | Value |
| --- | --- |
| `workflow` | `{ id, name }` of the failed workflow |
| `run_id` | ID of the failed run |
| `run_url` | Link to the run in the editor |
| `failed_step` | Step ID, or `null` |
| `message` | Failure message |
| `error_code` | Machine-readable error code |
| `time` | End time in RFC 3339 |
| `skipped_failures` | Failures skipped by throttling |

## When it runs

- Only published runs that fail start an error workflow. Manual runs,
  test runs, cancelled runs, and error workflow runs never start one, so
  error workflows cannot loop.
- Each failed run starts the error workflow at most once, even across
  restarts.
- Repeated failures of one workflow are throttled: at most 5 error runs
  start in a rolling 10-minute window. Skipped failures are counted and
  passed in `skipped_failures` on the next error run.
- The target workflow must be published and must contain an Error
  trigger.

## Example

[error-alert.json](../../../examples/error-alert.json) posts the failure to
an alert webhook:

```json
{
  "id": "failed",
  "type": "trigger.error",
  "type_version": 1,
  "name": "On error",
  "params": {}
}
```

Set `error_workflow` in the workflow settings to the alert workflow's
ID, for example in the editor's workflow settings or in the JSON file:

```json
"settings": {
  "error_workflow": "ALERT-WORKFLOW-ID"
}
```

The example's JSON sends `workflow`, `failed_step`, `error_code`,
`run_url`, and `skipped_failures` in the alert body. See also the
[error alert example](../../../examples/error-alert.json).
