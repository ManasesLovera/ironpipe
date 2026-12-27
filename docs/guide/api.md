# HTTP API

The server exposes a JSON API under `/api`, public pages under `/hook`,
`/form`, `/chat`, and `/resume`, and `/healthz`. This page summarizes the
routes and the shapes callers need. The contract is defined in
[plan/ARCHITECTURE.md](../../plan/ARCHITECTURE.md).

## Authentication

All `/api` routes need a session cookie or an API token, except
`GET /api/setup`, `POST /api/setup`, and `POST /api/login`.

- Sign in with `POST /api/login` (`{ "password": "..." }`). The response
  sets the `ironpipe_session` cookie.
- Create a token with `POST /api/tokens` (`{ "name": "..." }`). Its
  `value` is shown once and starts with `ip_`. Send it as
  `Authorization: Bearer ip_...`.
- Requests that change data with a cookie must send an `Origin` header
  matching the configured `public_url`.

## Errors

Errors use one shape:

```json
{
  "error": {
    "code": "validation_failed",
    "message": "The workflow has 1 problem.",
    "run_id": null,
    "issues": [
      {
        "path": "nodes[1].params.url",
        "node_id": "fetch",
        "message": "Enter a URL."
      }
    ]
  }
}
```

Status codes are 400 malformed, 401 not signed in, 403 forbidden, 404
missing, 409 conflict, 413 body too large, 422 validation, 429 limited,
and 500 internal. Failed webhooks include `run_id` but not internal error
text.

## Routes

### Setup and session

| Method and path | Purpose |
| --- | --- |
| `GET /healthz` | Liveness and version |
| `GET /api/setup` | First-run state `{ required, code_required }` |
| `POST /api/setup` | Create owner; needs `full_name` and `email` |
| `POST /api/login` | Sign in with `password` |
| `POST /api/logout` | Sign out |
| `GET /api/me` | Owner `full_name` and `email`, and workspace `timezone` |
| `PUT /api/me` | Update `full_name` and `email` |
| `POST /api/password` | Change password |
| `GET /api/sessions` | Active sessions |
| `DELETE /api/sessions/{id}` | Sign out one session |
| `GET, POST /api/tokens` | List and create API tokens |
| `DELETE /api/tokens/{id}` | Delete a token |

### Workflows

| Method and path | Purpose |
| --- | --- |
| `GET, POST /api/workflows` | List and create drafts |
| `GET /api/workflows/{id}` | Read a draft with validation problems |
| `PUT /api/workflows/{id}` | Save draft: `{ revision, draft }` |
| `DELETE /api/workflows/{id}` | Archive a workflow |
| `POST /api/workflows/{id}/duplicate` | Copy a workflow |
| `POST /api/workflows/import` | Import a workflow JSON file |
| `GET /api/workflows/{id}/export` | Export a draft and credential types |
| `POST /api/workflows/validate` | Validate `{ draft }` without saving |
| `POST /api/workflows/{id}/publish` | Publish: `{ name, description }` |
| `POST /api/workflows/{id}/unpublish` | Deactivate the published version |
| `GET /api/workflows/{id}/versions` | Version history with definitions |
| `POST /api/workflows/{id}/versions/{version}/restore` | Restore a version |

`POST /api/workflows` accepts `{ "draft": <workflow> }` and returns `201`
with a workflow detail. `GET /api/workflows` accepts `search`, `archived`
(`true` or `false`), `sort` (`updated`, `created`, or `name`), `offset`,
and `limit` (1 to 200), and returns `{ workflows, total }`.

A workflow detail is the record with `problems`:

```json
{
  "id": "019...",
  "draft": { "format": 1, "name": "Hello", "nodes": [], "edges": [] },
  "revision": 1,
  "published_version_id": null,
  "archived": false,
  "created_at": "2026-12-25T12:00:00Z",
  "updated_at": "2026-12-25T12:00:00Z",
  "problems": { "errors": [], "warnings": [] }
}
```

`PUT /api/workflows/{id}` requires the current `revision`. A stale
revision returns `409`. Publishing validates the draft, requires a
version `name` (up to 100 characters), and returns the version summary.
Import and duplicate replace trigger paths that collide with existing
ones using fresh random paths.

`GET /api/workflows/{id}/export` returns the workflow fields at the top
level plus `required_credential_types`. Import accepts the same file;
`required_credential_types` is ignored on import and recomputed. The
response of `POST /api/workflows/import` is
`{ workflow, required_credential_types }`.

### Runs

| Method and path | Purpose |
| --- | --- |
| `POST /api/workflows/{id}/run` | Start a manual run |
| `POST, DELETE /api/workflows/{id}/listen` | Wait 120 s for a test event |
| `GET /api/runs` | List runs |
| `GET, DELETE /api/runs/{id}` | Run detail, or delete a finished run |
| `GET /api/runs/{id}/steps/{node}/data` | Full step input and output |
| `POST /api/runs/{id}/cancel` | Cancel an active run |
| `POST /api/runs/{id}/retry` | Retry a finished run |
| `GET /api/runs/{id}/events` | Server-sent events |

`POST /api/workflows/{id}/run` accepts optional `trigger_node`, `input`,
and `target_node` and returns `202` with `{ "run_id": "..." }`. `input`
is a list of items: `[{ "json": { "name": "Ada" } }]`. When `input` is
missing or empty, the run starts with one empty item. `target_node`
stops after that step for a test run. Without `trigger_node`, a manual
trigger is preferred, otherwise the first trigger is used.

`GET /api/runs` accepts `workflow_id`, `status`, `mode`, `limit` (1 to
100), and the cursor pair `after_created_at` and `after_id`. It returns
`{ runs, next }`. `GET /api/runs/{id}` returns the run summary, the
definition copy, and each step with `attempts`, `logs`, `started_at`,
and `ended_at`.

`POST /api/runs/{id}/retry` takes `{ "version": "original" }` or
`{ "version": "current" }` and returns `202` with the new `run_id`.
Retrying a published run with `current` needs the workflow to be
published. `POST /api/workflows/{id}/listen` takes `{ "trigger_node":
"..." }` and returns `{ url, expires_at }` for `/hook-test/{path}`.

### SSE events

`GET /api/runs/{id}/events` streams `text/event-stream`. Every connection
starts with a `snapshot` event with the run status and steps. The event
names are `snapshot`, `run_started`, `step_started`, `step_log`,
`step_text`, `step_finished`, `run_waiting`, and `run_finished`. Each
frame has an `id` and a JSON `data` object; resume with `Last-Event-ID`.
Heartbeat comments are sent every 15 seconds.

### Credentials, variables, settings, and tools

| Method and path | Purpose |
| --- | --- |
| `GET /api/node-types` | Step descriptors |
| `GET /api/credential-types` | Credential fields |
| `GET, POST /api/credentials` | List metadata, or create |
| `GET, PUT, DELETE /api/credentials/{id}` | Read, update, delete |
| `POST /api/credentials/{id}/test` | Test an AI or Telegram credential |
| `GET /api/credentials/{id}/models` | List models of an AI credential |
| `GET, PUT /api/variables` | Workspace variables as a JSON object |
| `GET, PUT /api/settings` | Workspace settings |
| `POST /api/expressions/preview` | Resolve one expression |
| `POST /api/schedules/preview` | Next fire times for a cron expression |
| `POST /api/import/curl` | Convert a cURL command to HTTP params |

Credential writes send `{ "name", "type", "data": { ... } }`. Reads
return metadata and `fields_set`, never values. An update that omits a
field keeps its old value. Deleting a credential used by a workflow
needs `?confirm=true`. Secret fields are never logged or returned in
errors.

`PUT /api/variables` replaces all variables with a `{ "key": "value" }`
object. `PUT /api/settings` takes a complete body with `timezone`,
`run_retention_days`, `public_url`, and `max_concurrent_runs`; the reply
adds `restart_required`.

`POST /api/expressions/preview` takes `{ "expression", "run_id",
"node_id", "item_index" }`; the first two are optional as needed. It
returns `{ "ok": true, "value": ... }` or
`{ "ok": false, "message": "..." }`. `POST /api/import/curl` takes
`{ "command": "curl ..." }` and returns `{ "params": { ... } }` for an
HTTP Request step.

## Public routes

| Path | Purpose |
| --- | --- |
| `/hook/{path}`, `/hook-test/{path}` | Published and test webhooks |
| `/form/{path}` | Public form page and submission |
| `/chat/{path}`, `/chat/{path}/message` | Public chat page and messages |
| `/resume/{token}` | Wait, form, or approval resume page |

A `GET` on `/resume/{token}` never resumes a run. Form and approval
submissions use `POST` to the same path, by form encoding or JSON.
Resume tokens are 32 random bytes stored hashed and work once. A
`GET` on `/chat/{path}` opens the page, `GET /chat/{path}/chat.js`
serves the embeddable widget script, and `POST /chat/{path}/message`
sends a message.

## Example session with curl

Create the owner, create a workflow from a file, and run it:

```bash
curl --silent --cookie-jar cookies.txt \
  --header 'Content-Type: application/json' \
  --header 'Origin: http://localhost:7878' \
  --data '{
    "full_name": "Ada Lovelace",
    "email": "ada@example.com",
    "password": "correct horse battery",
    "timezone": "UTC"
  }' \
  http://localhost:7878/api/setup

curl --silent --cookie cookies.txt \
  --header 'Content-Type: application/json' \
  --header 'Origin: http://localhost:7878' \
  --data @examples/hello.json \
  http://localhost:7878/api/workflows/import

curl --silent --cookie cookies.txt \
  --header 'Content-Type: application/json' \
  --header 'Origin: http://localhost:7878' \
  --data '{"input":[{"json":{"name":"Ada"}}]}' \
  http://localhost:7878/api/workflows/WORKFLOW_ID/run
```

Importing a workflow with a credential reference needs the credential
connected first; the examples with placeholders show the required types
after import. Replace `WORKFLOW_ID` with the `id` from the import reply,
then read the run with `GET /api/runs/RUN_ID`.
