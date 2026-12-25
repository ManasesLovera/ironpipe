# Concepts

## Workflows and steps

A workflow is a directed acyclic graph of steps. Each step has a unique
ID, a type such as `action.http`, a display name, a canvas position, and
a `params` object. Edges connect an output port of one step to an input
port of another.

- **Triggers** start runs. They have no inputs and their outputs pass
  the starting items through.
- **Steps** transform data, branch, call services, or pause the run.

A workflow can have several triggers. A run starts at one trigger, and
only steps reachable from that trigger take part. The graph has no
cycles.

The JSON file format is described in
[plan/ARCHITECTURE.md](../../plan/ARCHITECTURE.md). Files reject unknown
fields and report the JSON path of any problem.

## Items and ports

Data flows as a list of **items**, each with a `json` object. A step
receives items per input port and emits them per output port. Most steps
have one input and one output named `main`.

- `logic.if` has `true` and `false` outputs.
- `logic.switch` has one output per rule plus `fallback`.
- `logic.wait` has `main` and `timeout`.
- `logic.approval` has `approved`, `rejected`, and `timeout`.
- `logic.merge` has `input_a` and `input_b` inputs.
- A step with `on_error: "error_output"` gains an `error` output.

An edge is **delivered** when its source emits items on that output, and
**skipped** when the output is empty or the source was skipped. A step
runs once when every incoming edge that takes part is delivered or
skipped. If all incoming edges were skipped, the step is skipped too.

With `always_output` enabled, a step that produces nothing emits one
item with an empty object.

## Expressions and scripts

Steps with text or JSON settings can use `{{ ... }}` expressions, which
read the current item and earlier steps. A string that is exactly one
expression keeps the result's JavaScript type; mixed text becomes text.
Expressions are resolved for each item unless the field is marked
**once**. See [Expressions](expressions.md).

The JavaScript step runs a script with the same values and returns an
object or an array of objects. See [Scripts](scripts.md).

## Runs

A run starts at one trigger. Up to four ready steps of a run execute at
once, and the run keeps each step's input, output, errors, and logs.
Runs have one of these modes:

| Mode | Meaning |
| --- | --- |
| `manual` | Started by the owner from the editor or the API |
| `test` | One test event for a draft trigger |
| `published` | Started by a published trigger |
| `error` | Started as an error workflow |

Run statuses are `queued`, `running`, `waiting`, `success`, `failed`,
and `cancelled`. Step statuses are `running`, `waiting`, `success`,
`failed`, `skipped`, and `cancelled`.

State is saved before a step starts and after it ends. When the server
restarts, queued runs start and a step that was in progress runs again
only if its descriptor is safe to repeat. Otherwise the run fails with
`interrupted`. Waiting runs stay waiting and resume from timers or
links.

## Errors, retries, and timeouts

Each step has these settings, with defaults shown:

```json
{
  "on_error": "stop",
  "always_output": false,
  "retry": { "max_attempts": 1, "delay_ms": 1000, "backoff": "fixed" },
  "timeout_ms": 60000,
  "mock_output": null
}
```

- `retry` covers errors marked retryable. `max_attempts` is 1 to 10 and
  `backoff` is `fixed` or `exponential`.
- `on_error` is `stop` (fail the run), `continue` (pass the input on
  with an `error` field added), or `error_output` (send the error to the
  `error` output).
- `timeout_ms` limits one attempt. `0` disables the step timeout.
- `mock_output` applies only to manual runs of a draft.
- A disabled step passes its `main` input to its `main` output.

Workflow settings hold the IANA timezone, the run timeout in active
milliseconds (`timeout_ms`), `save_runs` (`all`, `failed`, or `none`),
and the optional `error_workflow` ID.

## Credentials and variables

Credentials store secrets encrypted with the data directory's key. A
workflow references a credential by its ID and never contains the
secret. The API returns credential metadata and which fields are set,
never values.

Types are `basic` (`username`, `password`), `bearer` (`token`),
`header` (`name`, `value`), `ai` (`base_url`, optional `api_key`), and
`telegram` (`token`). AI and Telegram credentials support connection
tests.

Workspace **variables** are plain key and value pairs available to
expressions and scripts as `$vars`. Use variables for non-secret
configuration and credentials for secrets.

## Run history and retention

Finished runs are kept for 30 days by default (`run_retention_days`).
The retention service runs at startup and hourly. Queued, running, and
waiting runs are never deleted. See [Operations](../operations.md).

## Error workflows

Set a workflow's `error_workflow` to the ID of a published workflow with
an Error trigger. When a published run of that workflow fails, ironpipe
starts the error workflow once with details about the failure. Manual,
test, cancelled, and error runs never start another error workflow. See
the [Error trigger](triggers/error.md) and the
[error alert example](../../examples/error-alert.json).
