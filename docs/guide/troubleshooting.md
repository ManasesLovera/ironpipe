# Troubleshooting

## The server does not start

Run `ironpipe doctor --data-dir DIR`. It checks configuration,
permissions, database health, the key match, and disk space. Common
causes:

- **The key file is readable by others**: run `chmod 600` on the key
  file. The data directory should be mode `0700`.
- **The key does not match the database**: use the original `key` file
  or `IRONPIPE_KEY` value. Restore a backup that includes the key if it
  was lost.
- **The database is from a newer version**: downgrades are refused.
  Restore the backup taken before the upgrade and run the previous
  binary.
- **Another process uses the port**: change `--listen` or
  `ironpipe.toml`'s `listen` value.

## The setup page asks for a code

The setup code is printed in the terminal on every start when the server
listens on a non-loopback address. Read it there and enter it on the
setup page. On `127.0.0.1` no code is needed.

If setup says the workspace is already set up, sign in instead. To
recover a lost password, stop the server and run
`ironpipe reset-password --data-dir DIR`.

## A workflow does not validate

`ironpipe validate FILE` and the editor report the JSON path and
message of every problem. Frequent cases:

- **Required setting missing**: steps such as HTTP Request need a URL,
  AI needs a credential and model, and Telegram needs a credential and
  chat ID. Expressions count as a value.
- **Hidden settings are not required**: fields shown only when another
  setting has a value are skipped when hidden.
- **Unknown field**: workflow files reject unknown keys, including
  typos in `params`.
- **Bad trigger path**: remove leading or trailing slashes and use only
  letters, digits, `-`, `_`, `.`, `~`, and `/`.
- **Edge port mismatch**: If outputs are `true` and `false`, Switch
  outputs are its rule names plus `fallback`, Merge inputs are `input_a`
  and `input_b`, and Wait/Approval outputs include `timeout`.
- **No trigger or a cycle**: add a trigger and remove cycles. A step not
  reached from a trigger produces a warning.

## A credential is rejected

Workflows reference credentials by ID. After importing an example with
a placeholder credential ID, create a credential of the required type
in **Settings**, **Credentials**, then choose it in the step settings.
AI and Telegram credentials have a connection test. Tests use the base
URL from the credential; for Ollama use
`http://localhost:11434/v1` and leave the API key empty.

If a credential is used by a workflow, deleting it needs confirmation.
The API needs `?confirm=true`; the editor asks first.

## A run fails with `interrupted`

The server stopped while a step was running and that step is not safe to
repeat. ironpipe fails the run with `interrupted` instead of repeating a
step that could send a message or call an API twice. Safe steps run
again; retry the run from the run history when repeating is acceptable.
See [Concepts](concepts.md) for recovery rules.

## A webhook answers 404 or 401

- **404**: publish the workflow first; published webhooks listen at
  `/hook/{path}`. Drafts listen only at `/hook-test/{path}` while
  `POST /api/workflows/{id}/listen` is active (120 seconds).
- **401**: check the challenge settings. Basic auth and header tokens
  compare against a credential of the matching type. HMAC verifies the
  raw request body with HMAC-SHA256 in hexadecimal, optionally prefixed
  with `sha256=`.
- **405**: the request method does not match the trigger's method.

Webhook requests are limited to 60 per minute per path and client.

## A scheduled or Telegram workflow did not start

Live triggers run only for published versions. Publish the workflow or
republish after changing triggers. Schedules use the workflow timezone;
preview the next times with `POST /api/schedules/preview`. Telegram
pollers start for each bot credential used by a published workflow and
reload when a workflow is published or unpublished.

## A chat message has no reply

The chat replies with the `text` field of the last output item that has
a string `text` field. If none has `text`, it uses streamed model text
when present, otherwise shows the output as JSON, or "The workflow
finished with no reply." when the output is empty. Failed and waiting
runs show an error instead. End the workflow with an AI step or another
step that emits `text` for the clearest reply. A busy conversation accepts
one message at a time; wait for the reply before sending another.

## An approval or wait link says it expired

Resume links from Wait and Approval are single-use and expire when
claimed or when the step's timeout ends. Open the run detail to see the
resume link in the step log. Waiting runs stay waiting across restarts;
the link keeps working until it times out.

## Runs disappear

Finished runs are kept for `run_retention_days` (default 30 days) and
deleted by the hourly retention pass. Active and waiting runs are never
deleted. Check `metrics_enabled` or the logs for retention counts; see
[Operations](../operations.md).

## The editor will not save

Draft saves require the current revision. If another browser tab saved
first, reload the workflow and reapply your change. Requests made with a
cookie from another origin are rejected; open the app at the address the
server prints at startup (`open ...`).

A public URL saved in Settings overrides `--public-url`,
`IRONPIPE_PUBLIC_URL`, and `ironpipe.toml`. If the saved URL is wrong,
either open the app at that address and correct it under Settings, or send
`PUT /api/settings` with an API token (tokens skip the origin check).
Restart the server afterwards.

## Disk full or database errors

`ironpipe doctor` fails below 32 MiB free and warns below 512 MiB. Free
space, move the data directory using the moving-servers steps in
[Operations](../operations.md), and check old backups.

## Still stuck

Check the server log on stderr. Increase detail with
`IRONPIPE_LOG_LEVEL=debug` or `RUST_LOG=ironpipe_server=debug`, and set
`IRONPIPE_LOG_FORMAT=json` for one JSON object per line. Logs never
contain secrets, workflow data, or variable values. Use
`ironpipe validate FILE` for workflow files and `ironpipe doctor` for
the installation.
