# Approval

Pauses until someone approves or rejects the workflow. Settings:
[Approval reference](../../reference/steps/logic-approval.md). Input
`main`, outputs `approved`, `rejected`, and `timeout`.

## Behaviour

The step creates a resume link and suspends the run. The link opens an
approval page with the message, details, an optional comment field, and
two buttons.

- `message` and `details` can use expressions and are resolved once with
  the first item.
- `approve_label` and `reject_label` set the button labels.
- `allow_comment` shows an optional comment field.
- `timeout_ms` is optional. `0` waits without a timeout. After a timeout
  the items go to `timeout`.

On a decision, the input items are emitted on `approved` or `rejected`
with an `approval` object added:

```json
{ "decision": "approved", "comment": "Looks good" }
```

The comment is `null` when left empty or not asked. A timeout emits
`{ "decision": "timeout", "comment": null }`.

The resume link is always logged and shown in the run detail. The same
delivery options as [Wait](wait.md) apply: `detail`, `webhook`, or an
HTTP call with `notify_url` and an optional credential.

## Example

[contact-form-approval.json](../../../examples/contact-form-approval.json)
asks for approval before sending a reply. On approval it posts the reply
to an API; on rejection it marks the contact as rejected.

```json
{
  "id": "approve",
  "type": "logic.approval",
  "type_version": 1,
  "name": "Approve reply",
  "params": {
    "message": "Approve the reply to {{ $json.name }}?",
    "details": "From {{ $json.email }}:\n\n{{ $json.message }}",
    "allow_comment": true,
    "timeout_ms": 0,
    "notify": "detail"
  }
}
```
