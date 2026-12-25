# Migrating ideas from n8n

ironpipe cannot import n8n workflow files. The formats, node types, and
expressions differ. Rebuild workflows in ironpipe using this mapping as
a guide, and keep both tools running side by side while you compare
results.

## Concept mapping

- **Workflow** maps to an ironpipe workflow. Export and keep the n8n
  JSON as reference documentation.
- **Trigger node** maps to a trigger step such as Webhook, Schedule,
  Form, Chat, Telegram, or Manual.
- **Regular node** maps to a logic or action step. Most n8n nodes have a
  close equivalent or can be replaced by JavaScript or HTTP Request.
- **Connection** maps to an edge between an output port and an input
  port.
- **Credentials** map to ironpipe credentials. Re-enter secrets in
  **Settings**, **Credentials**; n8n exports do not carry usable secrets
  anyway.
- **Expressions** such as `{{ $json.field }}` look similar. Replace
  `$node["Name"].json` and `$('Node').item` with
  `$steps.<step-id>.json`. See [Expressions](expressions.md).
- **Code node** maps to the JavaScript step, with `$json`, `$items`,
  `$steps`, `$vars`, and `$now`.
- **Sub-workflow** maps to Run workflow plus a Workflow call trigger.
- **Error workflow** maps to the `error_workflow` workflow setting plus
  an Error trigger. See [Error trigger](triggers/error.md).

## Node mapping

- **Webhook** maps to the Webhook trigger. Authentication uses a
  credential: basic, header token, or HMAC signature.
- **Schedule Trigger** maps to the Schedule trigger, with a cron
  expression or interval.
- **Form Trigger** maps to the Form trigger. Fields become a FormFields
  list and the form is served at `/form/{path}`.
- **Chat Trigger** maps to the Chat trigger, served at `/chat/{path}`.
- **Telegram Trigger** and **Telegram** map to the Telegram trigger and
  Telegram step using a bot credential.
- **Manual Trigger** maps to the Manual trigger.
- **IF** maps to If, with `true` and `false` outputs.
- **Switch** maps to Switch with named rule outputs and `fallback`.
- **Set / Edit Fields** maps to Set with `add_replace`, `remove`, or
  `keep_only` modes.
- **Filter** maps to Filter.
- **Merge** maps to Merge with `input_a` and `input_b`; connect both
  inputs explicitly.
- **Wait** maps to Wait for a duration or until a time. For a human
  decision use Approval; for a resume link use Wait in webhook or form
  mode.
- **HTTP Request** maps to HTTP Request. Import a cURL command into the
  step's parameters with `POST /api/import/curl` or the editor's import.
- **OpenAI / AI nodes** map to the AI step with an OpenAI-compatible
  credential. For chat memory, enable memory and set the session key to
  `{{ $json.session }}`.
- **Respond to Webhook** maps to Respond, used with the Webhook trigger's
  `respond_step` response mode.
- **Execute Workflow** maps to Run workflow.
- **Stop and Error** maps to Stop with error.
- **Loop Over Items** has no direct node. Use Run workflow in
  `each` mode, or a JavaScript step that maps items, since graphs
  cannot contain cycles.

## Behaviour differences

- **Items**: ironpipe always passes a list of items with a `json`
  object. Steps such as If and Filter evaluate each item separately.
- **Parallelism**: up to four ready steps of one run execute at once.
- **Timeouts**: workflow and step timeouts count active time, not time
  spent waiting.
- **Retries**: set `retry` on a step. Only retryable errors are retried.
- **Unknown fields**: ironpipe rejects unknown fields in workflow files
  with the JSON path of the problem.
- **Calls**: public endpoints are simple paths: `/hook/{path}`,
  `/form/{path}`, `/chat/{path}`, and `/resume/{token}`.
- **No OAuth credential type**: use a bearer or header token, or an
  HTTP step with a service account token where needed.

## Suggested migration steps

1. List each n8n workflow, its triggers, and its external services.
2. Recreate credentials in ironpipe and test the AI and Telegram ones.
3. Rebuild triggers first and confirm each starts a test run.
4. Rebuild steps left to right, checking input and output data in the
   run detail.
5. Compare results with the n8n workflow using real test data.
6. Publish the ironpipe version, then disable the n8n workflow.

Keep secrets out of exported files and documentation. Start with the
[examples](examples.md) for patterns that map closely to common n8n
workflows.
