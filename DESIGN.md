# ironpipe design system

The single source of truth for how ironpipe looks and behaves.

- **Style:** Graphite. Neutral greys, a black or white primary action, color only for status.
- **Stack:** Preact, Bun, Tailwind v4, shadcn/ui, React Flow, Lucide icons.
- **Themes:** light and dark, following the operating system by default.

## Principles

1. **The workflow comes first.** The interface stays grey so nodes and their status stand out.
2. **Color means status.** Blue, green, red, and yellow never decorate.
3. **Never color alone.** Each status also has an icon and a word.
4. **Show the data.** Users can see what went in and out of every step.
5. **One primary action per view.** Everything else is a quieter button.

## Color

### Interface colors

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `--background` | `#f5f5f6` | `#0c0c0d` | Canvas and page |
| `--panel` | `#ffffff` | `#151517` | Top bar, sidebars, inspector |
| `--card` | `#ffffff` | `#1e1e21` | Nodes, inputs, dialogs, menus |
| `--hover` | `#ececee` | `#2a2a2e` | Hover, highlighted row, icon tile |
| `--foreground` | `#18181b` | `#f5f5f6` | Main text |
| `--muted-foreground` | `#66666e` | `#a0a0a8` | Hints, metadata, placeholders |
| `--border` | `#dcdce0` | `#323237` | Dividers and card outlines |
| `--input` | `#85858e` | `#74747d` | Outlines of form controls |
| `--edge` | `#85858e` | `#74747d` | Canvas connections |
| `--ring` | `#18181b` | `#f5f5f6` | Focus and selection |
| `--primary` | `#18181b` | `#f5f5f6` | Primary button, checked controls |
| `--primary-hover` | `#3a3a40` | `#d4d4d8` | Primary button on hover |
| `--primary-foreground` | `#ffffff` | `#151517` | Text on primary |

### Status colors

| Status | Token | Light | Dark | Lucide icon |
| --- | --- | --- | --- | --- |
| Not run | `--muted-foreground` | `#66666e` | `#a0a0a8` | `circle` |
| Running | `--status-running` | `#1d5fc4` | `#7db4f5` | `loader-circle` |
| Success | `--status-success` | `#1b7040` | `#7ccf98` | `circle-check` |
| Failed | `--status-failed` | `#b92b2b` | `#ff9a90` | `circle-x` |
| Waiting | `--status-waiting` | `#7d5700` | `#e6c15c` | `clock` |

Destructive buttons and field errors use the failed color.

### Contrast

- Text, including muted and status text: at least 4.5:1 on every surface.
- Control outlines, edges, and focus rings: at least 3:1.
- `--border` is decorative, so it is never the only sign that something is interactive.

## Typography

Inter for the interface. JetBrains Mono for code, expressions, and JSON. Bundle both with
the app so it works offline.

| Token | Size | Weight | Use |
| --- | --- | --- | --- |
| `--text-2xl` | 26px | 600 | Page title |
| `--text-xl` | 20px | 600 | Section title |
| `--text-lg` | 16px | 600 | Panel and dialog title |
| `--text-base` | 14px | 400 | Body, inputs; 500 for buttons, 600 for node names |
| `--text-sm` | 13px | 500 | Field labels; 400 for code |
| `--text-xs` | 12px | 400 | Hints; 500 for status and table headers |

Line height is 1.45 for text, 1.25 for node names, and 1.55 for code. Use sentence case
everywhere, and tabular figures for durations and counts.

## Spacing

The base is 4px: 4, 8, 12, 16, 24, 32, 48.

- 8px between related controls
- 16px between fields and as panel padding
- 24px as dialog padding
- 32px or more between page sections

## Shape and elevation

| Token | Value | Use |
| --- | --- | --- |
| `--radius-sm` | 6px | Icon tiles, menu rows |
| `--radius-md` | 8px | Buttons, inputs, code blocks |
| `--radius-lg` | 10px | Nodes, panels, dialogs |
| `--radius-full` | 999px | Badges, switches |
| `--shadow-node` | `0 1px 2px` | Nodes |
| `--shadow-overlay` | `0 12px 32px` | Dialogs, menus, toasts |

Borders are 1px. Panels have a border and no shadow. Only things that float get
`--shadow-overlay`.

## Motion

- 120ms for hover and toggles, 200ms for panels and dialogs.
- Easing is `cubic-bezier(0.2, 0, 0, 1)`.
- Only running steps animate continuously.
- With reduced motion on, durations drop to 0 and the running icon stays still.

## Icons

Lucide with a 1.75 stroke: 16px in controls, 18px in node tiles. Integrations use their
own logo.

## App layout

| Area | Size | Contents |
| --- | --- | --- |
| Top bar | 52px tall | Workflow name, active switch, Test run, Publish |
| Canvas | Remaining space | The workflow |
| Inspector | 320px wide, resizable | Settings and data for the selected step |
| Run history | 140px tall, collapsible | Recent runs, below the canvas |

The inspector is hidden when nothing is selected. There is no permanent node sidebar;
steps are added from the add-step menu.

## Canvas

### Node anatomy

A card 200px wide and at least 68px tall, with 10px by 12px padding:

1. A 32px icon tile for the step type, on `--hover`
2. The step name, up to two lines
3. A status label
4. An input handle on the left and output handles on the right

Triggers have a fully rounded left side and no input handle, so the start of a workflow is
recognizable without color.

### Node states

| State | Appearance |
| --- | --- |
| Not run | Default border, muted label |
| Running | Blue border and label, rotating icon |
| Success | Default border, green label |
| Failed | Red border and label |
| Waiting | Yellow border and label |
| Selected | 2px `--ring` outline, 2px away from the card |
| Disabled | Dashed border, muted text, "Skipped" label |
| Needs setup | Default border, "Needs setup" label with a warning icon |

Success keeps the default border so a finished workflow stays calm and failures stand out.
Selection combines with any state.

### Edges

- Curved, 1.5px, in `--edge`.
- After a run, the path taken is 2.5px in `--foreground`, labeled with its item count.
- Condition branches always carry a label, such as "yes" or "no".
- Error paths are dashed and red.
- Hovering an edge shows buttons to insert a step or delete the connection.
- Handles look 10px wide but accept clicks and drops within 24px.

### Canvas behavior

- Workflows run left to right on a 20px dotted grid that nodes snap to.
- The default gap between nodes is 60px across and 40px down.
- "Tidy up" arranges nodes automatically and can be undone.
- Below 50% zoom, nodes show only the icon and status.
- Zoom, fit, and undo controls sit at the bottom left. The minimap is off by default.

### Keyboard shortcuts

| Key | Action |
| --- | --- |
| `Ctrl+K` | Add a step |
| `Ctrl+Enter` | Test run |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo |
| `Ctrl+C` / `Ctrl+V` | Copy / paste steps as JSON |
| `Ctrl+D` | Duplicate |
| `D` | Enable or disable |
| `Delete` | Delete, with undo |
| `Arrow keys` | Move the selected step |
| `Tab` | Go to the next step |
| `Enter` | Open the inspector |
| `Shift+1` | Fit the workflow to the screen |

On macOS, use `Cmd` instead of `Ctrl`. Single-key shortcuts are off while typing.

## Components

### Button

34px tall, 14px side padding, `--radius-md`, weight 500.

| Variant | Appearance | Use |
| --- | --- | --- |
| Primary | `--primary` fill | The main action, once per view |
| Default | `--card` fill, `--border` outline | Other actions |
| Ghost | No fill or outline until hover | Low-priority actions and toolbars |
| Danger | Failed-color text and outline | Deleting or anything irreversible |
| Icon | 34px square | Toolbars. Needs an `aria-label` and a tooltip |

Disabled buttons are at 50% opacity. While an action runs, keep the label, show a spinner,
and block repeat clicks.

### Form fields

Inputs are at least 34px tall with a 1px `--input` outline on `--card`.

- Every field has a visible label. A placeholder is not a label.
- Hints and errors go below the field, linked with `aria-describedby`.
- Errors set `aria-invalid="true"`. Validate on blur, not on every key.
- Use a checkbox for options saved with a form, and a switch for changes that apply
  immediately, such as activating a workflow.

### Expression input

- Accepts plain text mixed with `{{ }}` expressions, in the monospace font.
- Shows the result from the last run below the field.
- Typing `{{` opens suggestions from earlier steps' output.
- Dragging a value from the data viewer inserts its expression.
- Script errors appear below the field like any other error.

### Status label

An icon and a word at 12px in the status color. As a badge, with an outline and
`--radius-full`, when it stands alone outside a node or table.

### Inspector

- Header: icon, editable step name, and a menu to duplicate, disable, or delete
- Tabs: Settings, Input, Output
- Footer: a "Test step" button

Changes save automatically. On small screens it becomes a full-height sheet.

### Data viewer

Shows step input and output as JSON or a table, with copy and search. Large objects are
collapsed and long lists load in parts. Credentials are always masked.

### Runs table

Start time, status, trigger, and duration, newest first. Selecting a run shows its
statuses and data on the canvas in read-only mode.

### Add-step menu

Opens with `Ctrl+K`, the `+` button, or by dropping a connection on empty canvas. Search is
focused on open. Results are grouped into triggers, logic, actions, and AI.

### Dialog

Up to 440px wide. Use only for decisions that must interrupt, such as deletion. Name the
item affected and the consequence. Focus starts on Cancel for destructive dialogs, `Esc`
closes, and focus returns to the button that opened it.

### Toast

Confirms a finished action, such as "Workflow published". It disappears after 5 seconds and
is announced to screen readers. Errors that need action stay on the page instead.

### Empty state

Says what is missing and offers one action to fix it.

### shadcn/ui mapping

| ironpipe | shadcn/ui |
| --- | --- |
| Button | `button` |
| Form fields | `input`, `textarea`, `select`, `switch`, `checkbox` |
| Status badge | `badge`, customized |
| Add-step menu | `command` in a `popover` |
| Inspector | `resizable` and `tabs`; `sheet` on small screens |
| Runs table | `table` |
| Dialog | `alert-dialog` |
| Toast | `sonner` |
| Expression input, data viewer, node, edge | Custom |

## Public form and chat pages

These are the pages end users see when a workflow uses a form or chat trigger.

- One centered column: 560px for forms, 720px for chat.
- Same tokens and form fields as the app, with no ironpipe navigation.
- The owner can set a logo, title, and primary color. If the chosen color has poor
  contrast, the button text switches between black and white.
- Visitor messages align right on `--primary`; replies align left on `--hover`.
- Forms show a clear confirmation or error after submitting and never lose typed input.
- These pages must work fully on phones.


## Agents screens

Agents use the same Graphite system: neutral surfaces, one primary action, and color
only for status and channel icons. Add **Agents** to the top navigation after
Workflows, with the `bot` Lucide icon.

### Agent list

- `/agents` lists agents as full-width rows on cards: name, one-line description,
  channel badges (`Web`, `API`, `WhatsApp`, `Instagram`, `Schedule`), and the last
  updated time.
- One primary action: **Create agent**. An empty state explains what an agent does
  and offers the same button.
- A row opens the agent builder. Delete lives in the builder's Settings tab, behind
  a confirmation dialog.

### Agent builder

- Header: back to Agents, agent name, a quiet **Test chat** button, and save status.
  Edits save automatically like the workflow editor and show a conflict dialog on a
  stale revision.
- Tabs: **Build**, **Knowledge**, **Sessions**, and **Settings**. The selected tab
  uses the underline style from the editor.
- **Build** holds cards in this order: Instructions, Model, Triggers, Tools,
  Guardrails, Budget, Schedule.
- The Model card has the primary credential and model picker (with **Load models**
  and manual model entry), temperature and maximum output, a reorderable fallback
  list with add and remove, memory switch and limit, and the web search switch with
  its Exa credential and result count.
- The Triggers card lists Web, API, WhatsApp Cloud, Instagram, and WhatsApp Web.
  Each has an enable switch and its fields. Meta channels show a copyable webhook
  URL. WhatsApp Web shows connection status and a **Connect** button that opens the
  QR pairing panel.
- The Tools card lists enabled workflow tools with name, description, workflow
  picker, trigger picker, and a JSON Schema editor for parameters. **Add tool**
  opens a dialog.
- The Guardrails card shows input and output rule switches with short fields for
  their options, plus one block message.
- The Budget card shows the switch, daily and monthly token limits, and usage bars
  for today and this month.
- The Schedule card shows the switch, a cron field with the next run times, and the
  prompt.
- The **Test chat** panel is 360px wide on desktop and a full-height sheet on small
  screens. It shows message bubbles, streaming text, tool-call rows with status,
  the answering model, token usage, and a **New conversation** action. It is the
  same chat surface as the public page.
- **Knowledge** has an upload control accepting Markdown, text, Word, CSV, and
  Excel files, with a list of files showing name, format, size, and delete. Upload
  errors appear in plain words next to the control.
- **Sessions** has a channel filter and a table of sessions: channel, user or key,
  messages, tokens, and last activity. Selecting one opens the transcript with
  role bubbles, collapsible tool-call details, model and token metadata, error
  labels, and a delete action.
- **Settings** has the public slug with a URL preview, name, description, and the
  delete action.
- All screens work from 390px to 1440px in both themes, with accessible switches,
  labels, and keyboard focus.

### Agent public chat and widget

- Public page `/agent/{slug}`: one centered column at most 720px wide, the agent
  title at the top, and no ironpipe navigation.
- Assistant bubbles align left on `--hover` with a small `bot` icon tile; visitor
  bubbles align right on `--primary` with `--primary-foreground` text and a
  `--radius-lg` corner.
- Replies render a safe Markdown subset (paragraphs, line breaks, emphasis, inline
  code, fenced code blocks, and links). Everything is escaped first. While text
  streams, a caret follows the last character; while waiting, three muted dots
  animate unless reduced motion is on.
- The composer is a growing textarea with a send button. Enter sends and
  Shift+Enter adds a line. Errors appear above the composer with a **Retry**
  action that resends the last message; typed text is never lost.
- The page follows the system light or dark theme, uses safe-area padding on
  phones, and announces new replies with `aria-live="polite"`.
- Widget script `/agent/{slug}/widget.js` adds a 56px round button with a `message-circle`
  icon at the bottom right with an accessible label, which opens a 380px by 600px
  panel (full width on small viewports) holding `/agent/{slug}?embed=1` in an
  iframe with the agent's allowed origins. Embed mode removes the page header and
  background and fills the frame.
- The password page for a protected web channel matches the existing chat password
  page.

## Accessibility

- Everything works with a keyboard, with a visible 2px focus ring.
- Nodes can be focused and announce their name, type, and status.
- Connections can be made without dragging, through "Connect to" in the node menu.
- Status changes during a run are announced politely, grouped to avoid noise.
- Focus order follows the workflow, not the order in which steps were added.

## Small screens

Below 900px, the app offers viewing, test runs, and run history. Editing the graph needs a
tablet or larger.

## Writing

- Name buttons after what they do: "Delete workflow", not "OK".
- Errors say what happened and what to do: "Create ticket returned 503. Try again or check
  the service."
- Use the same words everywhere: workflow, step, trigger, run, credential.
- "Step" is the user-facing word. "Node" is for code and documentation.

## Tokens in CSS

Copy this into the app's main stylesheet. Components use these tokens, never raw values.
`light-dark()` needs a browser from mid-2024 or later. To force a theme, set
`class="light"` or `class="dark"` on `<html>`.

```css
@import "tailwindcss";

@custom-variant dark (&:where(.dark, .dark *));

:root {
  color-scheme: light dark;

  --background: light-dark(#f5f5f6, #0c0c0d);
  --panel: light-dark(#ffffff, #151517);
  --card: light-dark(#ffffff, #1e1e21);
  --hover: light-dark(#ececee, #2a2a2e);
  --foreground: light-dark(#18181b, #f5f5f6);
  --muted-foreground: light-dark(#66666e, #a0a0a8);
  --border: light-dark(#dcdce0, #323237);
  --input: light-dark(#85858e, #74747d);
  --edge: light-dark(#85858e, #74747d);
  --ring: light-dark(#18181b, #f5f5f6);
  --primary: light-dark(#18181b, #f5f5f6);
  --primary-hover: light-dark(#3a3a40, #d4d4d8);
  --primary-foreground: light-dark(#ffffff, #151517);

  --status-success: light-dark(#1b7040, #7ccf98);
  --status-running: light-dark(#1d5fc4, #7db4f5);
  --status-failed: light-dark(#b92b2b, #ff9a90);
  --status-waiting: light-dark(#7d5700, #e6c15c);

  /* Names shadcn/ui expects */
  --card-foreground: var(--foreground);
  --popover: var(--card);
  --popover-foreground: var(--foreground);
  --secondary: var(--hover);
  --secondary-foreground: var(--foreground);
  --muted: var(--hover);
  --accent: var(--hover);
  --accent-foreground: var(--foreground);
  --destructive: var(--status-failed);

  --shadow-node: 0 1px 2px light-dark(#0000001a, #00000066);
  --shadow-overlay: 0 12px 32px light-dark(#0000002e, #000000a6);

  --duration-fast: 120ms;
  --duration-base: 200ms;
  --ease: cubic-bezier(0.2, 0, 0, 1);
}

.light { color-scheme: light; }
.dark { color-scheme: dark; }

@media (prefers-reduced-motion: reduce) {
  :root {
    --duration-fast: 0ms;
    --duration-base: 0ms;
  }
}

@theme {
  --font-sans: Inter, system-ui, sans-serif;
  --font-mono: "JetBrains Mono", ui-monospace, Menlo, Consolas, monospace;
  --text-xs: 12px;
  --text-sm: 13px;
  --text-base: 14px;
  --text-lg: 16px;
  --text-xl: 20px;
  --text-2xl: 26px;
  --radius-sm: 6px;
  --radius-md: 8px;
  --radius-lg: 10px;
  --radius-full: 999px;
}

@theme inline {
  --color-background: var(--background);
  --color-panel: var(--panel);
  --color-card: var(--card);
  --color-card-foreground: var(--card-foreground);
  --color-popover: var(--popover);
  --color-popover-foreground: var(--popover-foreground);
  --color-foreground: var(--foreground);
  --color-muted: var(--muted);
  --color-muted-foreground: var(--muted-foreground);
  --color-secondary: var(--secondary);
  --color-secondary-foreground: var(--secondary-foreground);
  --color-accent: var(--accent);
  --color-accent-foreground: var(--accent-foreground);
  --color-border: var(--border);
  --color-input: var(--input);
  --color-edge: var(--edge);
  --color-ring: var(--ring);
  --color-primary: var(--primary);
  --color-primary-hover: var(--primary-hover);
  --color-primary-foreground: var(--primary-foreground);
  --color-destructive: var(--destructive);
  --color-success: var(--status-success);
  --color-running: var(--status-running);
  --color-failed: var(--status-failed);
  --color-waiting: var(--status-waiting);
}
```
