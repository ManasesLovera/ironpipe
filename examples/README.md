# ironpipe examples

Each JSON file is an ironpipe workflow in format 1. Validate one with
`ironpipe validate FILE`, run a manual example with
`ironpipe run FILE --input ...`, or import it in the app under
**New workflow**, **Import file**. The app's **Examples** tab lists the
templates built into the editor; the files in this folder are imported
with **Import file**.

| File | Trigger | Needs |
| --- | --- | --- |
| `hello.json` | Manual | Nothing |
| `branching.json` | Manual | Nothing |
| `http.json` | Manual | Internet for httpbin.org |
| `support-chatbot.json` | Chat | AI credential |
| `contact-form-approval.json` | Form | Own endpoint URL |
| `daily-report.json` | Schedule | Two own endpoint URLs |
| `webhook-transform.json` | Webhook | Nothing |
| `telegram-bot.json` | Telegram | AI and Telegram |
| `error-alert.json` | Error | Own alert URL |

Examples that need credentials contain placeholder credential IDs. After
importing, connect a real credential and choose it in the step settings.

Placeholder endpoints to replace before running:

- `contact-form-approval.json`: `https://api.example.com/contact-replies`
- `daily-report.json`: `https://api.example.com/daily-metrics` and
  `https://hooks.example.com/daily-report`
- `error-alert.json`: `https://hooks.example.com/alerts`

See [the examples guide](../docs/guide/examples.md) for details about
each workflow.
