//! Functions a binding calls with `{"@call": name, "args": {...}}`.
//!
//! Arguments arrive already resolved. Argument shapes follow the official v1 basic
//! catalog, <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>.
//! Behaviour follows the implementation guide, section "2. Renderer-Side Functions",
//! <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>.

use std::iter::Peekable;
use std::str::Chars;

use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};

use crate::binding::{Scope, expression_error, kind, text_of};
use crate::error::ProtocolError;
use crate::formatting;

const REGEX_SIZE_LIMIT: usize = 1 << 20;
/// Limits of the A2UI regex dialect, from the guide's `regex` section.
const MAX_PATTERN_CHARS: usize = 256;
const MAX_VALUE_CHARS: usize = 4096;
/// `.` in the dialect excludes U+000A, U+000D, U+2028 and U+2029.
const DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

/// Calls `name` with resolved `args`. An unknown name is an `EXPRESSION_ERROR`.
pub fn call_function(
    name: &str,
    args: &Map<String, Value>,
    scope: &Scope,
) -> Result<Value, ProtocolError> {
    match name {
        "and" => all_of(args),
        "or" => any_of(args),
        "not" => not(args),
        "formatString" => formatting::format_string(args, scope),
        "formatNumber" => formatting::format_number(args),
        "formatCurrency" => formatting::format_currency(args),
        "formatDate" => formatting::format_date(args),
        "pluralize" => formatting::pluralize(args),
        "openUrl" => formatting::open_url(),
        "required" => required(args),
        "regex" => regex_matches(args),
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

/// `regex(value: DynamicString, pattern: string)` returns `validationResult`. Search
/// semantics, like `RegExp.prototype.test`: the pattern may match anywhere in the value.
/// `^` and `$` anchor only at the value's ends. A value over 4096 code points is invalid
/// without matching. The pattern is validated first.
fn regex_matches(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let text = text_of(argument(args, "value")?)?;
    let Value::String(pattern) = argument(args, "pattern")? else {
        return Err(expression_error("`pattern` must be text"));
    };
    let regex = dialect_regex(pattern)?;
    if text.chars().count() > MAX_VALUE_CHARS {
        return Ok(validation(false));
    }
    Ok(validation(regex.is_match(&text)))
}

/// Compiles an A2UI dialect pattern with Rust's `regex`. The dialect is ECMAScript-like,
/// so the pattern is rewritten first: `.`, `\d`, `\w` and `\b` are ASCII-only or
/// line-terminator-free as the dialect requires. Patterns the dialect forbids are
/// rejected, as are lookbehind, named groups, backreferences, inline flags, `\p{}`,
/// `\P{}`, `\cX` and legacy octal escapes. Rust's regex is linear-time, so the guide's
/// backtracking rules (2 to 4) are not checked.
fn dialect_regex(pattern: &str) -> Result<Regex, ProtocolError> {
    if pattern.chars().count() > MAX_PATTERN_CHARS {
        return Err(expression_error(format!(
            "pattern is longer than {MAX_PATTERN_CHARS} code points"
        )));
    }
    compile(&translate(pattern)?)
}

fn translate(pattern: &str) -> Result<String, ProtocolError> {
    let mut output = String::with_capacity(pattern.len());
    let mut characters = pattern.chars().peekable();
    let mut in_class = false;
    while let Some(character) = characters.next() {
        match character {
            '\\' => {
                let Some(escaped) = characters.next() else {
                    return Err(expression_error("pattern ends with a backslash"));
                };
                output.push_str(&escape(escaped, in_class, &mut characters)?);
            }
            '[' if in_class => output.push_str(r"\["),
            '[' => {
                in_class = true;
                output.push('[');
            }
            ']' => {
                in_class = false;
                output.push(']');
            }
            '.' if !in_class => output.push_str(DOT),
            '(' if !in_class && characters.peek() == Some(&'?') => {
                characters.next();
                match characters.next() {
                    Some(group @ (':' | '=' | '!')) => {
                        output.push_str("(?");
                        output.push(group);
                    }
                    Some('<') if matches!(characters.peek(), Some('=' | '!')) => {
                        return Err(expression_error("lookbehind is not allowed"));
                    }
                    _ => {
                        return Err(expression_error(
                            "named groups and inline flags are not allowed",
                        ));
                    }
                }
            }
            other => output.push(other),
        }
    }
    Ok(output)
}

fn escape(
    escaped: char,
    in_class: bool,
    characters: &mut Peekable<Chars<'_>>,
) -> Result<String, ProtocolError> {
    Ok(match escaped {
        'p' | 'P' => {
            return Err(expression_error(
                "Unicode property escapes (\\p{...}) are not allowed",
            ));
        }
        'c' => return Err(expression_error("control escapes (\\cX) are not allowed")),
        'k' => return Err(expression_error("backreferences are not allowed")),
        '1'..='9' => return Err(expression_error("backreferences are not allowed")),
        '0' if characters.peek().is_some_and(|next| next.is_ascii_digit()) => {
            return Err(expression_error("legacy octal escapes are not allowed"));
        }
        '0' => r"\x00".to_string(),
        'd' if in_class => "0-9".to_string(),
        'd' => r"(?-u:\d)".to_string(),
        'w' if in_class => "0-9A-Za-z_".to_string(),
        'w' => r"(?-u:\w)".to_string(),
        'b' if in_class => r"\x08".to_string(),
        'b' => r"(?-u:\b)".to_string(),
        'D' if !in_class => "[^0-9]".to_string(),
        'W' if !in_class => "[^0-9A-Za-z_]".to_string(),
        'B' if !in_class => r"(?-u:\B)".to_string(),
        'u' if characters.peek() == Some(&'{') => {
            characters.next();
            let mut hex = String::new();
            loop {
                match characters.next() {
                    Some('}') => break,
                    Some(digit) if digit.is_ascii_hexdigit() => hex.push(digit),
                    _ => return Err(expression_error("invalid \\u{...} escape")),
                }
            }
            format!(r"\x{{{hex}}}")
        }
        other => format!(r"\{other}"),
    })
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
    fn regex_searches_anywhere_in_the_value() {
        let pattern = "[a-z]+[0-9]+";
        assert_eq!(
            call("regex", json!({"value": "ab12", "pattern": pattern})),
            valid(true)
        );
        assert_eq!(
            call("regex", json!({"value": "ab12!", "pattern": pattern})),
            valid(true),
            "a partial match is a match"
        );
        assert_eq!(
            call("regex", json!({"value": "xyz", "pattern": pattern})),
            valid(false)
        );
        assert_eq!(
            call("regex", json!({"value": 42, "pattern": "[0-9]+"})),
            valid(true)
        );
    }

    #[test]
    fn regex_anchors_only_at_the_ends_of_the_value() {
        assert_eq!(
            call("regex", json!({"value": "xab", "pattern": "^ab"})),
            valid(false)
        );
        assert_eq!(
            call("regex", json!({"value": "abx", "pattern": "ab$"})),
            valid(false)
        );
        assert_eq!(
            call("regex", json!({"value": "ab", "pattern": "^ab$"})),
            valid(true)
        );
        assert_eq!(
            call("regex", json!({"value": "a\n", "pattern": "a$"})),
            valid(false),
            "$ does not match before a trailing newline"
        );
    }

    #[test]
    fn regex_dot_excludes_line_terminators() {
        for separator in ["\n", "\r", "\u{2028}", "\u{2029}"] {
            let value = format!("a{separator}b");
            assert_eq!(
                call("regex", json!({"value": value, "pattern": "a.b"})),
                valid(false),
                "{separator:?}"
            );
        }
        assert_eq!(
            call("regex", json!({"value": "axb", "pattern": "a.b"})),
            valid(true)
        );
    }

    #[test]
    fn regex_digits_word_and_boundaries_are_ascii_only() {
        assert_eq!(
            call("regex", json!({"value": "3", "pattern": "\\d"})),
            valid(true)
        );
        assert_eq!(
            call("regex", json!({"value": "\u{0663}", "pattern": "\\d"})),
            valid(false)
        );
        assert_eq!(
            call("regex", json!({"value": "\u{e9}", "pattern": "\\w"})),
            valid(false)
        );
        assert_eq!(
            call("regex", json!({"value": "a_1", "pattern": "^\\w+$"})),
            valid(true)
        );
        assert_eq!(
            call("regex", json!({"value": "cat", "pattern": "\\bcat\\b"})),
            valid(true)
        );
        assert_eq!(
            call("regex", json!({"value": "cats", "pattern": "\\bcat\\b"})),
            valid(false)
        );
        assert_eq!(
            call("regex", json!({"value": "[1]", "pattern": "[\\d]"})),
            valid(true),
            "class digits"
        );
        assert_eq!(
            call("regex", json!({"value": "\u{0663}", "pattern": "^\\D$"})),
            valid(true),
            "a non-ASCII digit is not a digit"
        );
        assert_eq!(
            call("regex", json!({"value": "\u{e9}", "pattern": "^\\W$"})),
            valid(true),
            "a non-ASCII letter is not a word character"
        );
        assert_eq!(
            call("regex", json!({"value": "7", "pattern": "\\D|\\W"})),
            valid(false)
        );
    }

    #[test]
    fn regex_rejects_forbidden_dialect_features() {
        let patterns = [
            "\\p{L}",
            "\\P{L}",
            "(?<=a)b",
            "(?<!a)b",
            "(?<name>a)",
            "(?i)a",
            "(a)\\1",
            "(?<n>a)\\k<n>",
            "\\cA",
            "\\01",
            "(",
            "a\\",
        ];
        for pattern in patterns {
            assert_eq!(
                code("regex", json!({"value": "a", "pattern": pattern})),
                ErrorCode::ExpressionError,
                "{pattern}"
            );
        }
        assert_eq!(
            code("regex", json!({"value": "x", "pattern": 1})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn regex_patterns_over_256_code_points_are_rejected() {
        assert_eq!(
            call(
                "regex",
                json!({"value": "a".repeat(256), "pattern": "a".repeat(256)})
            ),
            valid(true)
        );
        let too_long = "a".repeat(257);
        assert_eq!(
            code("regex", json!({"value": "a", "pattern": too_long})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn regex_values_over_4096_code_points_are_invalid_without_matching() {
        let at_limit = "a".repeat(4096);
        assert_eq!(
            call("regex", json!({"value": at_limit, "pattern": "a"})),
            valid(true)
        );
        let over_limit = "a".repeat(4097);
        assert_eq!(
            call("regex", json!({"value": over_limit, "pattern": "a"})),
            valid(false)
        );
    }

    #[test]
    fn regex_patterns_over_the_size_limit_are_errors() {
        assert_eq!(
            code(
                "regex",
                json!({"value": "x", "pattern": "(?:a{1000}){1000}"})
            ),
            ErrorCode::ExpressionError
        );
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
            call("regex", json!({"value": "ab", "pattern": "[a-z]{2}"})),
            valid(true)
        );
        assert_eq!(
            call("length", json!({"value": "abc", "max": 2})),
            valid(false)
        );
    }
}
