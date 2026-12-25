# Stop with error

Stops the workflow with a custom error that is not retried. Settings:
[Stop with error reference](../../reference/steps/logic-stop.md). Input
`main`, no outputs.

## Settings

- **Error message**: text shown as the failure message. It allows
  expressions and is resolved once with the first item.
- **Error code**: machine-readable code for the failure, default
  `stopped`.

The step fails the run with `on_error: "stop"` semantics: the run is
marked failed and other running steps are cancelled. Unlike retryable
errors, this error is never retried.

Use it to reject invalid input early, for example after an If step:

```json
{
  "id": "reject",
  "type": "logic.stop",
  "type_version": 1,
  "name": "Reject missing invoice",
  "params": {
    "message": "Missing invoice for order {{ $json.order_id }}",
    "code": "missing_invoice"
  }
}
```

The message and code appear in the failed run's error and reach any
[error workflow](../triggers/error.md) configured for the workflow.
