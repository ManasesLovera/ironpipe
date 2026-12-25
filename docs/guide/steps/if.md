# If

Sends each item to `true` or `false` based on conditions or an
expression. Settings: [If reference](../../reference/steps/logic-if.md).
Input `main`, outputs `true` and `false`.

## Modes

- **Conditions** (`conditions`, default): a conditions object with
  `match` set to `all` or `any` and a `conditions` list of rules. Each
  rule has `left`, `operator`, and `right`. The left and right values can
  use expressions. See [Expressions](../expressions.md) for the
  operators.
- **Expression** (`expression`): a single expression that returns true
  or false, such as `{{ $json.urgent }}`.

Each item is evaluated separately. Items that match go to `true`; the
rest go to `false`. An output with no items leaves its edges skipped.

## Example

```json
{
  "id": "urgent",
  "type": "logic.if",
  "type_version": 1,
  "name": "Is it urgent?",
  "params": {
    "mode": "conditions",
    "conditions": {
      "match": "all",
      "conditions": [
        {
          "left": "{{ $json.priority }}",
          "operator": "equals",
          "right": "urgent"
        }
      ]
    }
  }
}
```

[branching.json](../../../examples/branching.json) routes urgent items to a
high-priority step and the rest to a normal-priority step.
