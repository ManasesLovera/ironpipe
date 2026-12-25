# Switch

Routes each item to named outputs using ordered rules, with a fallback.
Settings: [Switch reference](../../reference/steps/logic-switch.md).
Input `main`, one output per rule plus `fallback`.

## Rules

Each rule has a unique `name` and a `conditions` object. Output names
cannot be `fallback` or `error`, and cannot contain expressions.

- **First matching rule** (`match_mode: "first"`, default): the first
  rule whose conditions match receives the item.
- **All matching rules** (`match_mode: "all"`): the item goes to every
  matching rule output. If you need only one decision, use `first`.

Items that match no rule go to `fallback`. Empty outputs leave their
edges skipped.

## Example

```json
{
  "id": "route",
  "type": "logic.switch",
  "type_version": 1,
  "name": "Route by status",
  "params": {
    "match_mode": "first",
    "rules": [
      {
        "name": "paid",
        "conditions": {
          "match": "all",
          "conditions": [
            {
              "left": "{{ $json.status }}",
              "operator": "equals",
              "right": "paid"
            }
          ]
        }
      }
    ]
  }
}
```

Connect edges from `paid` or `fallback` on the step's outputs.
