# Run workflow

Runs another published workflow. Settings:
[Run workflow reference](../../reference/steps/action-run-workflow.md).
Input `main`, output `main`.

The called workflow must be published and start with a
[Workflow call trigger](../triggers/workflow-call.md). Its ID is the
**Workflow** setting; expressions can choose it per item.

## Settings

- **Workflow**: ID of the published workflow to run.
- **Mode**: `all` runs once with all input items; `each` runs once for
  each item. In `each` mode, **Concurrency** from 1 to 16 (default 4)
  starts calls in parallel while keeping result order.
- **Wait for completion** (default on): the step waits for the child run
  and emits its output items on `main`. When off, the step emits one item
  with `run_id` for each started run.

If the called workflow waits, the caller suspends too and resumes when
the child finishes. A failed child fails the calling step with
`child_failed` and details for the child run.

The step is not safe to repeat after a crash, so an interrupted caller
fails with `interrupted` instead of starting a second child run.

## Example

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
