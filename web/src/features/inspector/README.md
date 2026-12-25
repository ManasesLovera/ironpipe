# Step inspector

Settings and data of one step, generated from its descriptor.

## Use

```tsx
<Inspector node={node} descriptor={descriptor} onChange={save} onClose={deselect} />
```

The component fills its container, opens a wide view on request, and becomes a sheet
below 900px. `onChange` receives every storable change, including ones with missing
values, because drafts may be saved with problems. Half-typed JSON and numbers are held
back. `onTest` is not called while a visible field has a problem.

## Plug-in components

Pass these in `components`. Their props are documented in `types.ts`.

| Component | Fallback | Replaced by |
| --- | --- | --- |
| `ExpressionEditor` | Monospace input or text area | Task 26 |
| `CredentialForm` | Inputs from `GET /api/credential-types` | Task 29 |

Define them outside render, so React does not remount them on each change.

## Dragging values

Schema rows of the data viewer are draggable. The drag data type `PATH_MIME` holds the
field's JSON path inside an item, where `0` stands for any list entry.
