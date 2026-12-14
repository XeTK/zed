//! The canonical JSON of an evaluation, as the conformance fixtures write it
//! (`tests/fixtures/README.md`, "How the tree is summarized").

use serde_json::{Map, Value as Json, json};

use crate::evaluate::{Evaluation, OpenUiError};
use crate::value::Value;

/// `root`, `errors` as `{ code, statementId }`, `errorObjects` (section 8.3),
/// `unresolved`, `orphans`, `incomplete` and `state`.
pub fn summarize(evaluation: &Evaluation) -> Json {
    let errors: Vec<Json> = evaluation
        .errors
        .iter()
        .map(|error| {
            let mut entry = Map::new();
            entry.insert("code".into(), json!(error.code.as_str()));
            if let Some(statement_id) = &error.statement_id {
                entry.insert("statementId".into(), json!(statement_id));
            }
            Json::Object(entry)
        })
        .collect();
    let state: Map<String, Json> = evaluation
        .state
        .iter()
        .map(|(name, value)| (name.clone(), summarize_value(value)))
        .collect();
    json!({
        "root": evaluation.root.as_ref().map_or(Json::Null, summarize_value),
        "errors": errors,
        "errorObjects": evaluation.errors.iter().map(error_object).collect::<Vec<_>>(),
        "unresolved": evaluation.unresolved,
        "orphans": evaluation.orphans,
        "incomplete": evaluation.incomplete,
        "state": state,
    })
}

/// The error object of spec section 8.3. Absent fields are left out.
pub fn error_object(error: &OpenUiError) -> Json {
    let mut object = Map::new();
    object.insert("source".into(), json!(error.source.as_str()));
    object.insert("code".into(), json!(error.code.as_str()));
    let optional = [
        ("statementId", &error.statement_id),
        ("component", &error.component),
        ("path", &error.path),
        ("hint", &error.hint),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            object.insert(key.into(), json!(value));
        }
    }
    object.insert("message".into(), json!(error.message));
    if error.warning {
        object.insert("severity".into(), json!("warning"));
    }
    Json::Object(object)
}

pub fn summarize_value(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(boolean) => json!(boolean),
        Value::Number(number) => summarize_number(*number),
        Value::String(text) => json!(text),
        Value::Array(items) => Json::Array(items.iter().map(summarize_value).collect()),
        Value::Object(map) => Json::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), summarize_value(value)))
                .collect(),
        ),
        Value::Component(component) => {
            let props: Map<String, Json> = component
                .props
                .iter()
                .map(|(name, value)| (name.clone(), summarize_value(value)))
                .filter(|(_, value)| !value.is_null())
                .collect();
            json!({ "type": component.type_name, "props": props })
        }
        Value::Action(calls) => {
            let actions: Vec<Json> = calls
                .iter()
                .map(|call| {
                    let args: Vec<Json> = call.args.iter().map(summarize_value).collect();
                    json!({ "action": call.name, "args": args })
                })
                .collect();
            json!({ "actions": actions })
        }
        Value::Binding(name) => json!({ "$binding": name }),
    }
}

/// Whole numbers print as integers, as in JSON from JavaScript.
fn summarize_number(number: f64) -> Json {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    if number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER {
        json!(number as i64)
    } else {
        serde_json::Number::from_f64(number).map_or(Json::Null, Json::Number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Expr;
    use crate::evaluate::tests::{call, function, reference, run, state, text};

    fn expected(case: &str) -> Json {
        let path = format!(
            "{}/tests/fixtures/{case}/expected.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(path).expect("fixture exists");
        serde_json::from_str(&text).expect("fixture is JSON")
    }

    /// Compares the keys the fixture lists. `errors` is compared as a
    /// multiset, ignoring a `statementId` the fixture leaves out.
    fn assert_matches(case: &str, summary: &Json) {
        let expected = expected(case);
        let Some(expected) = expected.as_object() else {
            panic!("{case}: expected.json is not an object");
        };
        for (key, want) in expected {
            match key.as_str() {
                "errors" | "errorObjects" => {
                    let mut pool = summary[key].as_array().cloned().unwrap_or_default();
                    let wanted = want.as_array().cloned().unwrap_or_default();
                    if key == "errors" {
                        assert_eq!(pool.len(), wanted.len(), "{case}: {key}");
                    }
                    for entry in wanted {
                        let fields = entry.as_object().cloned().unwrap_or_default();
                        let position = pool.iter().position(|actual| {
                            fields.iter().all(|(field, value)| &actual[field] == value)
                        });
                        let Some(position) = position else {
                            panic!("{case}: no {key} entry matches {entry}");
                        };
                        pool.remove(position);
                    }
                }
                _ => assert_eq!(&summary[key], want, "{case}: {key}"),
            }
        }
    }

    #[test]
    fn fixture_entry_001_root_statement() {
        let evaluation = run(vec![
            (
                "root",
                call("Stack", vec![Expr::Array(vec![reference("t")])]),
            ),
            ("t", call("Text", vec![text("Hi")])),
        ]);
        assert_matches("entry/001-root-statement", &summarize(&evaluation));
    }

    #[test]
    fn fixture_errors_005_shape_missing_required_metric() {
        let evaluation = run(vec![
            (
                "root",
                call(
                    "Stack",
                    vec![Expr::Array(vec![
                        call("Text", vec![text("a")]),
                        reference("chart"),
                    ])],
                ),
            ),
            ("chart", call("Metric", vec![text("Revenue")])),
        ]);
        assert_matches(
            "errors/005-shape-missing-required-metric",
            &summarize(&evaluation),
        );
    }

    #[test]
    fn fixture_state_002_binding_two_way() {
        let evaluation = run(vec![
            ("$query", text("")),
            (
                "root",
                call(
                    "Stack",
                    vec![Expr::Array(vec![
                        reference("search"),
                        call(
                            "Text",
                            vec![Expr::Binary {
                                op: crate::ast::BinaryOp::Add,
                                left: Box::new(text("You typed: ")),
                                right: Box::new(state("$query")),
                            }],
                        ),
                    ])],
                ),
            ),
            (
                "search",
                call(
                    "Input",
                    vec![text("search"), text("Search"), state("$query")],
                ),
            ),
        ]);
        assert_matches("state/002-binding-two-way", &summarize(&evaluation));
    }

    #[test]
    fn fixture_actions_009_custom_action() {
        let copy = |value: &str| function("CopyToClipboard", vec![text(value)]);
        let evaluation = run(vec![
            (
                "root",
                call(
                    "Stack",
                    vec![Expr::Array(vec![
                        reference("copy"),
                        reference("both"),
                        reference("share"),
                    ])],
                ),
            ),
            ("copy", call("Button", vec![text("Copy"), copy("hello")])),
            (
                "both",
                call(
                    "Button",
                    vec![
                        text("Both"),
                        call(
                            "Action",
                            vec![Expr::Array(vec![
                                copy("a b"),
                                function("ToAssistant", vec![text("Copied")]),
                            ])],
                        ),
                    ],
                ),
            ),
            (
                "share",
                call(
                    "Button",
                    vec![text("Share"), Expr::Null, Expr::Null, copy("link")],
                ),
            ),
        ]);
        assert_matches("actions/009-custom-action", &summarize(&evaluation));
    }

    #[test]
    fn numbers_print_like_javascript() {
        assert_eq!(summarize_number(10.0), json!(10));
        assert_eq!(summarize_number(-0.0), json!(0));
        assert_eq!(summarize_number(1.5), json!(1.5));
        assert_eq!(summarize_number(f64::INFINITY), Json::Null);
    }
}
