# Scripts

The **JavaScript** step runs code in a sandbox with the same values that
expressions use. It has no network, file, process, or module access.

```javascript
// Runs once for all items by default.
const total = $items.reduce((sum, item) => sum + item.total, 0);
return {
  count: $items.length,
  total,
  generated_at: $now,
};
```

## Modes

- **Once for all items** (`mode: "all"`, the default) runs once. Use
  `$items` for every input item and return an object or an array of
  objects.
- **Once for each item** (`mode: "each"`) runs once per item with
  `$json` set to that item and `$index` set to its position. Return one
  object, or an array of objects for that item.

The script must return an object or an array of objects. Any other
result fails the step with `invalid_script_output`.

## Available names

The script sees `$json`, `$items`, `$index`, `$steps`, `$run`,
`$workflow`, `$vars`, and `$now`, with the same shapes as in
[Expressions](expressions.md). `$items` and `$steps.<id>.items` are
arrays of plain JSON objects.

## Logging

`console.log`, `console.info`, `console.debug`, `console.warn`, and
`console.error` add lines to the step log without failing the run. Lines
written before a script fails or times out are kept in the step log.
Output is bounded; a truncation notice is added when the limit is
reached.

```javascript
console.log("processing", $items.length, "items");
return $items.filter((item) => item.active);
```

## Errors

A thrown error fails the step with the message, line, column, and the
log lines captured before the failure. Syntax errors are reported before
the script runs.

```javascript
if (!$json.email) {
  throw new Error("The customer has no email address.");
}
return { email: $json.email, sent: true };
```

## Limits

| Limit | Script |
| --- | --- |
| Time | 10 s |
| Memory | 64 MB |
| Output | 10 MB |

Use the **Set** step for simple field changes, **If**, **Switch**, and
**Filter** for branching, and this step when you need JavaScript.
