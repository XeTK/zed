//! Conversions the operators and built-ins share (spec section 3.1). The spec
//! requires ECMA-262 ToNumber, IsLooselyEqual and Number::toString.

use crate::value::Value;

/// `toNumber`: a string that does not parse is 0, so NaN never appears.
pub fn to_number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => *number,
        Value::Bool(true) => 1.0,
        // shortcut: Rust's float parser, not ECMA-262 StringToNumber (hex, "Infinity", blank strings); #268 replaces it.
        Value::String(text) => text.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// JavaScript ToBoolean.
pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => *number != 0.0 && !number.is_nan(),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// IsLooselyEqual (`==`).
pub fn loosely_equal(left: &Value, right: &Value) -> bool {
    // shortcut: strict equality plus number/string; #268 implements IsLooselyEqual.
    match (left, right) {
        (Value::Number(_), Value::String(_)) | (Value::String(_), Value::Number(_)) => {
            to_number(left) == to_number(right)
        }
        _ => left == right,
    }
}

/// The string form used by `+` and by text rendering. Null is `""`.
pub fn to_display_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(boolean) => boolean.to_string(),
        // shortcut: Rust formatting, not Number::toString (exponents, -0); #268 replaces it.
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_strings_and_booleans_coerce_like_javascript() {
        assert_eq!(to_number(&Value::String("12".into())), 12.0);
        assert_eq!(to_number(&Value::String("abc".into())), 0.0);
        assert_eq!(to_number(&Value::Bool(true)), 1.0);
        assert!(loosely_equal(
            &Value::Number(5.0),
            &Value::String("5".into())
        ));
        assert!(!is_truthy(&Value::String(String::new())));
        assert!(is_truthy(&Value::Array(Vec::new())));
        assert_eq!(to_display_string(&Value::Null), "");
    }
}
