# Expressions

An expression is JavaScript inside `{{ ... }}` in any setting that
allows expressions. The editor marks these fields and offers suggestions
from earlier steps, and the API endpoint `POST /api/expressions/preview`
resolves one against a stored run.

```text
{{ $json.customer.name }}
Hello, {{ $json.name }}!
{{ $json.items.length > 0 ? "ready" : "empty" }}
```

## Typing rules

- A string whose entire value is one expression keeps the result's
  type. `{{ $json.total }}` can return a number, boolean, object, or
  array.
- A string that mixes text and expressions becomes text.
- `null` and `undefined` become empty text inside mixed strings.
- Expressions are resolved for each item. A setting marked **once** is
  resolved with the first item only.

Expressions are resolved recursively in strings inside JSON and list
settings that allow expressions.

## Available names

| Name | Value |
| --- | --- |
| `$json` | The current item's JSON object |
| `$items` | Array of every input item's JSON, without a `json` wrapper |
| `$index` | Index of the current item |
| `$steps.<id>` | A finished step: `json` is its first item, `items` is all |
| `$run` | `{ id, mode, started_at }` |
| `$workflow` | `{ id, name }` |
| `$vars` | Workspace variables, keyed by name |
| `$now` | Current time as ISO 8601 text with the workflow timezone offset |

`$steps.<id>.items` has the same shape as `$items`: plain JSON objects
without the `json` wrapper. For example, after an HTTP Request step
named `fetch` with step ID `fetch`, the response body is
`$steps.fetch.json.body`.

## Common patterns

Read a nested value with a fallback:

```text
{{ $json.customer?.email ?? "unknown" }}
```

Route a condition with a comparison. This is useful in the **If**
expression mode and in **Filter**:

```text
{{ $json.total >= 100 && $json.country === "DO" }}
```

Build a list of names with array methods:

```text
{{ $items.map((item) => item.name).join(", ") }}
```

Use a workflow variable:

```text
{{ $vars.support_email }}
```

Reference an earlier step's output item count:

```text
{{ $steps.fetch.items.length }}
```

## Operators and conditions

Conditions in If, Switch, and Filter support these operators. The unary
operators ignore the right side.

- Any type: `equals`, `not_equals`, `exists`, `not_exists`, `is_empty`,
  `is_not_empty`
- Text: `contains`, `not_contains`, `starts_with`, `ends_with`,
  `matches`
- Numbers: `greater`, `greater_or_equal`, `less`, `less_or_equal`
- Dates: `before`, `after`
- Booleans: `is_true`, `is_false`

`contains` and `not_contains` also work on lists. `matches` takes a
regular expression pattern.

## Limits

| Limit | Expression | Script |
| --- | --- | --- |
| Time | 250 ms | 10 s |
| Memory | 16 MB | 64 MB |
| Output | 1 MB | 10 MB |

Expressions have no network, file, process, or module access. Use the
JavaScript step for longer logic and the HTTP Request step for network
calls.
