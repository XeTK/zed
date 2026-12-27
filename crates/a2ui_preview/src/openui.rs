//! OpenUI Lang support (#271): the components of `Catalog::with_all_components()` as an
//! OpenUI LibrarySpec, with their A2UI names and props.

use std::collections::HashSet;
use std::sync::LazyLock;

use openui_lang::evaluate::{
    CustomFunctions, ErrorCode as OpenUiCode, Evaluation, OpenUiError, Options, evaluate_with,
};
use openui_lang::library::Library;
use openui_lang::summary::summarize_value;
use openui_lang::{ActionCall, ComponentValue, Value, parser, source};
use serde_json::{Map, Value as Json, json};

use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::surface::{ROOT_COMPONENT_ID, Surface};

pub const LIBRARY_JSON: &str = include_str!("openui_library.json");
pub const SURFACE_ID: &str = "openui";
pub const FILE_SUFFIX: &str = ".oui";

static LIBRARY: LazyLock<Result<Library, String>> =
    LazyLock::new(|| Library::from_json(LIBRARY_JSON));

/// Parses and evaluates a whole OpenUI program into one surface for the A2UI renderers.
pub fn parse_report(text: &str) -> (Surface, Vec<ProtocolError>) {
    let library = match &*LIBRARY {
        Ok(library) => library,
        Err(error) => {
            let error = ProtocolError::new(
                ErrorCode::IntegrityError,
                format!("the OpenUI component library does not load: {error}"),
            );
            return (Surface::new(SURFACE_ID), vec![error]);
        }
    };
    let program = parser::parse(&source::prepare(text));
    let options = Options {
        keep_unknown_components: true,
    };
    lower(&evaluate_with(
        &program,
        library,
        &CustomFunctions::new(),
        options,
    ))
}

const PROMPT_RULES: &[&str] = &[
    "Write OpenUI Lang: one statement per line, `name = expression`. Start with `root = ...`, the component that is the whole page, usually a Column.",
    "Call a component by name with positional arguments in the order of its signature below. Optional arguments (marked ?) can only be left out from the end.",
    "A `children` argument takes a list of components and a `child` argument one: Column([Title(\"Report\"), chart]). Write a component inline, or in its own statement and use its name. Names can be used before their statement, so write root first and the details after it.",
    "Values are written as in JSON, except that object keys need no quotes: \"text\", 12.5, true, null, [1, 2] and {label: \"Runs\", value: 120}.",
    "A \"percent\" format, in a chart or a table column, takes a fraction between 0 and 1, not a whole number: write 0.41 to show 41%.",
    "To ask the person something, show a form with show_a2ui_preview: inputs, then a Button with @ToAssistant. In a Zed agent thread, end your turn and the answer arrives as a message; otherwise read it with wait_for_form_answer and the form_id that show_a2ui_preview returns. Bind an input to a $variable to name its value in the answer and to preselect one.",
    "Save the report as a file ending in .oui, or pass the text to show_a2ui_preview. A markdown code fence around it is allowed.",
];

/// The OpenUI prompt for this library (spec `prompt.md`, section 4.4): the syntax rules,
/// then one line per component, `signature — description`, in library order.
pub fn prompt() -> Json {
    let library: Json = serde_json::from_str(LIBRARY_JSON).unwrap_or_default();
    let components: Vec<String> = library["components"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, component)| {
            let signature = component["signature"].as_str().unwrap_or(name);
            match component["description"].as_str() {
                Some(description) => format!("{signature} — {description}"),
                None => signature.to_string(),
            }
        })
        .collect();
    json!({ "rules": PROMPT_RULES, "components": components })
}

/// For text with no file name: every A2UI JSONL line is an object, while OpenUI starts
/// with a statement such as `root = ...` or a markdown fence.
pub fn looks_like_openui(text: &str) -> bool {
    let text = text.trim_start();
    !text.is_empty() && !text.starts_with('{')
}

/// Flattens the evaluated tree into components that refer to each other by ID, as A2UI
/// expects: every slot (`child`, `children`, `content`, a tab's `child`) holds IDs.
pub fn lower(evaluation: &Evaluation) -> (Surface, Vec<ProtocolError>) {
    let mut errors = lower_errors(&evaluation.errors);
    let mut lowering = Lowering::default();
    lowering.used_ids.insert(ROOT_COMPONENT_ID.to_string());
    match &evaluation.root {
        Some(Value::Component(root)) => {
            lowering.component(root, ROOT_COMPONENT_ID.to_string());
        }
        Some(other) => errors.push(ProtocolError::new(
            ErrorCode::IntegrityError,
            format!("root must be a component, not {}", summarize_value(other)),
        )),
        None => {}
    }

    let mut surface = Surface::new(SURFACE_ID);
    surface.unknown_components_reported = true;
    let state: Map<String, Json> = evaluation
        .state
        .iter()
        .map(|(name, value)| (state_key(name).to_string(), lowering.value(value)))
        .collect();
    surface.data_model.replace(Json::Object(state));
    for component in lowering.components {
        surface.upsert_component(component);
    }
    (surface, errors)
}

#[derive(Default)]
struct Lowering {
    components: Vec<ComponentSpec>,
    used_ids: HashSet<String>,
    generated_count: usize,
}

impl Lowering {
    fn component(&mut self, component: &ComponentValue, id: String) -> String {
        if let Some(arguments) = &component.unknown_arguments {
            let mut children = Vec::new();
            for argument in arguments {
                self.components_in(argument, &mut children);
            }
            let props = if children.is_empty() {
                Map::new()
            } else {
                Map::from_iter([("children".to_string(), json!(children))])
            };
            self.components.push(ComponentSpec {
                id: id.clone(),
                component: component.type_name.clone(),
                props,
            });
            return id;
        }
        let props = component
            .props
            .iter()
            // A2UI reads a missing prop as its default, but a `null` child as a bad ID.
            .filter(|(_, value)| **value != Value::Null)
            .map(|(name, value)| (name.clone(), self.value(value)))
            .collect();
        self.components.push(ComponentSpec {
            id: id.clone(),
            component: component.type_name.clone(),
            props,
        });
        id
    }

    /// The components found in an argument of an unknown component, which has no props to
    /// hold them, as the IDs of its children.
    fn components_in(&mut self, value: &Value, children: &mut Vec<String>) {
        match value {
            Value::Component(component) => {
                let id = self.id_for(component);
                children.push(self.component(component, id));
            }
            Value::Array(items) => {
                for item in items {
                    self.components_in(item, children);
                }
            }
            Value::Object(entries) => {
                for entry in entries.values() {
                    self.components_in(entry, children);
                }
            }
            _ => {}
        }
    }

    /// The statement name when it is free, so errors name what the author wrote. A
    /// statement used twice gets a second copy under a generated ID, which contains `#`
    /// and so never clashes with a statement name.
    fn id_for(&mut self, component: &ComponentValue) -> String {
        if let Some(statement) = &component.statement_id
            && self.used_ids.insert(statement.clone())
        {
            return statement.clone();
        }
        self.generated_count += 1;
        format!("{}#{}", component.type_name, self.generated_count)
    }

    /// The action that sends something back. `@OpenUrl`, `@Set`, `@Reset` and `@Run` act
    /// in the client, so they become a `functionCall`, which the preview never runs.
    fn action(&mut self, calls: &[ActionCall]) -> Json {
        let sends = calls
            .iter()
            .find(|call| !matches!(call.name.as_str(), "OpenUrl" | "Set" | "Reset" | "Run"));
        let Some(call) = sends else {
            return calls
                .first()
                .map_or(Json::Null, |call| json!({ "functionCall": call.name }));
        };
        let mut event = Map::from_iter([("name".to_string(), json!(call.name))]);
        if call.name == "ToAssistant" {
            if let Some(message @ Value::String(_)) = call.args.first() {
                event.insert("userMessage".to_string(), self.value(message));
            }
            if let Some(context @ Value::Object(_)) = call.args.get(1) {
                event.insert("context".to_string(), self.value(context));
            }
        }
        json!({ "event": event })
    }

    fn value(&mut self, value: &Value) -> Json {
        match value {
            Value::Array(items) => Json::Array(items.iter().map(|item| self.value(item)).collect()),
            Value::Object(entries) => Json::Object(
                entries
                    .iter()
                    .map(|(key, value)| (key.clone(), self.value(value)))
                    .collect(),
            ),
            Value::Component(component) => {
                let id = self.id_for(component);
                Json::String(self.component(component, id))
            }
            Value::Action(calls) => self.action(calls),
            Value::Binding(name) => json!({ "@path": format!("/{}", state_key(name)) }),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                summarize_value(value)
            }
        }
    }
}

fn state_key(name: &str) -> &str {
    name.strip_prefix('$').unwrap_or(name)
}

/// One line for each component's prop errors of one kind: a single wrong shape is otherwise
/// reported once per column and row.
fn lower_errors(errors: &[OpenUiError]) -> Vec<ProtocolError> {
    let is_prop_error = |error: &OpenUiError| {
        matches!(
            error.code,
            OpenUiCode::TypeMismatch | OpenUiCode::MissingRequired | OpenUiCode::NullRequired
        ) && error.component.is_some()
            && error.path.is_some()
    };
    let same_kind = |left: &OpenUiError, right: &OpenUiError| {
        left.code == right.code
            && left.component == right.component
            && left.statement_id == right.statement_id
    };
    let mut groups: Vec<Vec<&OpenUiError>> = Vec::new();
    for error in errors {
        let group = groups.iter_mut().find(|group| {
            is_prop_error(error)
                && group
                    .first()
                    .is_some_and(|first| is_prop_error(first) && same_kind(first, error))
        });
        match group {
            Some(group) => group.push(error),
            None => groups.push(vec![error]),
        }
    }
    groups
        .iter()
        .filter_map(|group| lower_group(group))
        .collect()
}

fn lower_group(group: &[&OpenUiError]) -> Option<ProtocolError> {
    let first = *group.first()?;
    let mut fields: Vec<&str> = Vec::new();
    for error in group {
        let field = error
            .path
            .as_deref()
            .and_then(|path| path.split('/').nth(1));
        if let Some(field) = field
            && !fields.contains(&field)
        {
            fields.push(field);
        }
    }
    let shapes: Vec<String> = fields
        .iter()
        .filter_map(|field| expected_shape(first.component.as_deref()?, field))
        .collect();
    let mut error = first.clone();
    if !shapes.is_empty() {
        error.hint = Some(format!("expects {}", shapes.join(", ")));
    }
    if group.len() > 1 {
        error.path = None;
        error.message = format!("{} errors in {}", group.len(), fields.join(", "));
    }
    Some(lower_error(&error))
}

/// `columns: {key, label?, format?, align?}[]`, from the library's schema for that prop.
fn expected_shape(component: &str, field: &str) -> Option<String> {
    fn shape(schema: &Json) -> String {
        if let Some(items) = schema.get("items") {
            return format!("{}[]", shape(items));
        }
        if let Some(properties) = schema.get("properties").and_then(Json::as_object) {
            let required = schema.get("required").and_then(Json::as_array);
            let names: Vec<String> = properties
                .keys()
                .map(|name| {
                    let is_required =
                        required.is_some_and(|required| required.iter().any(|entry| entry == name));
                    format!("{name}{}", if is_required { "" } else { "?" })
                })
                .collect();
            return format!("{{{}}}", names.join(", "));
        }
        if let Some(values) = schema.get("enum").and_then(Json::as_array) {
            let values: Vec<String> = values.iter().map(Json::to_string).collect();
            return values.join(" | ");
        }
        match schema.get("type").and_then(Json::as_str) {
            Some(kind) => kind.to_string(),
            None => "component".to_string(),
        }
    }
    let library = LIBRARY.as_ref().ok()?;
    let param = library
        .components
        .get(component)?
        .props
        .iter()
        .find(|param| param.name == field)?;
    Some(format!("{field}: {}", shape(&param.schema)))
}

fn lower_error(error: &OpenUiError) -> ProtocolError {
    let code = match error.code {
        OpenUiCode::ParseFailed | OpenUiCode::ParseException => ErrorCode::ParseError,
        OpenUiCode::UnknownComponent => ErrorCode::UnknownComponent,
        OpenUiCode::MissingRequired
        | OpenUiCode::NullRequired
        | OpenUiCode::TypeMismatch
        | OpenUiCode::ExcessArgs
        | OpenUiCode::InlineReserved
        | OpenUiCode::NoRoot => ErrorCode::IntegrityError,
        _ => ErrorCode::ExpressionError,
    };
    let mut message = error.code.as_str().to_string();
    if let Some(statement) = &error.statement_id {
        message.push_str(&format!(" in {statement}"));
    }
    if let Some(path) = &error.path {
        message.push_str(&format!(" at {path}"));
    }
    message.push_str(&format!(": {}", error.message));
    if let Some(hint) = &error.hint {
        message.push_str(&format!(" ({hint})"));
    }
    ProtocolError::new(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::charts::format::{Format, format_value};
    use crate::components::data_table::badge_tone;
    use crate::components::report::Tone;

    fn sorted_keys(value: &Json) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    fn collect_refs<'a>(value: &'a Json, refs: &mut Vec<&'a str>) {
        match value {
            Json::Object(object) => {
                for (key, inner) in object {
                    match (key.as_str(), inner) {
                        ("$ref", Json::String(reference)) => refs.push(reference),
                        _ => collect_refs(inner, refs),
                    }
                }
            }
            Json::Array(items) => items.iter().for_each(|item| collect_refs(item, refs)),
            _ => {}
        }
    }

    fn component<'a>(surface: &'a Surface, id: &str) -> &'a ComponentSpec {
        surface
            .component(id)
            .unwrap_or_else(|| panic!("no component {id:?}"))
    }

    #[test]
    fn scenario_nested_openui_components_render_as_a2ui_components() {
        let (surface, errors) = parse_report(
            "root = Column([header, Card(Text(\"Body\")), Tabs([{title: \"Log\", child: Text(\"Line\")}])])\n\
             header = Title(\"Report\", \"lg\")",
        );
        assert_eq!(errors, []);
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.component, "Column");
        assert_eq!(
            root.prop("children"),
            Some(&json!(["header", "Card#1", "Tabs#3"]))
        );
        assert_eq!(
            component(&surface, "header").prop("size"),
            Some(&json!("lg"))
        );
        assert_eq!(
            component(&surface, "Card#1").prop("child"),
            Some(&json!("Text#2"))
        );
        assert_eq!(
            component(&surface, "Tabs#3").prop("tabs"),
            Some(&json!([{"title": "Log", "child": "Text#4"}]))
        );
        assert_eq!(
            component(&surface, "Text#4").prop("text"),
            Some(&json!("Line"))
        );
        assert_eq!(surface.components.len(), 6);
    }

    #[test]
    fn a_statement_used_twice_gets_a_second_id() {
        let (surface, errors) = parse_report("root = Row([badge, badge])\nbadge = Badge(\"New\")");
        assert_eq!(errors, []);
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.prop("children"), Some(&json!(["badge", "Badge#1"])));
        assert_eq!(
            component(&surface, "Badge#1").prop("label"),
            Some(&json!("New"))
        );
    }

    #[test]
    fn whole_numbers_stay_integers_and_state_becomes_the_data_model() {
        let (surface, errors) = parse_report("$name = \"Ada\"\nroot = Grid([Text($name)], 2)");
        assert_eq!(errors, []);
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.prop("columns"), Some(&json!(2)));
        assert_eq!(
            component(&surface, "Text#1").prop("text"),
            Some(&json!("Ada"))
        );
        assert_eq!(surface.data_model.value(), &json!({"name": "Ada"}));
    }

    #[test]
    fn scenario_openui_errors_are_listed_like_a2ui_errors() {
        let (surface, errors) = parse_report("root = Column([Mystery(\"x\"), Text()])");
        assert!(surface.has_root());
        let codes: Vec<ErrorCode> = errors.iter().map(|error| error.code).collect();
        assert!(codes.contains(&ErrorCode::UnknownComponent), "{errors:?}");
        assert!(codes.contains(&ErrorCode::IntegrityError), "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|error| error.message.starts_with("unknown-component in root")),
            "{errors:?}"
        );
    }

    const STACK_REPORT: &str = include_str!("../fixtures/stack-root.oui");

    #[test]
    fn scenario_a_stack_can_be_the_root_of_an_oui_file() {
        let (surface, errors) = parse_report(STACK_REPORT);
        assert_eq!(errors, []);
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.component, "Stack");
        assert_eq!(
            root.prop("children"),
            Some(&json!(["header", "stats", "panels", "tags"]))
        );
        assert_eq!(root.prop("direction"), Some(&json!("column")));
        assert_eq!(root.prop("gap"), Some(&json!("l")));
        assert_eq!(component(&surface, "stats").component, "Stack");
        assert_eq!(component(&surface, "tags").prop("wrap"), Some(&json!(true)));
    }

    #[test]
    fn scenario_stack_arguments_are_positional_in_the_official_order() {
        let (surface, errors) = parse_report(
            "root = Stack([Text(\"a\")], \"row\", \"xl\", \"baseline\", \"around\", true)",
        );
        assert_eq!(errors, []);
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.prop("children"), Some(&json!(["Text#1"])));
        assert_eq!(root.prop("direction"), Some(&json!("row")));
        assert_eq!(root.prop("gap"), Some(&json!("xl")));
        assert_eq!(root.prop("align"), Some(&json!("baseline")));
        assert_eq!(root.prop("justify"), Some(&json!("around")));
        assert_eq!(root.prop("wrap"), Some(&json!(true)));
    }

    #[test]
    fn scenario_a_stack_with_only_children_leaves_every_other_prop_unset() {
        let (surface, errors) = parse_report("root = Stack([Text(\"a\")])");
        assert_eq!(errors, []);
        let root = component(&surface, ROOT_COMPONENT_ID);
        for prop in ["direction", "gap", "align", "justify", "wrap"] {
            assert_eq!(root.prop(prop), None, "{prop}");
        }
    }

    #[test]
    fn scenario_an_invalid_stack_value_is_dropped_and_reported() {
        let (surface, errors) = parse_report(
            "root = Stack([Text(\"a\")], \"diagonal\", \"huge\", \"start\", \"spaceBetween\")",
        );
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.component, "Stack");
        assert_eq!(root.prop("direction"), None);
        assert_eq!(root.prop("gap"), None);
        assert_eq!(root.prop("justify"), None);
        assert_eq!(root.prop("align"), Some(&json!("start")));
        let [error] = errors.as_slice() else {
            panic!("one line for the three values: {errors:?}");
        };
        assert_eq!(error.code, ErrorCode::IntegrityError);
        assert!(
            error.message.starts_with(
                "type-mismatch in root: 3 errors in direction, gap, justify (expects "
            ),
            "{error:?}"
        );

        let (surface, errors) = parse_report("root = Stack()");
        assert!(!surface.has_root());
        assert!(
            errors
                .iter()
                .any(|error| error.message.starts_with("missing-required in root")),
            "{errors:?}"
        );
    }

    #[test]
    fn scenario_a_stack_report_that_is_still_being_written_renders_at_every_length() {
        for (length, _) in STACK_REPORT.char_indices() {
            let (surface, _) = parse_report(&STACK_REPORT[..length]);
            if surface.has_root() {
                assert_eq!(
                    component(&surface, ROOT_COMPONENT_ID).component,
                    "Stack",
                    "after {length} bytes"
                );
            }
        }
    }

    fn unknown_component_errors(errors: &[ProtocolError]) -> usize {
        errors
            .iter()
            .filter(|error| error.code == ErrorCode::UnknownComponent)
            .count()
    }

    #[test]
    fn scenario_an_unknown_component_among_siblings_leaves_the_rest_of_the_report() {
        let (surface, errors) =
            parse_report("root = Stack([Title(\"Report\"), Mystery(\"x\"), Text(\"after\")])");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::UnknownComponent);
        assert!(surface.unknown_components_reported);
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(
            root.prop("children"),
            Some(&json!(["Title#1", "Mystery#2", "Text#3"]))
        );
        let mystery = component(&surface, "Mystery#2");
        assert_eq!(mystery.component, "Mystery");
        assert_eq!(mystery.prop("children"), None);
        assert_eq!(
            component(&surface, "Text#3").prop("text"),
            Some(&json!("after"))
        );
    }

    #[test]
    fn scenario_an_unknown_component_keeps_the_components_in_its_arguments() {
        let (surface, errors) = parse_report(
            "root = Column([Carousel(\"label\", [[Text(\"a\")], [Card(Text(\"b\"))]], {note: Text(\"c\")}, 3)])",
        );
        assert_eq!(unknown_component_errors(&errors), 1, "{errors:?}");
        assert_eq!(errors.len(), 1, "{errors:?}");
        let carousel = component(&surface, "Carousel#1");
        assert_eq!(
            carousel.prop("children"),
            Some(&json!(["Text#2", "Card#3", "Text#5"]))
        );
        assert_eq!(
            component(&surface, "Card#3").prop("child"),
            Some(&json!("Text#4"))
        );
        assert_eq!(
            component(&surface, "Text#5").prop("text"),
            Some(&json!("c"))
        );
    }

    #[test]
    fn scenario_an_unknown_root_still_shows_its_children() {
        let (surface, errors) = parse_report("root = Mystery([Text(\"a\"), Badge(\"b\")])");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::UnknownComponent);
        assert!(surface.has_root());
        let root = component(&surface, ROOT_COMPONENT_ID);
        assert_eq!(root.component, "Mystery");
        assert_eq!(root.prop("children"), Some(&json!(["Text#1", "Badge#2"])));
    }

    #[test]
    fn scenario_an_unknown_component_is_reported_once() {
        let (surface, errors) = parse_report(
            "root = Stack([shape, shape, Outer([Inner(Text(\"x\"))])])\nshape = Mystery()",
        );
        assert_eq!(unknown_component_errors(&errors), 3, "{errors:?}");
        assert_eq!(errors.len(), 3, "{errors:?}");
        let names: Vec<&str> = errors
            .iter()
            .filter_map(|error| error.message.split("Unknown component ").nth(1))
            .map(|rest| rest.split(' ').next().unwrap_or_default())
            .collect();
        assert_eq!(names, ["Mystery", "Outer", "Inner"]);
        assert!(surface.has_root());
    }

    #[test]
    fn scenario_a_report_with_an_unknown_component_that_is_still_being_written_renders_at_every_length()
     {
        let report = include_str!("../fixtures/stack-unknown.oui");
        let mut roots = 0;
        for (length, _) in report.char_indices() {
            let (surface, errors) = parse_report(&report[..length]);
            assert!(
                unknown_component_errors(&errors) <= 1,
                "after {length} bytes"
            );
            if surface.has_root() {
                roots += 1;
                assert_eq!(
                    component(&surface, ROOT_COMPONENT_ID).component,
                    "Stack",
                    "after {length} bytes"
                );
            }
        }
        assert!(roots > 0, "no prefix had a root");
        let (surface, errors) = parse_report(report);
        assert_eq!(unknown_component_errors(&errors), 1, "{errors:?}");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(component(&surface, "slides").component, "Carousel");
    }

    #[test]
    fn an_unknown_component_in_a_table_cell_or_an_untyped_list_is_left_empty() {
        let (surface, errors) = parse_report(
            "root = Column([DataTable([{key: \"status\"}, {key: \"n\"}], [{status: Tag(\"ok\"), n: 1}]), ButtonGroup([Tag(\"x\"), \"keep\"])])",
        );
        assert_eq!(unknown_component_errors(&errors), 2, "{errors:?}");
        assert_eq!(errors.len(), 2, "{errors:?}");
        let table = surface
            .components
            .values()
            .find(|component| component.component == "DataTable")
            .expect("a table");
        assert_eq!(table.prop("rows"), Some(&json!([{"status": null, "n": 1}])));
        let group = surface
            .components
            .values()
            .find(|component| component.component == "ButtonGroup")
            .expect("a button group");
        assert_eq!(group.prop("options"), Some(&json!(["keep"])));
        assert!(
            surface
                .components
                .values()
                .all(|component| component.component != "Tag"),
            "no component was made for the Tag"
        );
    }

    #[test]
    fn an_unknown_component_in_a_typed_data_slot_is_reported_once() {
        let (_, errors) =
            parse_report("root = Column([DataTable([Tag(\"x\"), {key: \"a\"}], [{a: 1}])])");
        assert_eq!(unknown_component_errors(&errors), 1, "{errors:?}");
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[test]
    fn a_table_written_in_shorthand_parses_without_errors() {
        let (surface, errors) = parse_report(
            "root = Column([DataTable([\"Thing\", {key: \"w\", label: \"What\"}], [[\"Fix\", Tag(\"x\")], [\"PR\"], {Thing: \"VM\", w: \"Open\"}], null, false, 10)])",
        );
        assert_eq!(unknown_component_errors(&errors), 1, "{errors:?}");
        assert_eq!(errors.len(), 1, "{errors:?}");
        let table = surface
            .components
            .values()
            .find(|component| component.component == "DataTable")
            .expect("a table");
        assert_eq!(
            table.prop("columns"),
            Some(&json!(["Thing", {"key": "w", "label": "What"}]))
        );
        assert_eq!(
            table.prop("rows"),
            Some(&json!([["Fix", null], ["PR"], {"Thing": "VM", "w": "Open"}]))
        );
    }

    #[test]
    fn repeated_prop_errors_of_one_component_are_one_line_with_the_expected_shape() {
        let (_, errors) = parse_report(
            "root = Column([need])\nneed = DataTable([[1], [2]], [\"a\", \"b\", \"c\", \"d\"])",
        );
        let messages: Vec<&str> = errors.iter().map(|error| error.message.as_str()).collect();
        assert_eq!(
            messages,
            ["type-mismatch in need: 6 errors in columns, rows \
              (expects columns: {key, label?, format?, align?}[], rows: object[])"]
        );
    }

    #[test]
    fn text_without_a_root_has_no_root_component() {
        let (surface, _) = parse_report("");
        assert!(!surface.has_root());
    }

    #[test]
    fn the_prompt_lists_every_component_on_one_line() {
        let prompt = prompt();
        let lines = prompt["components"].as_array().expect("a list");
        assert_eq!(lines.len(), Catalog::with_all_components().names().len());
        assert!(lines[0].as_str().is_some_and(
            |line| line.starts_with("Column(children?: any[]") && line.contains(" — ")
        ));
        assert!(
            lines
                .iter()
                .all(|line| !line.as_str().unwrap_or("\n").contains('\n'))
        );
    }

    #[test]
    fn the_percent_rule_matches_how_a_percent_format_shows_a_value() {
        assert!(
            PROMPT_RULES
                .iter()
                .any(|rule| rule.contains("write 0.41 to show 41%"))
        );
        assert_eq!(
            format_value(0.41, &Format::Percent).expect("a percent"),
            "41%"
        );
    }

    #[test]
    fn the_badge_words_in_the_library_get_the_tones_badge_tone_gives_them() {
        let library: Json = serde_json::from_str(LIBRARY_JSON).expect("valid JSON");
        let description = library["components"]["DataTable"]["description"]
            .as_str()
            .expect("a description");
        let groups: [(Tone, &[&str]); 3] = [
            (Tone::Positive, &["passed", "pass", "ok", "success", "done"]),
            (Tone::Negative, &["failed", "fail", "error", "err"]),
            (Tone::Warning, &["flaky", "warn", "warning", "pending"]),
        ];
        for (tone, words) in groups {
            for word in words {
                assert_eq!(badge_tone(word), tone, "{word}");
                assert!(
                    description.contains(&format!("'{word}'")),
                    "{word} is not documented"
                );
            }
        }
    }

    #[test]
    fn library_matches_the_catalog_and_every_ref_resolves() {
        let library: Json = serde_json::from_str(LIBRARY_JSON).expect("valid JSON");
        let names = Catalog::with_all_components().names();
        let definitions = &library["schema"]["$defs"];

        assert_eq!(sorted_keys(&library["components"]), names);
        assert_eq!(sorted_keys(&library["schema"]["properties"]), names);
        assert_eq!(sorted_keys(definitions), names);
        let root = library["root"].as_str().expect("a root");
        assert!(names.contains(&root));

        let mut refs = Vec::new();
        collect_refs(&library["schema"], &mut refs);
        assert!(!refs.is_empty());
        for reference in refs {
            // A marker `openui_lang` reads as an action slot, not a definition: `$defs` holds
            // components only.
            if reference == "#/$defs/ActionExpression" {
                continue;
            }
            let name = reference
                .strip_prefix("#/$defs/")
                .unwrap_or_else(|| panic!("{reference} is not a $defs reference"));
            assert!(
                definitions.get(name).is_some(),
                "{reference} does not resolve"
            );
        }
    }
}
