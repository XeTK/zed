//! Conversions the operators and built-ins share (spec section 3.1). The spec
//! requires ECMA-262 ToNumber, IsLooselyEqual and Number::toString.

use crate::value::Value;

/// `toNumber`: a string that does not parse is 0, so NaN never appears.
pub fn to_number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => *number,
        Value::Bool(true) => 1.0,
        Value::String(text) => {
            let number = string_to_number(text);
            if number.is_nan() { 0.0 } else { number }
        }
        _ => 0.0,
    }
}

/// ECMA-262 StringToNumber: NaN when the text is not a StringNumericLiteral.
pub fn string_to_number(text: &str) -> f64 {
    let text = text.trim_matches(is_javascript_whitespace);
    if text.is_empty() {
        return 0.0;
    }
    let prefix = text.get(..2).map(str::to_ascii_lowercase);
    let radix = match prefix.as_deref() {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => 10,
    };
    if radix != 10 {
        let digits = &text[2..];
        if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(radix)) {
            return f64::NAN;
        }
        return match u128::from_str_radix(digits, radix) {
            Ok(number) => number as f64,
            Err(_) => digits.chars().fold(0.0, |total, digit| {
                total * f64::from(radix) + f64::from(digit.to_digit(radix).unwrap_or(0))
            }),
        };
    }
    match text {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // Rust's float grammar matches StrDecimalLiteral once words like "inf" and
    // "nan", which Rust accepts and JavaScript does not, are ruled out.
    if !text
        .chars()
        .all(|character| matches!(character, '0'..='9' | '.' | 'e' | 'E' | '+' | '-'))
    {
        return f64::NAN;
    }
    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// StrWhiteSpaceChar: Unicode White_Space differs from it only in U+0085 and U+FEFF.
fn is_javascript_whitespace(character: char) -> bool {
    character == '\u{FEFF}' || (character.is_whitespace() && character != '\u{85}')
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
///
/// JavaScript compares two arrays or objects by identity. Our values have none,
/// so two compound values are equal when they are structurally equal. That
/// agrees with JavaScript whenever both sides come from the same reference, and
/// differs only for two separately written equal literals (`[1] == [1]`), which
/// lang-core (`left == right`) calls unequal.
pub fn loosely_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => left == right,
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Number(number), Value::String(text))
        | (Value::String(text), Value::Number(number)) => *number == string_to_number(text),
        (Value::Bool(boolean), other) | (other, Value::Bool(boolean)) => {
            loosely_equal(&Value::Number(f64::from(u8::from(*boolean))), other)
        }
        (primitive @ (Value::Number(_) | Value::String(_)), compound)
        | (compound, primitive @ (Value::Number(_) | Value::String(_))) => {
            // ToPrimitive of an array or object is its String() form.
            loosely_equal(primitive, &Value::String(to_display_string(compound)))
        }
        _ => left == right,
    }
}

/// The string form used by `+` and by text rendering: JavaScript `String()`,
/// except that null is `""`. Arrays join their elements with commas, and other
/// compound values print `[object Object]`, as lang-core's `String(value)` does.
pub fn to_display_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(boolean) => boolean.to_string(),
        Value::Number(number) => number_to_string(*number),
        Value::String(text) => text.clone(),
        Value::Array(elements) => elements
            .iter()
            .map(to_display_string)
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) | Value::Component(_) | Value::Action(_) | Value::Binding(_) => {
            "[object Object]".to_string()
        }
    }
}

/// ECMA-262 Number::toString with radix 10.
pub fn number_to_string(number: f64) -> String {
    if number.is_nan() {
        return "NaN".to_string();
    }
    if number == 0.0 {
        return "0".to_string();
    }
    if number < 0.0 {
        return format!("-{}", number_to_string(-number));
    }
    if number.is_infinite() {
        return "Infinity".to_string();
    }
    // `{:e}` gives the shortest round-trip digits, as `1.2345e3`.
    let scientific = format!("{number:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits = mantissa.replace('.', "");
    let digit_count = digits.len() as i32;
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    if digit_count <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - digit_count) as usize))
    } else if 0 < point && point <= 21 {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{whole}.{fraction}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let sign = if point >= 1 { '+' } else { '-' };
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        format!("{first}{rest}e{sign}{}", (point - 1).abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(text: &str) -> Value {
        Value::String(text.into())
    }

    #[test]
    fn strings_parse_like_ecmascript_string_to_number() {
        for (text, expected) in [
            ("12", 12.0),
            ("  12\n", 12.0),
            ("\u{FEFF}\u{A0}7", 7.0),
            ("", 0.0),
            ("   ", 0.0),
            ("0x1F", 31.0),
            ("0X1f", 31.0),
            ("0o17", 15.0),
            ("0b101", 5.0),
            ("Infinity", f64::INFINITY),
            ("+Infinity", f64::INFINITY),
            ("-Infinity", f64::NEG_INFINITY),
            ("-1.5e3", -1500.0),
            (".5", 0.5),
            ("5.", 5.0),
            ("1.e2", 100.0),
            ("+.5", 0.5),
            ("00012", 12.0),
            ("1e1000", f64::INFINITY),
        ] {
            assert_eq!(string_to_number(text), expected, "{text:?}");
        }
        for text in [
            "abc", "inf", "infinity", "NaN", "0x", "-0x10", "0x+1", "0b2", ".", "1e", "e5",
            "1_000", "1 2", "\u{85}1",
        ] {
            assert!(string_to_number(text).is_nan(), "{text:?}");
        }
        // Wider than u128.
        assert_eq!(
            string_to_number(&format!("0x1{}", "0".repeat(40))),
            f64::powi(2.0, 160)
        );
    }

    #[test]
    fn to_number_turns_nan_into_zero() {
        assert_eq!(to_number(&string("abc")), 0.0);
        assert_eq!(to_number(&string("0x10")), 16.0);
        assert_eq!(to_number(&Value::Bool(true)), 1.0);
        assert_eq!(to_number(&Value::Bool(false)), 0.0);
        assert_eq!(to_number(&Value::Null), 0.0);
        assert_eq!(to_number(&Value::Array(vec![Value::Number(5.0)])), 0.0);
    }

    #[test]
    fn loose_equality_follows_is_loosely_equal() {
        let array = |values: Vec<Value>| Value::Array(values);
        let equal = [
            (Value::Number(5.0), string("5")),
            (string(""), Value::Number(0.0)),
            (string(" 0x10 "), Value::Number(16.0)),
            (Value::Null, Value::Null),
            (Value::Bool(true), Value::Number(1.0)),
            (Value::Bool(true), string("1")),
            (Value::Bool(false), string("")),
            (array(vec![]), Value::Number(0.0)),
            (array(vec![]), string("")),
            (array(vec![Value::Number(1.0)]), Value::Bool(true)),
            (array(vec![Value::Number(1.0), Value::Null]), string("1,")),
            (
                array(vec![Value::Number(1.0)]),
                array(vec![Value::Number(1.0)]),
            ),
            (Value::Number(0.0), Value::Number(-0.0)),
        ];
        for (left, right) in equal {
            assert!(loosely_equal(&left, &right), "{left:?} == {right:?}");
            assert!(loosely_equal(&right, &left), "{right:?} == {left:?}");
        }
        let unequal = [
            (Value::Null, Value::Number(0.0)),
            (Value::Null, string("")),
            (Value::Null, Value::Bool(false)),
            (Value::Number(0.0), string("abc")),
            (Value::Number(f64::NAN), Value::Number(f64::NAN)),
            (Value::Bool(true), string("true")),
            (array(vec![]), Value::Null),
            (Value::Object(Default::default()), string("")),
            (array(vec![Value::Number(1.0)]), array(vec![string("1")])),
        ];
        for (left, right) in unequal {
            assert!(!loosely_equal(&left, &right), "{left:?} != {right:?}");
            assert!(!loosely_equal(&right, &left), "{right:?} != {left:?}");
        }
        assert!(loosely_equal(
            &Value::Object(Default::default()),
            &string("[object Object]")
        ));
    }

    #[test]
    fn numbers_print_like_number_to_string() {
        for (number, expected) in [
            (0.0, "0"),
            (-0.0, "0"),
            (2.0, "2"),
            (-3.0, "-3"),
            (0.1 + 0.2, "0.30000000000000004"),
            (123.456, "123.456"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (123e30, "1.23e+32"),
            (0.000001, "0.000001"),
            (0.0000015, "0.0000015"),
            (1e-7, "1e-7"),
            (-1.25e-7, "-1.25e-7"),
            (f64::MAX, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
            (f64::NAN, "NaN"),
        ] {
            assert_eq!(number_to_string(number), expected, "{number:?}");
        }
    }

    #[test]
    fn compound_values_print_like_javascript_string() {
        let nested = Value::Array(vec![
            Value::Number(1.0),
            Value::Null,
            Value::Array(vec![string("a"), Value::Bool(true)]),
        ]);
        assert_eq!(to_display_string(&nested), "1,,a,true");
        assert_eq!(to_display_string(&Value::Array(Vec::new())), "");
        assert_eq!(
            to_display_string(&Value::Object(Default::default())),
            "[object Object]"
        );
        assert_eq!(to_display_string(&Value::Null), "");
    }

    #[test]
    fn truthiness_follows_to_boolean() {
        assert!(!is_truthy(&string("")));
        assert!(is_truthy(&string("0")));
        assert!(!is_truthy(&Value::Number(0.0)));
        assert!(!is_truthy(&Value::Number(f64::NAN)));
        assert!(is_truthy(&Value::Array(Vec::new())));
        assert!(!is_truthy(&Value::Null));
    }

    // Mirrors evaluation/005-op-coerce-values: the operators are the
    // evaluator's (#269), the conversions under them are these.
    #[test]
    fn fixture_005_op_coerce_values() {
        assert_eq!(to_number(&string("5")) * 2.0, 10.0);
        assert_eq!(to_number(&string("abc")) * 2.0, 0.0);
        assert_eq!(to_number(&Value::Bool(true)) + 1.0, 2.0);
        assert_eq!(to_number(&Value::Null) + 1.0, 1.0);
        assert_eq!(format!("a{}", to_display_string(&Value::Null)), "a");
        assert!(loosely_equal(&Value::Number(5.0), &string("5")));
        assert!(loosely_equal(&string(""), &Value::Number(0.0)));
        assert!(!loosely_equal(&Value::Null, &Value::Number(0.0)));
        assert_eq!(format!("a{}", to_display_string(&Value::Number(1.0))), "a1");
        assert_eq!(
            format!("{}x", to_display_string(&Value::Number(1.0 + 2.0))),
            "3x"
        );
        assert!(!is_truthy(&Value::Number(0.0)));
        assert_eq!(-to_number(&string("3")), -3.0);
        assert!(to_number(&Value::Number(3.0)) >= to_number(&string("3")));
    }
}
