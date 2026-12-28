# Fixtures

Sample `.a2ui.jsonl` files used by the tests. JSONL has no comments, so they
are described here.

- `minimal.a2ui.jsonl`: one `createSurface` with a column, a title and a bound text.
- `flake-report.a2ui.jsonl`: the report from the spike mockup on #72, exported
  from its messages. Uses components from the CopilotKit catalog. Where the
  mockup used a shape that the CopilotKit component pages do not list, the
  fixture follows the pages (#78): `StatGroup` takes `items` with `label`,
  `value`, `delta` and `trend`. The mockup's per-stat tones and sparkline are
  not in those items, so they are dropped.
  `KeyValueList` items use `label` where the mockup used `key`.
  `Timeline` items use `title` and `status` where the mockup used `text` and `tone`.
  `Progress` values are on the 0 to 100 scale, where the mockup used 0 to 1.
  `LineChart` data `x` values are numbers (run numbers), where the mockup had text, so the points can be plotted.
  The `Accordion` takes `items`; its one item starts closed, so the failure trace is hidden until opened (the page gives no default state).
  `Callout` keeps the mockup's `tone` (`warning`). The CopilotKit page lists no `tone` for Callout; the preview reads it anyway (#78 deviation).
- `Gauge` takes `label` where the mockup used `unit`: the Gauge page lists no unit (#82). Its `thresholds` (warning at 6, error at 10) restore the mockup's colours. They are a fork extension, because the Gauge page lists no thresholds (#153), so the value 11.4 fills in the error colour.
- `flake-report.a2ui.jsonl` holds only components that render, so it shows no errors. The
  interactive components and the fallback cards (`ButtonGroup`, `TextField`, `CheckBox`,
  both `Button`s, `FollowUp`, `HtmlView`, `Video` and `Map`) and the card that held them
  moved to `gaps.a2ui.jsonl`.
- `gaps.a2ui.jsonl`: one surface, `gaps`, with the components the flake report lost, with
  the same props they had in the report. It also has a `Tabs` (two text tabs) and a `Modal`
  (content `Text`), so their children are checked too. It renders with no
  `UNKNOWN_COMPONENT`.
- `weather.a2ui.jsonl`: an agent-written report of a week of Maidenhead weather, the one that
  showed the layout problems in #183. A stat group, a callout, a `Row` of a line chart, a bar
  chart and a gauge, and a table. Its header column has `"gap": "small"`, a text gap that keeps
  the default gap. It renders with no errors.
- `errors.a2ui.jsonl`: one problem per line. A full surface store (WP1, #74)
  must report, line by line:
  1. valid `createSurface` for `broken`
  2. `PARSE_ERROR` (not JSON)
  3. `UNSUPPORTED_VERSION` (`0.9`)
  4. `INTEGRITY_ERROR` (duplicate `createSurface` for `broken`)
  5. `INTEGRITY_ERROR` (`updateComponents` for a surface that does not exist)
  6. valid, but renders `UNKNOWN_COMPONENT` (`Mystery`) once `root` exists
  7. `UNSUPPORTED_MESSAGE` (`callRendererFunction`)
  8. `INTEGRITY_ERROR` (`deleteSurface` for a surface that does not exist)
- `workflow.a2ui.jsonl`: one surface, `workflow`, with a `WorkflowGraph` bound to `/nodes`: a
  root with three children and one grandchild, one node in each status, one node with an
  `action`, a label long enough to wrap, and a `threadId` on each node (made up, so nothing
  pulses until they are replaced with ids from `list_threads`). It renders with no errors.
- `stack-root.oui`: an OpenUI report whose root is a `Stack`, as in the official OpenUI library:
  a title, a row of stats, a row of a card and a bar chart, and a wrapping row of badges. It
  renders with no errors.
- `stack-unknown.oui`: the same kind of report with a `Carousel`, a component of the official
  library that Zed lacks, holding two slides. The preview shows a warning for it with the
  slides under it, and lists one `UNKNOWN_COMPONENT`.
