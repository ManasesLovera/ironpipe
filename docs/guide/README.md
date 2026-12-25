# ironpipe guide

ironpipe is a self-hosted workflow automation app. One binary, one
SQLite database, and one owner account run workflows built from triggers
and steps.

## Start here

- [Quick start](getting-started.md): build, start the server, and run a
  workflow in a few minutes.
- [Concepts](concepts.md): workflows, runs, items, steps, triggers, and
  data.
- [Examples](examples.md): ready-to-import workflows for common tasks.
- [Troubleshooting](troubleshooting.md): fixes for common problems.
- [Migrating ideas from n8n](n8n-migration.md): map n8n concepts to
  ironpipe without claiming direct file import.

## Reference pages

- [Expressions](expressions.md): the `{{ }}` syntax and the values
  available to it.
- [Scripts](scripts.md): JavaScript in the JavaScript step.
- [Triggers and steps](triggers-and-steps.md): short index of every
  trigger and step.
- [Step reference](../reference/steps.md): generated from the step
  descriptors, with every setting.
- [HTTP API](api.md): routes, authentication, and request shapes.
- [Command line](cli.md): every `ironpipe` command and flag.
- [Operations](../operations.md): backups, restores, retention,
  monitoring, reverse proxies, and disaster recovery.

## Individual triggers

- [Manual trigger](triggers/manual.md)
- [Webhook trigger](triggers/webhook.md)
- [Schedule trigger](triggers/schedule.md)
- [Form trigger](triggers/form.md)
- [Chat trigger](triggers/chat.md)
- [Telegram trigger](triggers/telegram.md)
- [Workflow call trigger](triggers/workflow-call.md)
- [Error trigger](triggers/error.md)

## Individual steps

- [Set](steps/set.md)
- [If](steps/if.md)
- [Switch](steps/switch.md)
- [Filter](steps/filter.md)
- [Merge](steps/merge.md)
- [Wait](steps/wait.md)
- [Approval](steps/approval.md)
- [JavaScript](steps/javascript.md)
- [HTTP Request](steps/http-request.md)
- [AI](steps/ai.md)
- [Respond](steps/respond.md)
- [Run workflow](steps/run-workflow.md)
- [Telegram](steps/telegram.md)
- [Stop with error](steps/stop-with-error.md)
