//! Functions a binding calls with `{"@call": name, "args": {...}}`.
//!
//! Arguments arrive already resolved. Argument shapes follow the official v1 basic
//! catalog, <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>.
//! Behaviour follows the implementation guide, section "2. Renderer-Side Functions",
//! <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>.

use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};

use crate::binding::{Scope, expression_error, kind, text_of};
use crate::error::ProtocolError;

const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// Calls `name` with resolved `args`. An unknown name is an `EXPRESSION_ERROR`.
pub fn call_function(
    name: &str,
    args: &Map<String, Value>,
    _scope: &Scope,
) -> Result<Value, ProtocolError> {
    match name {
        "and" => all_of(args),
        "or" => any_of(args),
        "not" => not(args),
        "required" => required(args),
        "length" => length_in_range(args),
        "numeric" => numeric(args),
        "email" => email(args),
        unknown => Err(expression_error(format!("unknown function {unknown:?}"))),
    }
}

pub(crate) fn argument<'a>(
    args: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a Value, ProtocolError> {
    args.get(name)
        .ok_or_else(|| expression_error(format!("missing argument `{name}`")))
}

/// The v1 `validationResult`. The v0.9 bare boolean is not produced.
fn validation(valid: bool) -> Value {
    json!({ "valid": valid })
}

fn boolean(value: &Value) -> Result<bool, ProtocolError> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        other => Err(expression_error(format!(
            "expected true or false, found {}",
            kind(other)
        ))),
    }
}

fn booleans(args: &Map<String, Value>) -> Result<Vec<bool>, ProtocolError> {
    match argument(args, "values")? {
        Value::Array(values) => values.iter().map(boolean).collect(),
        other => Err(expression_error(format!(
            "`values` must be a list, found {}",
            kind(other)
        ))),
    }
}

/// `and(values: DynamicBoolean[])` returns a boolean. True when every value is true, and
/// an empty list is true. The schema asks for at least two values; that is not enforced.
fn all_of(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    Ok(Value::Bool(booleans(args)?.into_iter().all(|flag| flag)))
}

/// `or(values: DynamicBoolean[])` returns a boolean. True when any value is true, and an
/// empty list is false.
fn any_of(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    Ok(Value::Bool(booleans(args)?.into_iter().any(|flag| flag)))
}

/// `not(value: DynamicBoolean)` returns a boolean.
fn not(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    Ok(Value::Bool(!boolean(argument(args, "value")?)?))
}

/// `required(value)` returns `validationResult`. Invalid for `null`, `""` and `[]`; every
/// other value, including `{}`, is present.
fn required(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let present = match argument(args, "value")? {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Bool(_) | Value::Number(_) | Value::Object(_) => true,
    };
    Ok(validation(present))
}

/// `length(value: DynamicString, min?: integer, max?: integer)` returns `validationResult`.
/// Counts characters. At least one of `min` and `max` is required (schema `anyOf`).
fn length_in_range(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let text = text_of(argument(args, "value")?)?;
    let min = count_bound(args, "min")?;
    let max = count_bound(args, "max")?;
    if min.is_none() && max.is_none() {
        return Err(expression_error("`length` needs `min` or `max`"));
    }
    let length = text.chars().count();
    Ok(validation(
        min.is_none_or(|min| length >= min) && max.is_none_or(|max| length <= max),
    ))
}

fn count_bound(args: &Map<String, Value>, name: &str) -> Result<Option<usize>, ProtocolError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|count| usize::try_from(count).ok())
            .map(Some)
            .ok_or_else(|| expression_error(format!("`{name}` must be a whole number"))),
        Some(other) => Err(expression_error(format!(
            "`{name}` must be a number, found {}",
            kind(other)
        ))),
    }
}

fn number_bound(args: &Map<String, Value>, name: &str) -> Result<Option<f64>, ProtocolError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_f64()
            .map(Some)
            .ok_or_else(|| expression_error(format!("`{name}` is out of range"))),
        Some(other) => Err(expression_error(format!(
            "`{name}` must be a number, found {}",
            kind(other)
        ))),
    }
}

/// `numeric(value: DynamicNumber, min?: number, max?: number)` returns `validationResult`.
/// The value is parsed as a number (text is parsed too); a value that does not parse is
/// invalid, not an error. Bounds are inclusive. At least one bound is required.
fn numeric(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let min = number_bound(args, "min")?;
    let max = number_bound(args, "max")?;
    if min.is_none() && max.is_none() {
        return Err(expression_error("`numeric` needs `min` or `max`"));
    }
    let number = match argument(args, "value")? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    let valid = number
        .filter(|number| number.is_finite())
        .is_some_and(|number| {
            min.is_none_or(|min| number >= min) && max.is_none_or(|max| number <= max)
        });
    Ok(validation(valid))
}

/// `email(value: DynamicString)` returns `validationResult`. Uses the guide's shape check,
/// `^[^\s@]+@[^\s@]+\.[^\s@]+$`.
fn email(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let text = text_of(argument(args, "value")?)?;
    let pattern = compile(r"^[^\s@]+@[^\s@]+\.[^\s@]+$")?;
    Ok(validation(pattern.is_match(&text)))
}

fn compile(pattern: &str) -> Result<Regex, ProtocolError> {
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|error| expression_error(format!("invalid pattern: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_model::DataModel;
    use crate::error::ErrorCode;
    use serde_json::json;

    fn call(name: &str, args: Value) -> Result<Value, ProtocolError> {
        let model = DataModel::default();
        let scope = Scope {
            model: &model,
            base_path: None,
            index: None,
        };
        let Value::Object(args) = args else {
            panic!("test args must be an object");
        };
        call_function(name, &args, &scope)
    }

    fn code(name: &str, args: Value) -> ErrorCode {
        call(name, args).expect_err("error").code
    }

    fn valid(flag: bool) -> Result<Value, ProtocolError> {
        Ok(json!({ "valid": flag }))
    }

    #[test]
    fn and_is_true_only_when_every_value_is_true() {
        assert_eq!(
            call("and", json!({"values": [true, true]})),
            Ok(json!(true))
        );
        assert_eq!(
            call("and", json!({"values": [true, false]})),
            Ok(json!(false))
        );
        assert_eq!(call("and", json!({"values": []})), Ok(json!(true)));
        assert_eq!(
            code("and", json!({"values": [true, "yes"]})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("and", json!({"values": true})),
            ErrorCode::ExpressionError
        );
        assert_eq!(code("and", json!({})), ErrorCode::ExpressionError);
    }

    #[test]
    fn or_is_true_when_any_value_is_true() {
        assert_eq!(
            call("or", json!({"values": [false, true]})),
            Ok(json!(true))
        );
        assert_eq!(
            call("or", json!({"values": [false, false]})),
            Ok(json!(false))
        );
        assert_eq!(call("or", json!({"values": []})), Ok(json!(false)));
        assert_eq!(
            code("or", json!({"values": [null]})),
            ErrorCode::ExpressionError
        );
        assert_eq!(code("or", json!({})), ErrorCode::ExpressionError);
    }

    #[test]
    fn not_negates_a_boolean() {
        assert_eq!(call("not", json!({"value": true})), Ok(json!(false)));
        assert_eq!(call("not", json!({"value": false})), Ok(json!(true)));
        assert_eq!(code("not", json!({"value": 0})), ErrorCode::ExpressionError);
        assert_eq!(code("not", json!({})), ErrorCode::ExpressionError);
    }

    #[test]
    fn required_rejects_null_and_empty_values() {
        assert_eq!(call("required", json!({"value": "x"})), valid(true));
        assert_eq!(call("required", json!({"value": 0})), valid(true));
        assert_eq!(call("required", json!({"value": false})), valid(true));
        assert_eq!(call("required", json!({"value": {}})), valid(true));
        assert_eq!(call("required", json!({"value": null})), valid(false));
        assert_eq!(call("required", json!({"value": ""})), valid(false));
        assert_eq!(call("required", json!({"value": []})), valid(false));
        assert_eq!(code("required", json!({})), ErrorCode::ExpressionError);
    }

    #[test]
    fn length_counts_characters_within_bounds() {
        assert_eq!(
            call("length", json!({"value": "héllo", "min": 1, "max": 5})),
            valid(true)
        );
        assert_eq!(call("length", json!({"value": "", "min": 1})), valid(false));
        assert_eq!(
            call("length", json!({"value": "abc", "max": 2})),
            valid(false)
        );
        assert_eq!(
            call("length", json!({"value": null, "min": 0})),
            valid(true)
        );
    }

    #[test]
    fn length_needs_a_bound_and_whole_number_bounds() {
        assert_eq!(
            code("length", json!({"value": "x"})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("length", json!({"value": "x", "min": "1"})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("length", json!({"value": "x", "min": 1.5})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("length", json!({"value": "x", "min": -1})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("length", json!({"value": {"a": 1}, "min": 1})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn numeric_checks_inclusive_bounds() {
        assert_eq!(
            call("numeric", json!({"value": 2.5, "min": 2.5})),
            valid(true)
        );
        assert_eq!(call("numeric", json!({"value": 3, "max": 2})), valid(false));
        assert_eq!(
            call("numeric", json!({"value": " 42 ", "min": 40, "max": 50})),
            valid(true)
        );
        assert_eq!(
            call("numeric", json!({"value": "1e3", "max": 500})),
            valid(false)
        );
    }

    #[test]
    fn numeric_unparseable_values_are_invalid_not_errors() {
        for value in [
            json!("abc"),
            json!("NaN"),
            json!("4x"),
            json!(null),
            json!(true),
        ] {
            assert_eq!(
                call("numeric", json!({"value": value, "min": 0})),
                valid(false),
                "{value}"
            );
        }
    }

    #[test]
    fn numeric_needs_a_bound_and_numeric_bounds() {
        assert_eq!(
            code("numeric", json!({"value": 1})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("numeric", json!({"value": 1, "min": "0"})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn email_checks_the_shape_of_an_address() {
        assert_eq!(
            call("email", json!({"value": "ada@example.com"})),
            valid(true)
        );
        assert_eq!(call("email", json!({"value": "ada@example"})), valid(false));
        assert_eq!(
            call("email", json!({"value": "ada lovelace@example.com"})),
            valid(false)
        );
        assert_eq!(call("email", json!({"value": null})), valid(false));
        assert_eq!(
            code("email", json!({"value": [1]})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn unknown_functions_are_expression_errors() {
        assert_eq!(code("nope", json!({})), ErrorCode::ExpressionError);
    }

    #[test]
    fn scenario_a_nested_call_is_evaluated_inside_out() {
        let model = DataModel::default();
        let scope = Scope {
            model: &model,
            base_path: None,
            index: None,
        };
        let call = json!({
            "@call": "not",
            "args": {"value": {"@call": "not", "args": {"value": true}}}
        });
        assert_eq!(crate::binding::resolve(&call, &scope), Ok(json!(true)));
    }

    #[test]
    fn scenario_logic_functions_combine_booleans() {
        assert_eq!(
            call("and", json!({"values": [true, false]})),
            Ok(json!(false))
        );
        assert_eq!(
            call("or", json!({"values": [true, false]})),
            Ok(json!(true))
        );
        assert_eq!(call("not", json!({"value": false})), Ok(json!(true)));
    }

    #[test]
    fn scenario_validation_functions_return_a_validation_result() {
        assert_eq!(call("required", json!({"value": ""})), valid(false));
        assert_eq!(
            call("email", json!({"value": "ada@example.com"})),
            valid(true)
        );
        assert_eq!(
            call("numeric", json!({"value": "4", "min": 1})),
            valid(true)
        );
        assert_eq!(
            call("length", json!({"value": "abc", "max": 2})),
            valid(false)
        );
    }
}
