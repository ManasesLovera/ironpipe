# Set

Adds, replaces, removes, or keeps fields on each item. Settings:
[Set reference](../../reference/steps/logic-set.md). Input `main`,
output `main`.

## Modes

- **Add or replace fields** (`add_replace`): sets each listed field path.
  An existing value is replaced; missing parent objects are created.
- **Remove fields** (`remove`): removes each listed path.
- **Keep only listed fields** (`keep_only`): keeps the listed paths and
  drops the rest.

## Field types

Each field in **Fields** has a dot `path`, a `type`, and a `value` that
can use expressions. Types are `string`, `number`, `boolean`, `json`,
and `null`. With type `json`, a string value is parsed as JSON; an
expression that returns an object or array works as is.

Paths use dots, such as `customer.tier` or `items.0.status`. The
segments `__proto__`, `prototype`, and `constructor` are rejected.

## Example

```json
{
  "id": "add_priority",
  "type": "logic.set",
  "type_version": 1,
  "name": "Mark priority",
  "params": {
    "mode": "add_replace",
    "fields": [
      { "path": "priority", "type": "string", "value": "high" },
      { "path": "total", "type": "number", "value": "{{ $json.total }}" }
    ]
  }
}
```

See [hello.json](../../../examples/hello.json) and
[branching.json](../../../examples/branching.json).
