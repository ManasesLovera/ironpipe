# Workflow call trigger

Starts a workflow when another workflow calls it with the Run workflow
step. Settings:
[Workflow call reference](../../reference/steps/trigger-workflow-call.md).

Only published workflows can be called. The child run inherits the
caller's run mode and receives the caller's items. Its output returns to
the calling step when **Wait for completion** is enabled.

## Input

The trigger passes the caller's items to its `main` output unchanged.
It has no settings.

## Notes

- Use the [Run workflow step](../steps/run-workflow.md) with this
  workflow's ID. The caller runs once with all items or once per item.
- The caller must wait when it needs the child's output. A child that
  waits suspends the caller too.
- Chains of child workflows are limited in depth so a cycle cannot run
  forever.

## Example

```json
{
  "id": "called",
  "type": "trigger.workflow_call",
  "type_version": 1,
  "name": "Called by another workflow",
  "params": {}
}
```

In the calling workflow:

```json
{
  "id": "run_child",
  "type": "action.run_workflow",
  "type_version": 1,
  "name": "Run helper",
  "params": {
    "workflow": "CHILD-WORKFLOW-ID",
    "mode": "all",
    "wait": true
  }
}
```
