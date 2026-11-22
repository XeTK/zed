//! Functions a binding calls with `{"@call": name, "args": {...}}`.
//!
//! Arguments arrive already resolved. Argument shapes follow the official v1 basic
//! catalog, <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>.
//! Behaviour follows the implementation guide, section "2. Renderer-Side Functions",
//! <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>.

use serde_json::{Map, Value};

use crate::binding::{Scope, expression_error, kind};
use crate::error::ProtocolError;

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
}
