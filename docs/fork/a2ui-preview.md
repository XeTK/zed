# A2UI preview

The A2UI preview renders an [A2UI v1.0](https://a2ui.org/specification/v1.0-a2ui/) surface
inside Zed. An agent writes the surface to a `*.a2ui.jsonl` file, or writes the same
components in [OpenUI Lang](#openui-lang) to a `*.oui` file, and you read it in a preview tab
beside the file. An agent can also show a [form](#forms) and read your answer. Apart from
that, the preview sends nothing back.

If the preview is blank or shows errors, see the [runbook](runbooks/a2ui-preview.md).

## Open the preview

1. Open a file whose name ends in `.a2ui.jsonl` or `.oui`.
2. Open the command palette and run **Open Preview** (`a2ui::OpenPreview`), or **Open Preview to the Side** (`a2ui::OpenPreviewToTheSide`).

The preview updates when the file changes. It waits 100 ms after the last change, then
parses the whole file again. This covers edits, saves and an agent appending lines to the
file on disk.

- Only files whose names end in `.a2ui.jsonl` or `.oui` qualify. The actions do nothing for any other file.
- Opening the preview again for the same file switches to the existing tab.
- Neither action has a default key binding.

## Auto-open

An agent can write a report and skip the command. The setting `a2ui_preview.auto_open`
decides when the preview opens by itself:

| Value | When the preview opens by itself |
| --- | --- |
| `off` | Never. Use the actions above. |
| `on_open` | When a `*.a2ui.jsonl` or `*.oui` file is opened in an editor. The preview opens as the active tab of the editor's pane. |
| `on_create` (default) | As `on_open`, and when such a file is created in any folder of the project. The file opens in the background and its preview opens as a tab. |

```json
{ "a2ui_preview": { "auto_open": "on_create" } }
```

- Auto-open and an agent never split the window. A preview joins a pane that already shows
  one; otherwise it opens as a tab in the editor's own pane, so several reports do not turn
  into narrow side-by-side panes.
- Each file auto-opens at most once per session. If you close its preview, it stays closed
  until the file is deleted and created again.
- A burst of new reports, such as twenty written at once, opens three previews. The rest are
  logged at `info` and can be opened with the actions above.
- Changing the setting applies at once, without a restart.
- Zed listens for new files in the project and does not scan folders for them. A report inside
  a folder that git ignores is not seen, because Zed does not read an ignored folder until you
  expand it in the project panel. Write reports to a folder that git does not ignore.

## Opening from an agent

An agent connected through `zed --mcp` can choose when to show a report, for example once it
has finished writing it, by calling the `open_a2ui_preview` tool with the report's absolute
path. The preview opens as the active tab of the editor's pane. If it is already open, that
tab is brought to the front. The tool returns `{ "opened": true, "reused": <bool> }`.

- It needs `agent.thread_control` set to `read_write`. Its permission,
  `agent.thread_control_permissions.open_preview`, is `allow` by default, and can be set to
  `ask` or `deny` like the others. With `off` or `read_only` it is refused.
- The path must end in `.a2ui.jsonl` or `.oui` and be inside a folder of a local project that is open in
  Zed, and inside `agent.thread_control_projects` when that is set. Symlinks and `..` are
  resolved before the check, so a link that points outside the project is refused.

```json
{ "agent": { "thread_control": "read_write", "thread_control_permissions": { "open_preview": "allow" } } }
```

### Without writing into the project

The `show_a2ui_preview` tool takes `title` and `content` (the report as A2UI JSONL or
OpenUI Lang, at most 2 MiB. Text whose first character is `{` is read as A2UI) and opens it as the active tab of the editor pane, so nothing is written into the project. Calling it again with
the same title replaces that tab's text, so an agent can update a report in place. The tab
has no file behind it: it is gone when you close it or quit Zed, and it cannot be reopened.
It uses the same permission, `open_preview`, as `open_a2ui_preview`, and opens in the active
window's project, limited by `agent.thread_control_projects` when that is set. It returns
`{ "opened": true, "reused": <bool>, "title": "<title>" }`, plus `form_id` when the report
has a `Button`.

## Forms

A report that an agent shows with `show_a2ui_preview` and that has a `Button` is a form.
You fill it in and press the button; the answer goes to the agent thread that showed the form,
or the agent reads it with `wait_for_form_answer`.

If no `wait_for_form_answer` call is waiting when you press the button, Zed sends the answer to
that thread as a message, marked as a form answer, which starts its turn. A busy thread gets it
from its message queue once the turn ends. The answer goes one way or the other, never both.
This needs the thread to be open in the agent panel. Other programs, and a thread Zed cannot
identify with certainty, still have to call `wait_for_form_answer`. If you stop an agent while
its call is waiting, that call can still take the answer for up to 45 seconds.

1. The agent calls `show_a2ui_preview` with a `title` and the form. The result has a `form_id`.
2. The agent calls `wait_for_form_answer` with that `form_id`, and calls it again while
   `status` is `waiting`. One call waits at most 45 seconds (`wait_seconds`).
3. The line at the top of the tab reads **Waiting for your answer**, then **Answer sent**.

```text
root = Column([q, pick, note, send])
q = Title("Ship the release today?", "lg")
pick = ChoicePicker("Pick one", [{label: "A) Ship now (recommended)", value: "a"}, {label: "B) Wait for review", value: "b"}, {label: "C) Drop it", value: "c"}], "mutuallyExclusive", $choice)
note = TextField("Anything else?", "Optional", "longText", $note)
send = Button("Send", @ToAssistant("Answered"), "primary")
$choice = ["a"]
```

The answer:

```json
{
  "form_id": "…",
  "status": "answered",
  "notice": "…",
  "answer": {
    "source": "form",
    "form_id": "…",
    "title": "Release",
    "button": "Send",
    "action": "ToAssistant",
    "message": "Answered",
    "agent_context": {},
    "values": { "choice": ["a"], "note": "" }
  }
}
```

- `values` has one entry per input, named by its bound `$variable` or data model path, or
  else by its component ID.
- `values` is what you entered. `button`, `message` and `agent_context` are the agent's words;
  a `message` that differs from the button's label is shown under it before you press.
- A preset that matches no option, or that sits in an `obscured` field, is not sent.
- `status` is also `replaced` (the agent showed changed text in that tab) or `closed` (you
  closed the tab unanswered).
- A form is sent once. Its controls are then locked.
- Showing identical text under the same title keeps what you entered. Any change to the
  components, or to data an input or list reads, makes a new form with a new `form_id`:
  choices are cleared, and typed text stays in a `TextField` that did not change.
- Tab and Shift+Tab move between controls. Space or Enter presses one.
- A form opened from a file has inputs, but its button is disabled.
- Forms use the `open_preview` permission: they need `agent.thread_control` set to
  `read_write`.

What a report can do with a button is limited, because a report is text an agent wrote:

- A button only hands data to the connection that showed the form. It does not send a message
  to a thread, approve a permission prompt, run a command or open a file or link.
- `@OpenUrl`, `@Set`, `@Reset`, `@Run` and A2UI `functionCall` buttons are disabled.
- Another connection that shows the same title gets a new, empty form and cannot read yours.

The rules for input state and actions are those of
[A2UI v1.0](https://a2ui.org/specification/v1.0-a2ui/) and
[OpenUI Lang 1.0](https://www.openui.com/docs/openui-lang/specification), with these gaps:

- The answer is the shape above, not the A2UI `action` envelope, and `sendDataModel` is not
  read.
- `@checks` disables a button and marks an input. It does not disable other buttons.
- `ChoicePicker` ignores `displayStyle` and `filterable`. `DateTimeInput` is a text field,
  not a calendar.
- OpenUI's `Form`, `FormControl`, `Input` and `Select` are not components here, and
  `@ToAssistant` does not start a new message by itself.

To keep a report as a file but outside the project, write it to Zed's scratch folder and pass
its path to `open_a2ui_preview`. The folder is `a2ui` inside Zed's cache folder
(`~/Library/Caches/Zed/a2ui` on macOS, `~/.cache/zed/a2ui` on Linux), and the tool's
description gives the exact path. The project checks are skipped for that one folder only.
Symlinks and `..` are resolved first, so a link out of the scratch folder is judged by where
it points. The preview opens through a hidden worktree, so it still updates as the file
changes.

## File format

Each line is one JSON object. Blank lines are skipped. Line numbers in error messages
count every line, blank or not.

Every line has `"version": "1.0"` and exactly one message key besides `version`:

| Message | Fields | What it does |
| --- | --- | --- |
| `createSurface` | `surfaceId` (required), `dataModel`, `components`, `catalogId`, `sendDataModel`, `metadata` | Creates a surface. Its data model and components are set from the message. |
| `updateComponents` | `surfaceId` (required), `components` (required list) | Adds or replaces components. A component with the same `id` is replaced completely. Props are never merged. |
| `updateDataModel` | `surfaceId` (required), `path`, `value` | Sets the value at a JSON Pointer `path`. Without `path` it replaces the whole data model. Without `value` it removes the key at `path`. |
| `deleteSurface` | `surfaceId` (required) | Removes a surface. |

Each component is an object with an `id`, a `component` name, and its props:
`{"id": "title", "component": "Title", "text": "Hello"}`.

A minimal file:

```jsonl
{"version":"1.0","createSurface":{"surfaceId":"demo"}}
{"version":"1.0","updateDataModel":{"surfaceId":"demo","value":{"greeting":"Hello from an agent"}}}
{"version":"1.0","updateComponents":{"surfaceId":"demo","components":[{"id":"root","component":"Column","children":["title","body"]},{"id":"title","component":"Title","text":"Demo"},{"id":"body","component":"Text","text":{"@path":"/greeting"}}]}}
```

The same file is in `crates/a2ui_preview/fixtures/minimal.a2ui.jsonl`.

Rules that matter in practice:

- Send `createSurface` before any `updateComponents`, `updateDataModel` or `deleteSurface` for that surface.
- A surface shows only once a component with `id` `root` exists. Until then the pane says "Waiting for root component…".
- Each line is applied on its own. A bad line is reported and skipped, and the other lines still apply.
- A message that fails changes nothing.
- Several surfaces can be in one file. Each one renders in order of creation.

## Values, bindings and functions

A prop value can be one of these:

| Form | Meaning |
| --- | --- |
| `"text"`, `3`, `true` | A literal. It is used as written. |
| `{"@path": "/guests/0/name"}` | The value at that JSON Pointer in the data model. A missing path gives nothing (`null`), and no error. |
| `{"@path": "name"}` | Inside a list template, a relative path from the current item. |
| `{"@path": "@index"}` or `{"@call": "@index"}` | The 0-based position inside a list template. `{"@call": "@index", "args": {"offset": 1}}` adds the offset, which gives 1-based numbers. Outside a template it gives nothing. |
| `{"@call": "name", "args": {...}}` | Calls one of the functions below. |

A list template repeats one component for each item in a list:

```json
"children": {"componentId": "guest-row", "path": "/guests"}
```

Functions. Arguments are named as shown. An unknown function name is an `EXPRESSION_ERROR`.

| Function | Arguments | Returns |
| --- | --- | --- |
| `and` | `values` (list of booleans) | boolean. True when all are true. An empty list is true. |
| `or` | `values` (list of booleans) | boolean. True when any is true. An empty list is false. |
| `not` | `value` | boolean |
| `required` | `value` | `{"valid": bool}`. False for `null`, `""` and `[]`. |
| `regex` | `value`, `pattern` | `{"valid": bool}`. Matches anywhere in the value. The dialect is ECMAScript-like. |
| `length` | `value`, `min`, `max` | `{"valid": bool}`. Counts characters. |
| `numeric` | `value`, `min`, `max` (at least one) | `{"valid": bool}`. Non-numbers are invalid, not errors. |
| `email` | `value` | `{"valid": bool}` |
| `formatString` | `value` | Text. Replaces each `${/path}` with the value there. `\${` is a literal `${`. Function calls inside `${...}` are not supported. |
| `formatNumber` | `value`, `decimals`, `grouping` (default true) | Text, with commas between thousands |
| `formatCurrency` | `value`, `currency` (ISO 4217), `decimals`, `grouping` | Text. USD, EUR, GBP and JPY get their symbol. Other codes go before the amount with a space. |
| `formatDate` | `value` (ISO 8601), `format` (Unicode TR35 pattern) | Text |
| `pluralize` | `value`, `zero`, `one`, `two`, `few`, `many`, `other` | Text. English rules: `zero` if given and the count is 0, `one` for 1, otherwise `other`. |
| `openUrl` | `url` | Always fails, because the preview cannot open links from a binding yet. |

## Components

Every component the preview can render, from the code in `crates/a2ui_preview/src/components.rs`.
Props marked `*` are required. Defaults are in brackets.
The source is the A2UI page or catalog entry that the code follows.

Some props are documented on the source page but not rendered yet, such as Box
`background` and Badge `variant`. Those are listed under [known limits](#known-limits).

| Name | Props | Source |
| --- | --- | --- |
| `Column` | `children`, `justify` [start] (start, center, end, spaceBetween, spaceAround, spaceEvenly, stretch), `align` [stretch] (start, center, end, stretch), `gap` [3, or 5 for the root] (4 px steps), `disableAutoSpacing` [false], `weight` | https://a2ui.open.bot/components/Column |
| `Row` | `children`, `justify` [start], `align` [stretch], `gap` [4] (4 px steps), `disableAutoSpacing` [false], `weight` (same values as Column) | https://a2ui.open.bot/components/Row |
| `Box` | `children`, `direction` [col] (col, row), `justify`, `align`, `gap`, `padding`, `weight` | https://a2ui.open.bot/components/Box |
| `Stack` | `children`*, `direction` [column] (row, column), `gap` [m] (none 0 px, xs 6, s 8, m 12, l 20, xl 24, 2xl 36), `align` [stretch] (start, center, end, stretch, baseline), `justify` [start] (start, center, end, between, around, evenly), `wrap` [false]. The root component of the official OpenUI library, so its props are named as there and are not those of `Column`. A row shares its width like `Row`. With `wrap` the children keep their own width and `between` acts as `start`. | https://github.com/thesysdev/openui |
| `Grid` | `children`, `columns` [2] (whole number, 1 or more) | https://a2ui.open.bot/components/Grid |
| `GridItem` | `child` | https://a2ui.open.bot/components/Grid |
| `Card` | `child` (one component ID), `weight` | https://a2ui.open.bot/components/Card |
| `Spacer` | `minSize` | https://a2ui.open.bot/components/Spacer |
| `Divider` | `axis` [horizontal] (horizontal, vertical) | https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json |
| `Text` | `text`*, `variant` [body] (body, caption), `weight` (flex weight, not font weight) | https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json |
| `Title` | `text`*, `size` [md] (sm, md, lg, xl, 2xl, 3xl), `strong` [true] | https://a2ui.open.bot/components/Title |
| `Heading` | `text`*, `subtitle` | https://a2ui.open.bot/components/Heading |
| `InlineHeader` | `heading`*, `description`. The official OpenUI library's name for `Heading`: the same look, with its arguments in that order. | https://github.com/thesysdev/openui |
| `Caption` | `text`*, `size` [lg] (sm, md, lg) | https://a2ui.open.bot/components/Caption |
| `Label` | `text`*, `size` [sm] (3xs, 2xs, xs, sm, md, lg), `fontWeight` [medium] (normal, medium, semibold, bold) | https://a2ui.open.bot/components/Label |
| `Bold` | `text`*, `fontWeight` [bold] (normal, medium, semibold, bold) | https://a2ui.open.bot/components/Bold |
| `Italic` | `text`* | https://a2ui.open.bot/components/Italic |
| `Underline` | `text`* | https://a2ui.open.bot/components/Underline |
| `Strikethrough` | `text`* | https://a2ui.open.bot/components/Strikethrough |
| `Badge` | `label`*, `color` [secondary] (secondary, success, danger, warning, info, discovery), `size` [md] (sm, md, lg) | https://a2ui.open.bot/components/Badge |
| `TagList` | `items` (list; non-text entries are shown as JSON) | None. The Badge page has no TagList entry, so the fork defines this one. |
| `Link` | `text`*, `href`* (http, https or mailto only) | https://a2ui.open.bot/components/Link |
| `Image` | `url`* (http, https or data URL only), `fit` [fill] (contain, cover, fill, none, scaleDown), `variant` [mediumFeature] (icon, avatar, smallFeature, mediumFeature, largeFeature, header) | https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json |
| `Icon` | `name`* (an unknown name shows a circle) | https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json |
| `Stat` | `label`*, `value`*, `delta`, `trend` (up, down, flat), `caption`, `tone` [default] (default, positive, negative, warning, info, accent), `icon` | https://a2ui.open.bot/components/Stat |
| `StatGroup` | `items`* (list of objects with `label`*, `value`*, `delta`, `trend`). Items share a row equally and wrap onto more rows rather than shrink below 120 px. Long values and deltas end in an ellipsis. | https://a2ui.open.bot/components/StatGroup |
| `KeyValueList` | `title`, `columns` [1] (pairs per row), `items`* (list of objects with `label`*, `value`*, `hint`) | https://a2ui.open.bot/components/KeyValueList |
| `EmptyState` | `title`*, `description`, `icon` | https://a2ui.open.bot/components/EmptyState |
| `Skeleton` | `lines` [3] (whole number, 1 or more; text variant only), `variant` [text] (text, card, chart) | https://a2ui.open.bot/components/Skeleton |
| `CodeBlock` | `code`*, `filename`. A button above the code copies it exactly as written. | https://a2ui.open.bot/components/CodeBlock |
| `Timeline` | `items`* (list of objects with `title`*, `time`, `description`, `status`) | https://a2ui.open.bot/components/Timeline |
| `Progress` | `label`, `value`* (0 to 100), `caption`, `tone` [default] (same values as Stat) | https://a2ui.open.bot/components/Progress |
| `RadialProgress` | `label`, `value`* (0 to 100), `tone` [default] (same values as Stat) | https://a2ui.open.bot/components/RadialProgress |
| `Callout` | `text`*, `title`, `icon`, `tone` [info] (info, success, warning, error). **Deviation:** the page lists no `tone`. The preview reads it with the same values as Alert. It has a 3 px left edge and a faint background in the tone's colour. | https://a2ui.open.bot/components/Callout |
| `Alert` | `title`*, `message`, `tone` [info] (info, success, warning, error) | https://a2ui.open.bot/components/Alert |
| `Accordion` | `items`* (list of objects with `title`*, `text`, `child`), `multiple` [false]. Items start closed. | https://a2ui.open.bot/components/Accordion |
| `Section` | `title`*, `eyebrow`, `description`, `children`. Starts open. | https://a2ui.open.bot/components/Section |
| `DataTable` | `title`, `columns`* (list of objects with `key`*, `label` [the key], `format` [text] (text, number, currency, percent, compact, badge, date), `align` [left] (left, center, right)), `rows`* (list of objects), `searchable` [false], `pageSize` [10]. Long headers and cells end in an ellipsis. Columns keep at least 80 px, and a table too wide for the pane scrolls sideways. Shorthand: a column may be a plain string (its `key` and `label`) and a row a list of cells in column order; extra cells are dropped and missing ones are empty. | https://a2ui.open.bot/components/DataTable |
| `LineChart` | `data`* (list of `x`, `y`, optional `series`; with any text `x`, each distinct `x` becomes an evenly spaced, labelled category, in first-seen order, as for `AreaChart`), `title`, `subtitle`, `height` [240] (the width fills the space the chart is given), `format` [number] (number, currency, percent, compact), `unit`, `curve` [false] (smooth line when true) | https://a2ui.open.bot/components/LineChart |
| `AreaChart` | `data`*, `title`, `subtitle`, `height` [240], `format` [number], `unit`, `stacked` [false]. Areas are straight. | https://a2ui.open.bot/components/AreaChart |
| `BarChart` | `data`*, `title`, `subtitle`, `height` [240], `format` [number], `unit`, `horizontal` [false], `stacked` [false]. Vertical category names are cut to their share of the width with an ellipsis, and the full name is in the tooltip. They never overlap. | https://a2ui.open.bot/components/BarChart |
| `Sparkline` | `values`* (list of numbers), `label`, `value`, `delta`, `tone` [default] (default, positive, negative) | https://a2ui.open.bot/components/Sparkline |
| `Heatmap` | `data`* (list of `x`, `y`, `value`), `title`, `subtitle`, `height`, `format` [number], `unit` | https://a2ui.open.bot/components/Heatmap |
| `Gauge` | `value`*, `max`* (must be greater than `min`), `min` [0], `title`, `label`, `format` [number], `thresholds`. **Fork extension** ([#153](https://gitea.xetk.co.uk/xetk/zed/issues/153)): the page lists no `thresholds`. Either a list of `{value, tone}`, where tone is `default`, `positive`, `warning` or `error`, or the shorthand `warning` and `error` numbers. The fill takes the tone of the highest threshold reached, and each threshold draws a tick on the arc. | https://a2ui.open.bot/components/Gauge |
| `Button` | `label`, `child`, `action`, `variant` (default, primary). Sends the answer of a [form](#forms). In views Zed generates itself (such as the workflow graph), Zed handles its `action`; in a file preview it is disabled. | https://a2ui.open.bot/components/Button |
| `ButtonGroup` | `options`*, `label`, `value`. Buttons of which one can be chosen. | https://a2ui.open.bot/components/ButtonGroup |
| `TextField` | `label`, `placeholder`, `variant` [shortText] (shortText, longText, number, obscured), `value` | https://a2ui.open.bot/components/TextField |
| `CheckBox` | `label`, `value` | https://a2ui.open.bot/components/CheckBox |
| `ChoicePicker` | `label`, `options` (`{label, value}` or text), `variant` [mutuallyExclusive] (mutuallyExclusive, multipleSelection), `value` (list) | https://a2ui.open.bot/components/ChoicePicker |
| `Slider` | `label`, `min` [0], `max` [100], `steps`, `value`. Changed with minus and plus buttons. | https://a2ui.open.bot/components/Slider |
| `DateTimeInput` | `enableDate`, `enableTime`, `min`, `max`, `value`, `label`. A text field: `YYYY-MM-DD`, `HH:MM`, or both joined by `T`. | https://a2ui.open.bot/components/DateTimeInput |
| `Tabs` | `tabs`* (list of `title`, `child`). Interactive: a chip; the first tab's child is shown under it. | https://a2ui.open.bot/components/Tabs |
| `Modal` | `trigger`, `content`*. Interactive: a chip; the `content` child is shown under it. | https://a2ui.open.bot/components/Modal |
| `FollowUp` | `items`, `title`. Interactive: a chip. | https://a2ui.open.bot/components/FollowUp |
| `Video` | `url`* (http or https link only), `title`, `posterUrl`. Fallback card with an "Open in browser" link; the video is not played. | https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json |
| `HtmlView` | `html`*, `title`, `url` (fallback only; the page does not list it). With a `url` it shows a link card, otherwise the HTML as code, cut to 40 lines. `height` and `width` are ignored. | https://a2ui.open.bot/components/HtmlView |
| `Map` | `center` (`lat`, `lng`), `markers` (list of `label`, `lat`, `lng`), `selected`. Fallback card with an OpenStreetMap link; no map is drawn. Top-level `lat` and `lng` are not read. | https://a2ui.open.bot/components/Map |
| `WorkflowGraph` | `nodes`* (list of objects with `id`*, `label`*, `parentId`, `sublabel`, `status` (running, needs_approval, done, failed, idle; any other word is idle), `threadId`, `action`). **Fork extension** ([#223](https://gitea.xetk.co.uk/xetk-forks/zed/issues/223)): a tree of agent threads, one row per depth, each parent centred over its children. A node whose parent is missing, or that sits in a parent cycle, is drawn as a root with a warning. Running nodes pulse. Set `threadId` to the id `list_threads` returns for a node's thread: when that thread is sent a message with `send_message` or `create_thread`, the lines from the top of the tree to its box are drawn thicker in the accent colour and fade in and out for 4 seconds (steady with reduced motion). Ids that match no thread do nothing, and a root has no line to light. A label that does not fit takes a second line, and the boxes at that depth grow with it. Siblings that do not fit the pane wrap onto more rows and nodes widen when there is room; it scrolls sideways only when the pane cannot hold one node. A node with an `action` is clickable where the pane handles actions. | None. No A2UI catalog has a graph, so the fork defines this one. |

That is 58 components. The test `crates/a2ui_preview/tests/docs_cover_components.rs` fails if a
registered component is missing from this table.

### Row width and gaps

A `Row`, and a `Stack` with `direction` `row`, shares its width between the children that fill: charts, `Gauge`, `DataTable`, `Card`,
`Column`, `Row`, `KeyValueList`, `Timeline`, `Tabs`, `Image`, the fallback cards and any
component not listed below. They share equally without a `weight`, and in proportion to it
with one, so `weight: 2` is twice as wide as a child without one. A gauge scales down to fit
its share. A chart with less than a pixel per bar shows "Too narrow to draw".

Text, `Title`, `Heading`, `InlineHeader`, `Caption`, `Label`, the inline text styles, `Icon`, `Badge`,
`TagList`, `Link`, `Button`, `CheckBox` and the other inputs and chips keep their own width,
and long text wraps. A `weight` makes them share too. Dividers and spacers are placed as they
are. A row whose `justify` is not `start` keeps every child at its own width, so
`spaceBetween` still pushes a label and a value apart.

Rows leave 16 px between children, columns 12 px, and the surface's root column 20 px.
A `gap` number replaces that in steps of 4 px, so `gap: 2` is 8 px.
`disableAutoSpacing: true` removes the default gap. A text `gap` such as `"small"` keeps the
default, because CopilotKit lists no text values.

## Prompt for an agent

Paste this into the agent's instructions when you want it to write a preview file:

```text
Write your report as an A2UI v1.0 surface in a file named <name>.a2ui.jsonl.
- One JSON object per line, no comments. Every line is {"version":"1.0","<message>":{...}}.
- Use only these messages, in this order: createSurface (surfaceId), updateDataModel (surfaceId, value),
  updateComponents (surfaceId, components), deleteSurface (surfaceId).
- Give the top-level component the id "root". Every component needs "id" and "component".
- Use only the component names and props from the component table in docs/fork/a2ui-preview.md.
- Put data in the data model and refer to it with {"@path": "/json/pointer"}. Do not repeat data in the components.
- Do not use function calls except the ones listed there. Do not use Video, AudioPlayer, images from local paths, or markdown.
- Update the file by appending lines, or by rewriting it in full. Each surface must be created before it is changed.
```

## OpenUI Lang

[OpenUI Lang](https://github.com/thesysdev/openui) is a shorter way to write the same report.
The preview evaluates a `.oui` file and renders it with the components above: they keep
their names and props, and the props are positional, in the order the agent prompt gives.

```text
root = Column([title, stats, Card(Text("Two tests failed more than once this week."))])
title = Title("Weekly flake report", "lg")
stats = StatGroup([{label: "Runs", value: 120}, {label: "Flaky", value: 3, delta: "-2", trend: "down"}])
```

The same file is in `crates/a2ui_preview/fixtures/minimal.oui`.

- The first statement, `root`, is the page. A component can be written inline or in its own
  statement, and a statement can be used before it is written.
- A file holds one surface. The whole file is evaluated again after each change.
- `$name = value` declares state. An input bound to it starts there and changes it.
- Errors are listed in the same strip as A2UI errors, with the OpenUI error code and the
  statement in the message, such as `UNKNOWN_COMPONENT unknown-component in root: ...`.
  They have no line number.
- A `Button` sends only from a [form](#forms).
- A component the preview does not have, such as `Carousel` from the official OpenUI library, does not
  stop the report. A small warning, `Unknown component Carousel`, shows where it would be, and the
  components written in its arguments show under the warning. Everything around it renders, and this
  holds when it is the root. The error is listed once.

An agent connected through `zed --mcp` gets the rules and one signature line per component
from the `get_openui_prompt` tool. It works whenever thread control is on, and changes
nothing. The library behind it is `crates/a2ui_preview/src/openui_library.json`.

## Known limits

- **Forms are the only way back.** See [forms](#forms).
- **No function calls inside `formatString`.** Only `${/path}` works: [#96](https://gitea.xetk.co.uk/xetk/zed/issues/96).
- **No local image paths.** `Image` takes http, https or data URLs. Relative and local paths are refused: [#118](https://gitea.xetk.co.uk/xetk/zed/issues/118).
- **Not registered.** `AudioPlayer` and any component not in the table above. In an A2UI file they show "not supported yet" and an `UNKNOWN_COMPONENT` error. In a `.oui` file they show the warning described under [OpenUI Lang](#openui-lang), with the same error.
- **Fallbacks, not behaviour.** `Video`, `HtmlView` and `Map` show a card with a link out, not the media or map itself. `Tabs`, `Modal` and `FollowUp` show a chip and do not respond to input: [#157](https://gitea.xetk.co.uk/xetk/zed/issues/157).
- **Props documented but not rendered.** Text markdown, Box `background`, `border`, `radius` and sizing, Badge `variant`, `pill`, `fontWeight`, `maxWidth` and `padding`, Heading `eyebrow` and `level`, Image `description`, and the `actionLabel` and `onAction` props of Callout and EmptyState.
- **Box spacing is in pixels.** Box `gap` and `padding` count pixels, while CopilotKit and Row and Column count 4 px steps.
- **Bindings cannot open links.** `openUrl` always fails.
