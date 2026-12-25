# ironpipe examples

Each JSON file is an ironpipe workflow in format 1. Validate one with
`ironpipe validate FILE`, run a manual example with
`ironpipe run FILE --input ...`, or import it in the app under
**New workflow**, **Import file**.

| File | Trigger | Needs |
| --- | --- | --- |
| `hello.json` | Manual | Nothing |
| `branching.json` | Manual | Nothing |
| `http.json` | Manual | Nothing |
| `support-chatbot.json` | Chat | AI credential |
| `contact-form-approval.json` | Form | Nothing |
| `daily-report.json` | Schedule | Nothing |
| `webhook-transform.json` | Webhook | Nothing |
| `telegram-bot.json` | Telegram | AI and Telegram |
| `error-alert.json` | Error | Nothing |

Examples that need credentials contain placeholder credential IDs. After
importing, connect a real credential and choose it in the step settings.
See [the examples guide](../docs/guide/examples.md) for details about
each workflow.
