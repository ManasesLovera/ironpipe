# Respond

Sends an HTTP response to the webhook that started the run. Settings:
[Respond reference](../../reference/steps/action-respond.md). Input
`main`, output `main`.

Use this step with a Webhook trigger whose **Response mode** is
`respond_step`. The first Respond step that runs answers the request;
later responses are logged as a warning. The step passes its input items
to `main` so the workflow can continue.

## Settings

- **Status code**: HTTP status from 200 to 599, default 200.
- **Headers**: response headers. Connection headers, `Content-Length`,
  and `Set-Cookie` are not allowed and are skipped with a warning.
- **Body**:
  - `json`: any JSON value that can contain expressions.
  - `text`: plain text.
  - `redirect`: a redirect address, an `http://` or `https://` URL or a
    path starting with `/`. Status defaults to 302 when left at 200.
  - `empty`: no body.

## Example

[webhook-transform.json](../../../examples/webhook-transform.json) replies
with the transformed item:

```json
{
  "id": "respond",
  "type": "action.respond",
  "type_version": 1,
  "name": "Reply with result",
  "params": {
    "status": 200,
    "headers": [],
    "body_type": "json",
    "body_json": "{{ $json }}"
  }
}
```

With a webhook `last_step` response mode, the webhook answer is the last
step's output instead; keep the workflow short in that mode.
