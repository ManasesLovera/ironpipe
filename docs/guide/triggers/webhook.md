# Webhook trigger

Starts a workflow when an HTTP request arrives. Settings:
[Webhook trigger reference](../../reference/steps/trigger-webhook.md).

Published workflows listen at `/hook/{path}`. Drafts listen for one test
event at `/hook-test/{path}` after `POST /api/workflows/{id}/listen`.

## Request input

Each request becomes one item with these fields:

| Field | Value |
| --- | --- |
| `method` | Uppercase HTTP method |
| `headers` | Header map with lowercase names |
| `query` | Parsed query parameters |
| `body` | Parsed JSON, form fields, text, or `null` |
| `address` | Client address, or `null` |

The `authorization`, `proxy-authorization`, and `cookie` headers are
removed, along with the header used for authentication. Repeated query
and form keys become arrays.

`application/json` and `+json` bodies become JSON values.
`application/x-www-form-urlencoded` bodies become an object. Other
bodies become text. Empty bodies become `null`. Invalid JSON fails the
request with a 400 error.

## Settings

- **Path**: URL segment such as `orders/created`. Use letters, digits,
  `-`, `_`, `.`, `~`, and `/`; no leading or trailing slash. Use a
  random, hard-to-guess value unless the endpoint is public.
- **HTTP method**: POST, GET, PUT, PATCH, DELETE, or any method.
- **Authentication**: none, basic auth, header token, or HMAC signature.
  - Basic auth reads a `basic` credential.
  - Header token reads a `header` credential and compares its value
    with the request header.
  - HMAC verifies HMAC-SHA256 of the raw body in hexadecimal (an
    optional `sha256=` prefix is accepted). The header name and shared
    secret come from a `header` credential.
- **Response mode**: `immediate` answers `202` with `{ "run_id": ... }`;
  `last_step` waits up to 30 seconds for the last step output and
  returns it as JSON; `respond_step` lets a Respond step answer.
- **Allowed origins**: comma-separated origins for browser CORS, or
  `*`. Leave empty to disable CORS.

Requests to one path are limited to 60 per minute per client. Use
`ironpipe` behind a reverse proxy for TLS.

## Example

[webhook-transform.json](../../../examples/webhook-transform.json)
receives an order, normalizes it with JavaScript, and answers with a
Respond step.

```json
{
  "id": "hook",
  "type": "trigger.webhook",
  "type_version": 1,
  "name": "Order webhook",
  "params": {
    "path": "transform",
    "method": "POST",
    "authentication": "none",
    "response_mode": "respond_step"
  }
}
```
