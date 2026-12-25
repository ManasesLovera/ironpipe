# Triggers and steps

This page lists every trigger and step. Detailed settings are
generated from the step descriptors in the
[step reference](../reference/steps.md).

## Triggers

- [Manual](triggers/manual.md) (`trigger.manual`): run by hand from the
  editor, API, or CLI.
- [Webhook](triggers/webhook.md) (`trigger.webhook`): an HTTP request
  to `/hook/{path}`.
- [Schedule](triggers/schedule.md) (`trigger.schedule`): an interval or
  five-field cron expression.
- [Form](triggers/form.md) (`trigger.form`): a public form at
  `/form/{path}`.
- [Chat](triggers/chat.md) (`trigger.chat`): a public chat page at
  `/chat/{path}`.
- [Telegram](triggers/telegram.md) (`trigger.telegram`): messages to a
  Telegram bot.
- [Workflow call](triggers/workflow-call.md)
  (`trigger.workflow_call`): called by the Run workflow step.
- [Error](triggers/error.md) (`trigger.error`): another published
  workflow failed.

## Logic steps

- [Set](steps/set.md) (`logic.set`): add, replace, remove, or keep
  fields.
- [If](steps/if.md) (`logic.if`): route items to `true` or `false`.
- [Switch](steps/switch.md) (`logic.switch`): route items by ordered
  rules with a fallback.
- [Filter](steps/filter.md) (`logic.filter`): keep matching items.
- [Merge](steps/merge.md) (`logic.merge`): combine two inputs.
- [Wait](steps/wait.md) (`logic.wait`): pause for a time, webhook, or
  form.
- [Approval](steps/approval.md) (`logic.approval`): pause for a person's
  decision.
- [Stop with error](steps/stop-with-error.md) (`logic.stop`): fail the
  run with a custom error.

## Action steps

- [JavaScript](steps/javascript.md) (`action.script`): transform items
  with JavaScript.
- [HTTP Request](steps/http-request.md) (`action.http`): call an HTTP
  API.
- [Respond](steps/respond.md) (`action.respond`): answer a webhook
  request.
- [Run workflow](steps/run-workflow.md) (`action.run_workflow`): run
  another published workflow.
- [Telegram](steps/telegram.md) (`action.telegram`): send a Telegram
  message.

## AI steps

- [AI](steps/ai.md) (`ai.generate`): generate text or structured JSON
  with a model.

## Shared step settings

Every step also has `on_error`, `always_output`, `retry`, `timeout_ms`,
`disabled`, `notes`, and `mock_output`, described in
[Concepts](concepts.md).
