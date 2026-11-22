//! Resolves A2UI dynamic values: literals, `@path` data bindings and `@call` functions.
//!
//! Spec: <https://a2ui.org/concepts/data-binding/>. Absolute paths are JSON Pointers
//! (RFC 6901) from the data model root; relative paths resolve against the current
//! list item.

use serde_json::{Map, Value, json};

use crate::data_model::DataModel;
use crate::error::{ErrorCode, ProtocolError};
use crate::functions;

/// Where a binding is evaluated. Inside a list template `base_path` is the item's
/// pointer (for example `/guests/0`) and `index` is the item's 0-based position.
pub struct Scope<'a> {
    pub model: &'a DataModel,
    pub base_path: Option<String>,
    pub index: Option<usize>,
}

/// Literals resolve to themselves. Bindings are looked up and `@call`s are evaluated;
/// arrays and object values are resolved element by element.
pub fn resolve(value: &Value, scope: &Scope) -> Result<Value, ProtocolError> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| resolve(item, scope))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(object) => {
            if let Some(path) = object.get("@path") {
                return resolve_path(path, scope);
            }
            if let Some(name) = object.get("@call") {
                return resolve_call(name, object.get("args"), scope);
            }
            resolve_object(object, scope).map(Value::Object)
        }
        literal => Ok(literal.clone()),
    }
}

/// Numbers and booleans become text and `null` becomes `""`. Arrays and objects are errors.
pub fn resolve_string(value: &Value, scope: &Scope) -> Result<String, ProtocolError> {
    text_of(&resolve(value, scope)?)
}

pub fn resolve_number(value: &Value, scope: &Scope) -> Result<f64, ProtocolError> {
    match resolve(value, scope)? {
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| expression_error("number is out of range")),
        other => Err(expression_error(format!(
            "expected a number, found {}",
            kind(&other)
        ))),
    }
}

pub fn resolve_bool(value: &Value, scope: &Scope) -> Result<bool, ProtocolError> {
    match resolve(value, scope)? {
        Value::Bool(flag) => Ok(flag),
        other => Err(expression_error(format!(
            "expected true or false, found {}",
            kind(&other)
        ))),
    }
}

pub(crate) fn expression_error(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::ExpressionError, message)
}

pub(crate) fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

pub(crate) fn text_of(value: &Value) -> Result<String, ProtocolError> {
    match value {
        Value::Null => Ok(String::new()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Array(_) | Value::Object(_) => Err(expression_error(format!(
            "expected text, found {}",
            kind(value)
        ))),
    }
}

fn resolve_object(
    object: &Map<String, Value>,
    scope: &Scope,
) -> Result<Map<String, Value>, ProtocolError> {
    object
        .iter()
        .map(|(key, item)| Ok((key.clone(), resolve(item, scope)?)))
        .collect()
}

fn resolve_path(path: &Value, scope: &Scope) -> Result<Value, ProtocolError> {
    let Value::String(path) = path else {
        return Err(expression_error("`@path` must be a string"));
    };
    read_path(path, scope)
}

/// `@index` is the template index. Any other path is read from the model, and a path
/// that is not there is `null`.
pub(crate) fn read_path(path: &str, scope: &Scope) -> Result<Value, ProtocolError> {
    if path == "@index" {
        return Ok(index_value(scope, 0));
    }
    let pointer = pointer_for(path, scope)?;
    Ok(scope.model.get(&pointer).cloned().unwrap_or(Value::Null))
}

pub(crate) fn index_value(scope: &Scope, offset: usize) -> Value {
    scope
        .index
        .map_or(Value::Null, |index| json!(index.saturating_add(offset)))
}

/// Replaces each `${path}` with the text of the value at that path. `\${` is a literal
/// `${`. Function calls inside `${...}` and an unclosed `${` are errors: literals and calls
/// inside an expression are not supported yet.
pub(crate) fn interpolate(template: &str, scope: &Scope) -> Result<String, ProtocolError> {
    let mut output = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once("${") {
        if let Some(literal) = before.strip_suffix('\\') {
            output.push_str(literal);
            output.push_str("${");
            rest = after;
            continue;
        }
        output.push_str(before);
        let Some((expression, remainder)) = after.split_once('}') else {
            return Err(expression_error(format!("unclosed `${{` in {template:?}")));
        };
        if expression.contains('(') {
            return Err(expression_error(
                "function calls inside `${...}` are not supported",
            ));
        }
        output.push_str(&text_of(&read_path(expression.trim(), scope)?)?);
        rest = remainder;
    }
    output.push_str(rest);
    Ok(output)
}

pub(crate) fn pointer_for(path: &str, scope: &Scope) -> Result<String, ProtocolError> {
    if path.starts_with('/') {
        return Ok(path.to_string());
    }
    let Some(base) = &scope.base_path else {
        return Err(expression_error(format!(
            "relative path {path:?} is only valid inside a list template"
        )));
    };
    if path.is_empty() {
        return Ok(base.clone());
    }
    Ok(format!("{}/{}", base.trim_end_matches('/'), path))
}

/// `@call` arguments are resolved first, so nested calls and bindings work.
fn resolve_call(name: &Value, args: Option<&Value>, scope: &Scope) -> Result<Value, ProtocolError> {
    let Value::String(name) = name else {
        return Err(expression_error("`@call` must be a string"));
    };
    let arguments = match args {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(object)) => resolve_object(object, scope)?,
        Some(other) => {
            return Err(expression_error(format!(
                "`args` must be an object, found {}",
                kind(other)
            )));
        }
    };
    if name == "@index" {
        let offset = match arguments.get("offset") {
            None | Some(Value::Null) => 0,
            Some(Value::Number(number)) => number
                .as_u64()
                .and_then(|offset| usize::try_from(offset).ok())
                .ok_or_else(|| expression_error("`offset` must be a non-negative integer"))?,
            Some(other) => {
                return Err(expression_error(format!(
                    "`offset` must be a number, found {}",
                    kind(other)
                )));
            }
        };
        return Ok(index_value(scope, offset));
    }
    functions::call_function(name, &arguments, scope)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> DataModel {
        DataModel::new(json!({
            "title": "Hi",
            "count": 3,
            "flag": false,
            "nothing": null,
            "guests": [{"name": "Ada", "age": 36}, {"name": "Grace"}],
        }))
    }

    fn root_scope(model: &DataModel) -> Scope<'_> {
        Scope {
            model,
            base_path: None,
            index: None,
        }
    }

    fn item_scope(model: &DataModel, index: usize) -> Scope<'_> {
        Scope {
            model,
            base_path: Some(format!("/guests/{index}")),
            index: Some(index),
        }
    }

    fn error_code(value: &Value, scope: &Scope) -> ErrorCode {
        resolve(value, scope).expect_err("error").code
    }

    #[test]
    fn literals_resolve_to_themselves() {
        let model = model();
        let scope = root_scope(&model);
        for literal in [
            json!("x"),
            json!(2.5),
            json!(true),
            json!(null),
            json!({"a": 1}),
        ] {
            assert_eq!(resolve(&literal, &scope), Ok(literal.clone()), "{literal}");
        }
    }

    #[test]
    fn scenario_a_binding_to_an_absolute_path_reads_the_model() {
        let model = model();
        let scope = root_scope(&model);
        assert_eq!(
            resolve(&json!({"@path": "/title"}), &scope),
            Ok(json!("Hi"))
        );
        assert_eq!(
            resolve(&json!({"@path": "/guests/0/name"}), &scope),
            Ok(json!("Ada"))
        );
        assert_eq!(
            resolve(&json!({"@path": "/"}), &scope),
            Ok(model.value().clone())
        );
        assert_eq!(
            resolve_string(&json!({"@path": "/title"}), &scope),
            Ok("Hi".to_string())
        );
    }

    #[test]
    fn scenario_a_relative_path_in_a_list_item_reads_that_item() {
        let model = model();
        let scope = item_scope(&model, 1);
        assert_eq!(
            resolve(&json!({"@path": "name"}), &scope),
            Ok(json!("Grace"))
        );
        assert_eq!(
            resolve(&json!({"@path": ""}), &scope),
            Ok(json!({"name": "Grace"}))
        );
        assert_eq!(
            resolve(&json!({"@path": "/title"}), &scope),
            Ok(json!("Hi")),
            "absolute paths ignore the item"
        );
        assert_eq!(
            error_code(&json!({"@path": "name"}), &root_scope(&model)),
            ErrorCode::ExpressionError,
            "a relative path outside a template is an error"
        );
    }

    #[test]
    fn scenario_a_missing_path_is_null_not_an_error() {
        let model = model();
        let scope = root_scope(&model);
        assert_eq!(
            resolve(&json!({"@path": "/missing"}), &scope),
            Ok(Value::Null)
        );
        assert_eq!(
            resolve(&json!({"@path": "/guests/9"}), &scope),
            Ok(Value::Null)
        );
        assert_eq!(
            resolve(&json!({"@path": "/nothing"}), &scope),
            Ok(Value::Null)
        );
        assert_eq!(
            resolve(&json!({"@path": "missing"}), &item_scope(&model, 0)),
            Ok(Value::Null),
            "a missing relative path"
        );
    }

    #[test]
    fn scenario_index_gives_the_template_position() {
        let model = model();
        assert_eq!(
            resolve(&json!({"@path": "@index"}), &item_scope(&model, 1)),
            Ok(json!(1))
        );
        assert_eq!(
            resolve(&json!({"@call": "@index"}), &item_scope(&model, 1)),
            Ok(json!(1))
        );
        assert_eq!(
            resolve(
                &json!({"@call": "@index", "args": {"offset": 1}}),
                &item_scope(&model, 0)
            ),
            Ok(json!(1))
        );
        assert_eq!(
            resolve(&json!({"@path": "@index"}), &root_scope(&model)),
            Ok(Value::Null),
            "outside a template there is no index"
        );
        assert_eq!(
            error_code(
                &json!({"@call": "@index", "args": {"offset": "1"}}),
                &item_scope(&model, 0)
            ),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn scenario_an_unknown_function_is_an_expression_error() {
        let model = model();
        let scope = root_scope(&model);
        assert_eq!(
            error_code(&json!({"@call": "nope"}), &scope),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            error_code(&json!({"@call": "nope", "args": {"value": 1}}), &scope),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn malformed_bindings_are_expression_errors() {
        let model = model();
        let scope = root_scope(&model);
        assert_eq!(
            error_code(&json!({"@call": "nope", "args": [1]}), &scope),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            error_code(&json!({"@call": 5}), &scope),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            error_code(&json!({"@path": 1}), &scope),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn strings_convert_scalars_and_reject_containers() {
        let model = model();
        let scope = root_scope(&model);
        assert_eq!(resolve_string(&json!("a"), &scope), Ok("a".to_string()));
        assert_eq!(resolve_string(&json!(4), &scope), Ok("4".to_string()));
        assert_eq!(resolve_string(&json!(2.5), &scope), Ok("2.5".to_string()));
        assert_eq!(resolve_string(&json!(true), &scope), Ok("true".to_string()));
        assert_eq!(
            resolve_string(&json!({"@path": "/nothing"}), &scope),
            Ok(String::new())
        );
        assert_eq!(
            resolve_string(&json!({"@path": "/guests"}), &scope)
                .expect_err("list")
                .code,
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn numbers_and_booleans_require_their_type() {
        let model = model();
        let scope = root_scope(&model);
        assert_eq!(resolve_number(&json!({"@path": "/count"}), &scope), Ok(3.0));
        assert_eq!(resolve_number(&json!(2.5), &scope), Ok(2.5));
        assert_eq!(
            resolve_number(&json!("3"), &scope).expect_err("text").code,
            ErrorCode::ExpressionError
        );
        assert_eq!(
            resolve_number(&json!({"@path": "/missing"}), &scope)
                .expect_err("null")
                .code,
            ErrorCode::ExpressionError
        );
        assert_eq!(resolve_bool(&json!({"@path": "/flag"}), &scope), Ok(false));
        assert_eq!(resolve_bool(&json!(true), &scope), Ok(true));
        assert_eq!(
            resolve_bool(&json!(1), &scope).expect_err("number").code,
            ErrorCode::ExpressionError
        );
    }
}
