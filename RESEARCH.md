# n8n research

Findings from exploring a local n8n 3.7.6 Community Edition on 2026-12-25, and what they
mean for ironpipe.

## Scope and limits

- Built and ran workflows for the manual, webhook, form, chat, and schedule triggers, plus
  wait, error handling, and JavaScript.
- Built an AI agent workflow but did not run it, because no model was connected.
- Did not run loops, merges, sub-workflows, or data tables.
- Read pages as text, so this does not judge visual design.
- Performance numbers come from one laptop and are only indicative.

## What works well

### Editor

- A step opens with input, settings, and output side by side.
- Expressions show their result below the field.
- Every field can switch between a fixed value and an expression.
- Input and output can be viewed as schema, table, or JSON.
- Lines show item counts after a run, and condition branches are labeled.
- Steps without data offer "Execute previous nodes" or mock data.
- A command bar covers steps, workflows, settings, and navigation.
- `N` opens the step menu, which is grouped by purpose.

### Runs and errors

- Per-step options: retry on fail, on error, always output data, execute once, and notes.
- A workflow can name an error workflow. It receives the error, last step, run ID, and run
  link.
- Past runs open on the canvas and offer "Debug in editor".
- Paused runs resume through a URL. A request without its signature returned 401.
- Workflow settings cover timezone, timeout, and which run data to save.

### Publishing

- Drafts are separate from published versions.
- Publishing asks for a version name and an optional description.

## Trigger behavior

| Trigger | Observed behavior |
| --- | --- |
| Manual | Runs from the editor and shows results on the canvas |
| Webhook | Responds immediately, after the last step, or from a respond step |
| Form | Hosted page with required fields and a custom ending page |
| Chat | Hosted page that replied with the last step's output |
| Schedule | A 10-second interval ran on time; has a policy for missed runs |
| Error | Started automatically when another published workflow failed |

Webhook steps receive `headers`, `params`, `query`, `body`, `webhookUrl`, and
`executionMode`.

## Measurements

| Measure | Result |
| --- | --- |
| Node types | 896, of which 109 are triggers |
| Webhook with a JavaScript step, first call | About 2 s |
| Same webhook, 20 sequential calls | 89 ms minimum, 101 ms median, 2135 ms maximum |
| Main container memory | About 500 MB |
| JavaScript runner container memory | About 91 MB |
| Main image size | 1.87 GB |
| Runner image size | 945 MB |

## Weak points

- Searching "http" also lists unrelated PDF and WhatsApp add-ons.
- A failed webhook returns only "Error in workflow", with no run ID.
- `$now` used New York time instead of the user's timezone.
- Variables need a paid plan, and version history is limited to 1 day.
- A chatbot needs separate nodes for chat, model, memory, and tools.

## Decisions for ironpipe

These are proposals until confirmed.

### Add to v1

- Retries and an on-error setting for each step
- Error workflows
- Draft and published versions
- Mock data for steps
- Variables and full version history
- A timezone question at first setup
- A run ID in webhook error responses
- One AI step, with model and memory as settings

### Design into the engine from the start

- Save run state after each step, so waits, multi-page forms, and approvals can resume.
- Sign resume URLs.
- Run JavaScript in-process with QuickJS, with time and memory limits.
- Give schedules a missed-run policy: skip, or run the latest.
- Record item counts, timing, and errors for each step.

### Leave for later

- Agents with tools
- Evaluations and insights
- An add-on marketplace
- Distributed workers

## Open questions

- Which chat channel comes first: web only, Telegram, WhatsApp, or Discord?
- Is ironpipe for personal use, open source, or a product?
- How long should run data be kept by default?
