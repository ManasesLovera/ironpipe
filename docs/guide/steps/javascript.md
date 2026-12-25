# JavaScript

Transforms item data with JavaScript. Settings:
[JavaScript reference](../../reference/steps/action-script.md). Input
`main`, output `main`.

The script runs in a sandbox with `$json`, `$items`, `$index`, `$steps`,
`$run`, `$workflow`, `$vars`, and `$now`, and must return an object or
an array of objects. See [Scripts](../scripts.md) for the full guide,
limits, and logging.

## Modes

- **Once for all items** (`mode: "all"`, default): one call with every
  item in `$items`. Return one object or an array of objects.
- **Once for each item** (`mode: "each"`): one call per item with
  `$json` and `$index`. Return one object or an array of objects for
  that item.

## Example

[webhook-transform.json](../../../examples/webhook-transform.json)
normalizes an order payload:

```json
{
  "id": "normalize",
  "type": "action.script",
  "type_version": 1,
  "name": "Normalize order",
  "params": {
    "mode": "all",
    "code": "const b = $json.body;\nreturn { id: b.id };"
  }
}
```

The default code shown in the editor maps `$items` and adds a
`processed` field to each item.
