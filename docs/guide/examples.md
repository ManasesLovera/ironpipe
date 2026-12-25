# Examples

The `examples/` folder contains workflow files you can validate with the
CLI or import with **Import file** in the app. Every file passes
`ironpipe validate`. The **Examples** tab lists templates built into
the editor; to use one of these files, choose **Import file**.

## Included examples

- [hello.json](../../examples/hello.json): manual trigger and Set step
  that adds a greeting from input.
- [branching.json](../../examples/branching.json): manual trigger, If
  step, and two Set steps for urgent and normal items.
- [http.json](../../examples/http.json): manual trigger and HTTP
  Request against a public test endpoint.
- [support-chatbot.json](../../examples/support-chatbot.json): public
  chat answered by an AI step with per-conversation memory. Connect an
  AI credential, publish, and open `/chat/support`.
- [contact-form-approval.json](../../examples/contact-form-approval.json):
  contact form at `/form/contact` that waits for Approval, then posts
  an approved reply by HTTP or marks a rejected contact.
- [daily-report.json](../../examples/daily-report.json): scheduled
  morning run that fetches metrics, formats a report in JavaScript, and
  posts it to a webhook.
- [webhook-transform.json](../../examples/webhook-transform.json):
  published webhook at `/hook/transform` that normalizes an order in
  JavaScript and replies with Respond.
- [telegram-bot.json](../../examples/telegram-bot.json): Telegram bot
  that answers messages with an AI step with memory and sends the reply
  back to the chat. Connect an AI credential and a Telegram bot
  credential.
- [error-alert.json](../../examples/error-alert.json): Error trigger
  that posts failure details to an alert webhook. Publish it, then set
  it as another workflow's `error_workflow`.

## Placeholder endpoints and internet access

`http.json` calls `https://httpbin.org/get` and needs internet access.
These files call placeholder `example.com` endpoints and fail until you
replace them with your own URLs in the step settings:

- `contact-form-approval.json`:
  `https://api.example.com/contact-replies`
- `daily-report.json`: `https://api.example.com/daily-metrics` and
  `https://hooks.example.com/daily-report`
- `error-alert.json`: `https://hooks.example.com/alerts`

## Placeholder credentials

Examples that need credentials use placeholder credential IDs such as
`00000000-0000-4000-8000-000000000001`. Importing them works and
validation passes, but runs need real credentials:

1. Create the credential in **Settings**, **Credentials**.
2. Open the workflow and choose that credential in each step that needs
   it.
3. Save, then test or publish.

Credentials are referenced by ID in workflow files, so exported files
never contain secrets.

## Validate every example

```bash
for f in examples/*.json; do \
  ./target/release/ironpipe validate "$f" || exit 1; \
done
```

The documentation check also validates all examples and is run with:

```bash
node docs/guide/check-docs.mjs
```

## Trying examples without a server

Examples with a manual trigger run offline:

```bash
./target/release/ironpipe run examples/hello.json \
  --input '{"name":"Ada"}'
./target/release/ironpipe run examples/branching.json \
  --input '{"urgent":true}'
```

Workflows with webhook, schedule, form, chat, Telegram, or error
triggers, and steps that wait, respond, or run another workflow, need
`ironpipe serve`. See the [Quick start](getting-started.md) and the
[CLI reference](cli.md).
