# Filter

Keeps only the items that match the conditions or expression. Settings:
[Filter reference](../../reference/steps/logic-filter.md). Input
`main`, output `main`.

## Modes

- **Conditions** (`conditions`, default): the same conditions object as
  [If](if.md), with `match` set to `all` or `any`.
- **Expression** (`expression`): an expression returning true or false,
  such as `{{ $json.total > 100 }}`.

Items that do not match are dropped. If no item matches, the output is
empty, so steps connected after it are skipped.

## Example

```json
{
  "id": "big_orders",
  "type": "logic.filter",
  "type_version": 1,
  "name": "Only big orders",
  "params": {
    "mode": "expression",
    "expression": "{{ $json.total > 100 }}"
  }
}
```

Use [If](if.md) instead when both groups of items need further steps.
