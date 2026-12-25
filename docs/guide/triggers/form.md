# Form trigger

Starts a workflow when someone submits a public form. Settings:
[Form trigger reference](../../reference/steps/trigger-form.md).

Published workflows show the form at `/form/{path}`.

## Input

The submission becomes one item. Each field's key maps to its value:

- `text`, `long_text`, `email`, and `date` become strings.
- `number` becomes a JSON number, or `null` when left empty.
- `checkbox` becomes `true` or `false`.
- `select` becomes the chosen option string.
- `hidden` keeps the value from the query string or its default.

Required fields are checked before the run starts. Invalid submissions
show the form again with the typed values kept.

## Settings

- **Path**: URL segment for `/form/{path}`. Use letters, digits, `-`,
  `_`, `.`, `~`, and `/`; no leading or trailing slash.
- **Form title** and **Description**: shown above the fields.
- **Fields**: ordered list of field definitions with `key`, `label`,
  `type`, `required`, `placeholder`, and `options`. `type` is `text`,
  `long_text`, `email`, `number`, `date`, `select`, `checkbox`, or
  `hidden`. `options` is a list of strings for `select`.
- **After submission**: `message` shows a confirmation, `redirect` sends
  the visitor to a URL, and `last_step` shows the last step output.
- **Confirmation message**, **Redirect URL**, **Submit button label**.

Submissions are limited to 10 per minute per visitor, form, and path. A
successful submission uses a redirect so refreshing the page never
starts a second run.

## Example

[contact-form-approval.json](../../../examples/contact-form-approval.json)
collects a name, email, and message, then waits for an approval before
sending the reply.

```json
{
  "id": "form",
  "type": "trigger.form",
  "type_version": 1,
  "name": "Contact form",
  "params": {
    "path": "contact",
    "title": "Contact us",
    "fields": [
      {
        "key": "email",
        "label": "Email address",
        "type": "email",
        "required": true,
        "placeholder": "ada@example.com",
        "options": []
      }
    ],
    "ending": "message",
    "ending_message": "Thanks! Your message is waiting for review."
  }
}
```
