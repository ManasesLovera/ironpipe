# Manual trigger

Starts a workflow when you run it by hand. Settings:
[Manual trigger reference](../../reference/steps/trigger-manual.md).

## When it runs

- The editor's **Test run** action, from the trigger picker.
- `POST /api/workflows/{id}/run` on a draft or published workflow, with
  an optional `trigger_node`, `input`, and `target_node`.
- `ironpipe run FILE` on the command line.
- A published version via the API, which starts a `published` run.

## Input

A manual run passes the items it is given. Without input, the workflow
receives one empty object item. The CLI accepts a JSON object, an array
of objects, or `@FILE` with `--input`.

The trigger passes its `main` input to its `main` output unchanged. It
has no settings.

## Example

```json
{
  "id": "start",
  "type": "trigger.manual",
  "type_version": 1,
  "name": "Manual trigger",
  "params": {}
}
```

Every example that has no external trigger uses this step, such as
[hello.json](../../../examples/hello.json).
