# HTTP Request

Calls an HTTP API. Settings:
[HTTP Request reference](../../reference/steps/action-http.md). Input
`main`, output `main`.

## Request

- **Method**: GET, POST, PUT, PATCH, DELETE, HEAD, or OPTIONS.
- **URL**: address starting with `http://` or `https://`. Expressions
  can build it.
- **Query parameters** and **Headers**: ordered name and value lists.
  Names may repeat. Both allow expressions.
- **Authentication**: none, basic, bearer, or header. Each uses a
  credential of that type. Credentials are not sent again when a
  redirect changes origin.
- **Body**: none, JSON, form, or text. A JSON body is any JSON value and
  can contain expressions. Form fields are sent as
  `application/x-www-form-urlencoded`. Text sets `Content-Type` from
  **Content type**, default `text/plain`.

## Response

Output items contain `body` with the parsed response. `response_type`
selects `json`, `text`, or `auto` (JSON when the response says so, text
otherwise). Enable **Include status** to add `status` and **Include
headers** to add `headers`.

- **Mode**: `all` sends one request with the first item's settings;
  `each` sends one request per item and keeps item order. In `each`
  mode, `concurrency` (1 to 16, default 4) limits parallel requests.
- **Timeout** applies to each request (default 30000 ms).
- **Redirects**: follow or stop. `max_redirects` is 0 to 20, default 5.
- **Maximum response size**: fail when a response is larger, default
  5 MiB.

HTTP status errors are retried when the step has retry attempts and the
status is 408, 425, 429, or 5xx. `Retry-After` is honored up to 60
seconds. Network errors and timeouts are also retryable.

The server may block private network addresses when
`block_private_networks` is enabled.

## Example

```json
{
  "id": "fetch",
  "type": "action.http",
  "type_version": 1,
  "name": "Fetch metrics",
  "params": {
    "method": "GET",
    "url": "https://api.example.com/daily-metrics",
    "auth_type": "none",
    "response_type": "json"
  }
}
```

Use `{{ $json.body }}` after this step, or `{{ $steps.fetch.json.body }}`
from later steps. See [daily-report.json](../../../examples/daily-report.json).
