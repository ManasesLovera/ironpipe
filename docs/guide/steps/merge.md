# Merge

Combines items from two inputs. Settings:
[Merge reference](../../reference/steps/logic-merge.md). Inputs
`input_a` and `input_b`, output `main`.

Connect the first group to `input_a` and the second to `input_b` in the
edge settings.

## Modes

- **Append** (`append`, default): all `input_a` items followed by all
  `input_b` items.
- **Combine by position** (`position`): pairs items at the same index.
  When both exist, their fields are merged with `input_b` winning on
  duplicate keys. With **Keep unmatched items** on, extra items from the
  longer side are kept; off, only paired items are kept.
- **Combine by matching field** (`match_field`): matches items whose
  dot path field has the same typed value. Merged items combine both
  objects with `input_b` winning. With **Keep unmatched items** on,
  unmatched items from either side are kept too.

## Example

```json
{
  "id": "join",
  "type": "logic.merge",
  "type_version": 1,
  "name": "Join customer and orders",
  "params": {
    "mode": "match_field",
    "match_field": "customer_id",
    "keep_unmatched": false
  }
}
```

Edges for this step use `"input": "input_a"` and
`"input": "input_b"`.
