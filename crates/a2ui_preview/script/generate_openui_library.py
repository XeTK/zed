#!/usr/bin/env python3
"""Writes the OpenUI LibrarySpec for the preview's components to stdout.

The components keep their A2UI names and props (#266), so edit this file, not the
JSON, when a component changes, then run from the repository root:

    python3 crates/a2ui_preview/script/generate_openui_library.py \
        > crates/a2ui_preview/src/openui_library.json
"""
import json
import sys

ALL = "ANY"  # placeholder for "any component"

S = {"type": "string"}
N = {"type": "number"}
B = {"type": "boolean"}
SN = {"anyOf": [S, N]}


def enum(*values):
    return {"type": "string", "enum": list(values)}


def arr(items):
    return {"type": "array", "items": items}


def obj(props, required=()):
    o = {"type": "object", "properties": props}
    if required:
        o["required"] = list(required)
    return o


RECORD = {"type": "object", "additionalProperties": {}}
ANY_LIST = {"type": "array"}
JUSTIFY = enum("start", "center", "end", "spaceBetween", "spaceAround", "spaceEvenly", "stretch")
ALIGN = enum("start", "center", "end", "stretch")
TONE = enum("default", "positive", "negative", "warning", "info", "accent")
SEVERITY = enum("info", "success", "warning", "error")
CHART_FORMAT = enum("number", "currency", "percent", "compact")
WEIGHT = enum("normal", "medium", "semibold", "bold")
POINT = obj({"x": SN, "y": N, "series": S}, ["x", "y"])

# name -> (description, [(prop, schema, required, prop description or None)])
C = {}


def c(name, description, *props):
    C[name] = (description, props)


def p(name, schema, required=False):
    return (name, schema, required)


GAP_NOTE = "gap is in 4 px steps, so gap 3 = 12 px, unlike Box where gap is in pixels"

c("Column", f"Stacks children top to bottom. The usual page container. {GAP_NOTE}; weight shares a Row's width",
  p("children", arr(ALL)), p("gap", N), p("align", ALIGN), p("justify", JUSTIFY),
  p("disableAutoSpacing", B), p("weight", N))
c("Row", f"Places children side by side; charts, tables and cards share the width equally or by weight. {GAP_NOTE}",
  p("children", arr(ALL)), p("gap", N), p("align", ALIGN), p("justify", JUSTIFY),
  p("disableAutoSpacing", B), p("weight", N))
c("Box", "A flex container. gap and padding are in pixels, unlike Row and Column",
  p("children", arr(ALL)), p("direction", enum("col", "row")), p("gap", N), p("padding", N),
  p("align", ALIGN), p("justify", JUSTIFY), p("weight", N))
c("Stack", "The official OpenUI root: a flex container. direction defaults to column and gap to m (12 px: none 0, xs 6, s 8, m 12, l 20, xl 24, 2xl 36). A row shares its width as Row does, unless wrap is on, which also makes between act as start",
  p("children", arr(ALL), True),
  p("direction", enum("row", "column")), p("gap", enum("none", "xs", "s", "m", "l", "xl", "2xl")),
  p("align", enum("start", "center", "end", "stretch", "baseline")),
  p("justify", enum("start", "center", "end", "between", "around", "evenly")), p("wrap", B))
c("Grid", "Lays children out in equal columns (default 2)",
  p("children", arr(ALL)), p("columns", N))
c("GridItem", "Wraps one child of a Grid", p("child", ALL))
c("Card", "A bordered panel around one child; wrap several in a Column", p("child", ALL), p("weight", N))
c("Spacer", "Empty space of at least minSize pixels", p("minSize", N))
c("Divider", "A thin line between sections", p("axis", enum("horizontal", "vertical")))
c("Text", "Body text. weight is a flex weight in a Row, not a font weight",
  p("text", S, True), p("variant", enum("body", "caption")), p("weight", N))
c("Title", "A page or section title (default md, strong)",
  p("text", S, True), p("size", enum("sm", "md", "lg", "xl", "2xl", "3xl")), p("strong", B))
c("Heading", "A heading with an optional subtitle under it", p("text", S, True), p("subtitle", S))
c("InlineHeader", "A compact heading with an optional description under it, as in the official OpenUI library",
  p("heading", S, True), p("description", S))
c("Caption", "Muted secondary text (default lg)", p("text", S, True), p("size", enum("sm", "md", "lg")))
c("Label", "A small label (default sm, medium)",
  p("text", S, True), p("size", enum("3xs", "2xs", "xs", "sm", "md", "lg")), p("fontWeight", WEIGHT))
c("Bold", "Bold text", p("text", S, True), p("fontWeight", WEIGHT))
c("Italic", "Italic text", p("text", S, True))
c("Underline", "Underlined text", p("text", S, True))
c("Strikethrough", "Struck-through text", p("text", S, True))
c("Badge", "A small coloured label (default secondary, md)",
  p("label", S, True), p("color", enum("secondary", "success", "danger", "warning", "info", "discovery")),
  p("size", enum("sm", "md", "lg")))
c("TagList", "A row of tags, one per item", p("items", arr(S)))
c("Link", "A link; href must be http, https or mailto", p("text", S, True), p("href", S, True))
c("Image", "An image from an http, https or data URL; no local paths",
  p("url", S, True), p("fit", enum("contain", "cover", "fill", "none", "scaleDown")),
  p("variant", enum("icon", "avatar", "smallFeature", "mediumFeature", "largeFeature", "header")))
c("Icon", "An icon by name, for example check, warning, info, star; an unknown name shows a circle",
  p("name", S, True))
c("Stat", "One headline number with an optional change, for example Stat(\"Tests\", \"1,204\", \"+3%\", \"up\")",
  p("label", S, True), p("value", SN, True), p("delta", S), p("trend", enum("up", "down", "flat")),
  p("caption", S), p("tone", TONE), p("icon", S))
c("StatGroup", "Several stats sharing a row, wrapping on narrow panes",
  p("items", arr(obj({"label": S, "value": SN, "delta": S, "trend": enum("up", "down", "flat")},
                     ["label", "value"])), True))
c("KeyValueList", "Label and value pairs; columns is pairs per row (default 1)",
  p("items", arr(obj({"label": S, "value": SN, "hint": S}, ["label", "value"])), True),
  p("title", S), p("columns", N))
c("EmptyState", "A placeholder for a view with no data", p("title", S, True), p("description", S), p("icon", S))
c("Skeleton", "A loading placeholder; lines applies to the text variant (default 3)",
  p("variant", enum("text", "card", "chart")), p("lines", N))
c("CodeBlock", "Preformatted code, without syntax highlighting", p("code", S, True), p("filename", S))
c("Timeline", "Events in order, each with a title and optional time, description, status and icon name",
  p("items", arr(obj({"title": S, "time": S, "description": S, "status": S, "icon": S}, ["title"])), True))
c("Progress", "A progress bar; value is 0 to 100", p("value", N, True), p("label", S), p("caption", S), p("tone", TONE))
c("RadialProgress", "A progress ring; value is 0 to 100", p("value", N, True), p("label", S), p("tone", TONE))
c("Callout", "A highlighted note with a coloured edge (default info)",
  p("text", S, True), p("title", S), p("tone", SEVERITY), p("icon", S))
c("Alert", "A status message (default info)", p("title", S, True), p("message", S), p("tone", SEVERITY))
c("Accordion", "Collapsible items, closed at first; each shows text or a child component. multiple lets several be open",
  p("items", arr(obj({"title": S, "text": S, "child": ALL}, ["title"])), True), p("multiple", B))
c("Section", "A titled, collapsible group of children, open at first",
  p("title", S, True), p("children", arr(ALL)), p("description", S), p("eyebrow", S))
c("DataTable", "A table. Each column's key names a field of the row objects; label defaults to the key. A badge column colours 'passed', 'pass', 'ok', 'success' or 'done' green, 'failed', 'fail', 'error' or 'err' red, and 'flaky', 'warn', 'warning' or 'pending' amber; other values get no colour. pageSize defaults to 10. Shorthand: a column may be a plain string (its key and label) and a row an array of cells in column order",
  p("columns", arr({**obj({"key": S, "label": S,
                           "format": enum("text", "number", "currency", "percent", "compact", "badge", "date"),
                           "align": enum("left", "center", "right")}, ["key"]), "x-shorthand": "string"}), True),
  p("rows", arr({**RECORD, "x-shorthand": "array"}), True), p("title", S), p("searchable", B), p("pageSize", N))
for chart, extra, description in [
    ("LineChart", [p("curve", B)], "A line per series; curve draws smooth lines"),
    ("AreaChart", [p("stacked", B)], "Filled areas per series; stacked piles them up"),
    ("BarChart", [p("horizontal", B), p("stacked", B)], "Bars per x value, grouped by series"),
]:
    c(chart, description + ". Points without series form one series; height is pixels (default 240), unit is appended to values",
      p("data", arr(POINT), True), p("title", S), p("subtitle", S), p("format", CHART_FORMAT),
      p("unit", S), p("height", N), *extra)
c("Sparkline", "A tiny trend line with an optional label, value and change",
  p("values", arr(N), True), p("label", S), p("value", S), p("delta", S),
  p("tone", enum("default", "positive", "negative")))
c("Heatmap", "A grid of cells coloured by value; height is pixels",
  p("data", arr(obj({"x": SN, "y": SN, "value": N}, ["x", "y", "value"])), True),
  p("title", S), p("subtitle", S), p("format", CHART_FORMAT), p("unit", S), p("height", N))
c("Gauge", "A dial from min (default 0) to max. The fill takes the tone of the highest threshold reached; warning and error are shorthand thresholds",
  p("value", N, True), p("max", N, True), p("min", N), p("title", S), p("label", S), p("format", CHART_FORMAT),
  p("thresholds", arr(obj({"value": N, "tone": enum("default", "positive", "warning", "error")}, ["value"]))),
  p("warning", N), p("error", N))
c("Button", "Shown as an inert chip in the preview", p("label", S), p("child", ALL), p("variant", S))
c("ButtonGroup", "Shown as an inert chip in the preview", p("options", ANY_LIST, True), p("label", S))
c("TextField", "Shown as an inert chip with its placeholder under it",
  p("label", S), p("placeholder", S), p("variant", S))
c("CheckBox", "Shown as an inert chip in the preview", p("label", S))
c("ChoicePicker", "Shown as an inert chip in the preview", p("label", S), p("options", ANY_LIST), p("variant", S))
c("Slider", "Shown as an inert chip in the preview", p("label", S), p("min", N), p("max", N), p("steps", N))
c("DateTimeInput", "Shown as an inert chip in the preview; min and max are ISO 8601",
  p("enableDate", B), p("enableTime", B), p("min", S), p("max", S))
c("Tabs", "Shown as a chip with the first tab's child under it",
  p("tabs", arr(obj({"title": S, "child": ALL}, ["title", "child"])), True))
c("Modal", "Shown as a chip with its content under it", p("content", ALL, True), p("trigger", ALL))
c("FollowUp", "Suggested follow-ups, shown as an inert chip", p("items", ANY_LIST), p("title", S))
c("Video", "A card linking to an http or https video; it is not played", p("url", S, True), p("title", S), p("posterUrl", S))
c("HtmlView", "With url, a link card; otherwise the HTML shown as code, cut to 40 lines",
  p("html", S), p("title", S), p("url", S))
c("Map", "A card linking to OpenStreetMap at center, or the first marker; no map is drawn",
  p("center", obj({"lat": N, "lng": N}, ["lat", "lng"])),
  p("markers", arr(obj({"label": S, "lat": N, "lng": N}, ["lat", "lng"]))), p("selected", S))
c("WorkflowGraph", "A tree of agent threads; parentId names the parent node's id, and other status words mean idle. Set threadId to the id list_threads returns for the node's thread, so its line pulses when that thread is sent a message",
  p("nodes", arr(obj({"id": S, "label": S, "parentId": S, "sublabel": S, "threadId": S,
                      "status": enum("running", "needs_approval", "done", "failed", "idle")},
                     ["id", "label"])), True))

names = list(C)
any_component = {"anyOf": [{"$ref": f"#/$defs/{name}"} for name in names]}


def expand(schema):
    if schema == ALL:
        return any_component
    if isinstance(schema, dict):
        return {k: expand(v) for k, v in schema.items()}
    if isinstance(schema, list):
        return [expand(v) for v in schema]
    return schema


def type_of(schema):
    if schema == ALL:
        return "any"
    if "anyOf" in schema:
        return " | ".join(type_of(option) for option in schema["anyOf"])
    if "enum" in schema:
        return " | ".join(f'"{v}"' for v in schema["enum"])
    kind = schema.get("type")
    if kind == "array":
        if "items" not in schema:
            return "any[]"
        inner = schema["items"]
        text = type_of(inner)
        return f"({text})[]" if isinstance(inner, dict) and "anyOf" in inner else f"{text}[]"
    if kind == "object":
        if "properties" not in schema:
            return "Record<string, any>"
        required = schema.get("required", [])
        fields = ", ".join(
            f"{k}{'' if k in required else '?'}: {type_of(v)}" for k, v in schema["properties"].items())
        return "{" + fields + "}"
    return kind


defs, components = {}, {}
for name, (description, props) in C.items():
    seen_optional = False
    for _, _, required in props:
        if required and seen_optional:
            sys.exit(f"{name}: required prop after optional")
        seen_optional |= not required
    entry = {"type": "object", "description": description,
             "properties": {prop: expand(schema) for prop, schema, _ in props}}
    required = [prop for prop, _, req in props if req]
    if required:
        entry["required"] = required
    defs[name] = entry
    params = ", ".join(f"{prop}{'' if req else '?'}: {type_of(schema)}" for prop, schema, req in props)
    components[name] = {"signature": f"{name}({params})", "description": description}

spec = {
    "id": "a2ui_preview",
    "root": "Column",
    "schema": {"properties": {name: {"$ref": f"#/$defs/{name}"} for name in names}, "$defs": defs},
    "components": components,
}
json.dump(spec, sys.stdout, indent=2, ensure_ascii=False)
print()
