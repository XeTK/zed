//! The formatting functions: `formatString`, `formatNumber`, `formatCurrency`,
//! `formatDate`, `pluralize` and `openUrl`.
//!
//! Output is deterministic and reads no locale data: separators are English (`,` and
//! `.`), currency symbols are fixed, and dates use English names.

use std::fmt::Write as _;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};

use crate::binding::{Scope, expression_error, interpolate, kind};
use crate::error::ProtocolError;
use crate::functions::argument;

/// `formatString(value: DynamicString)`. Each `${path}` is replaced with the value at that
/// path, where `null` is empty text. `\${` is a literal `${`. Function calls inside `${...}`
/// are not supported yet. Sources: catalog.json `formatString`
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>) and the
/// implementation guide, section "formatString"
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>).
pub(crate) fn format_string(
    args: &Map<String, Value>,
    scope: &Scope,
) -> Result<Value, ProtocolError> {
    let template = text_argument(args, "value")?;
    interpolate(template, scope).map(Value::String)
}

/// `formatNumber(value: DynamicNumber, decimals?: DynamicNumber, grouping?: DynamicBoolean)`.
/// Rounds to `decimals` places when given, otherwise prints the shortest exact form. `grouping`
/// defaults to true and puts "," between thousands. Sources: catalog.json `formatNumber`
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>) and the
/// implementation guide, section "formatNumber"
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>).
pub(crate) fn format_number(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let number = number_argument(args, "value")?;
    let text = match count_argument(args, "decimals")? {
        Some(places) => format!("{:.*}", places, number),
        None => number.to_string(),
    };
    let grouping = flag_argument(args, "grouping")?.unwrap_or(true);
    Ok(Value::String(if grouping {
        group_thousands(&text)
    } else {
        text
    }))
}

/// `formatCurrency(value: DynamicNumber, currency: DynamicString, decimals?: DynamicNumber,
/// grouping?: DynamicBoolean)`. `currency` is an ISO 4217 code. USD, EUR, GBP and JPY get
/// their symbol; other codes are written before the amount with a space. Decimals default
/// to 2 (0 for JPY) and grouping to true, as for `formatNumber`. Sources: catalog.json
/// `formatCurrency` (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>)
/// and the implementation guide, section "formatCurrency"
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>).
pub(crate) fn format_currency(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let amount = number_argument(args, "value")?;
    let code = text_argument(args, "currency")?;
    if code.len() != 3 || !code.chars().all(|letter| letter.is_ascii_uppercase()) {
        return Err(expression_error(format!(
            "{code:?} is not an ISO 4217 currency code"
        )));
    }
    let (prefix, default_places) = match code {
        "USD" => ("$".to_string(), 2),
        "EUR" => ("€".to_string(), 2),
        "GBP" => ("£".to_string(), 2),
        "JPY" => ("¥".to_string(), 0),
        other => (format!("{other} "), 2),
    };
    let places = count_argument(args, "decimals")?.unwrap_or(default_places);
    let grouping = flag_argument(args, "grouping")?.unwrap_or(true);
    let text = format!("{:.*}", places, amount);
    let sign = if text.starts_with('-') { "-" } else { "" };
    let unsigned = text.trim_start_matches('-');
    let digits = if grouping {
        group_thousands(unsigned)
    } else {
        unsigned.to_string()
    };
    Ok(Value::String(format!("{sign}{prefix}{digits}")))
}

/// `formatDate(value: DynamicValue, format: DynamicString)`. `value` is ISO 8601: a date, or
/// a date and time with or without an offset (the offset is kept as written, not converted).
/// `format` is a Unicode TR35 pattern with these tokens from the catalog: yy, yyyy, MMMM,
/// MMM, MM, M, dd, d, EEEE, EEE, E, HH, H, hh, h, mm, ss and a (AM/PM). Other letters are
/// errors and other characters are copied through, so `%` is literal. Sources: catalog.json
/// `formatDate` (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>)
/// and the implementation guide, section "formatDate"
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>).
pub(crate) fn format_date(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let datetime = parse_iso(text_argument(args, "value")?)?;
    let strftime = strftime_for(text_argument(args, "format")?)?;
    let mut output = String::new();
    write!(output, "{}", datetime.format(&strftime))
        .map_err(|_| expression_error("the date does not fit the format"))?;
    Ok(Value::String(output))
}

/// `pluralize(value: DynamicNumber, zero?, one?, two?, few?, many?, other)`, all text.
/// English rules: `zero` (when given) for 0, `one` for 1, `other` otherwise. A missing `one`
/// falls back to `other`. `two`, `few` and `many` are accepted but never chosen, as English
/// has no such categories. Sources: catalog.json `pluralize`
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>) and the
/// implementation guide, section "pluralize"
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/basic_catalog_implementation_guide.md>).
pub(crate) fn pluralize(args: &Map<String, Value>) -> Result<Value, ProtocolError> {
    let count = number_argument(args, "value")?;
    let other = text_argument(args, "other")?;
    let zero = optional_text_argument(args, "zero")?;
    let one = optional_text_argument(args, "one")?;
    let text = match zero {
        Some(zero) if count == 0.0 => zero,
        _ if count == 1.0 => one.unwrap_or(other),
        _ => other,
    };
    Ok(Value::String(text.to_string()))
}

/// `openUrl(url)`. The catalog marks it `requiresUserActivation`, and the preview does not
/// forward a user gesture yet, so this always fails. Sources: catalog.json `openUrl`
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>).
pub(crate) fn open_url() -> Result<Value, ProtocolError> {
    Err(expression_error("requires user activation"))
}

fn text_argument<'a>(args: &'a Map<String, Value>, name: &str) -> Result<&'a str, ProtocolError> {
    match argument(args, name)? {
        Value::String(text) => Ok(text),
        other => Err(expression_error(format!(
            "`{name}` must be text, found {}",
            kind(other)
        ))),
    }
}

pub(crate) fn optional_text_argument<'a>(
    args: &'a Map<String, Value>,
    name: &str,
) -> Result<Option<&'a str>, ProtocolError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => text_argument(args, name).map(Some),
    }
}

pub(crate) fn number_argument(args: &Map<String, Value>, name: &str) -> Result<f64, ProtocolError> {
    match argument(args, name)? {
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| expression_error(format!("`{name}` is out of range"))),
        other => Err(expression_error(format!(
            "`{name}` must be a number, found {}",
            kind(other)
        ))),
    }
}

fn count_argument(args: &Map<String, Value>, name: &str) -> Result<Option<usize>, ProtocolError> {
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

fn flag_argument(args: &Map<String, Value>, name: &str) -> Result<Option<bool>, ProtocolError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(other) => Err(expression_error(format!(
            "`{name}` must be true or false, found {}",
            kind(other)
        ))),
    }
}

/// Inserts "," every three digits of the whole part. The sign and fraction are kept.
fn group_thousands(text: &str) -> String {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text),
    };
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (digits, None),
    };
    let length = whole.len();
    let mut grouped = String::with_capacity(length + length / 3);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (length - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    match fraction {
        Some(fraction) => format!("{sign}{grouped}.{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

fn parse_iso(text: &str) -> Result<NaiveDateTime, ProtocolError> {
    if let Ok(with_offset) = DateTime::parse_from_rfc3339(text) {
        return Ok(with_offset.naive_local());
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(datetime) = NaiveDateTime::parse_from_str(text, format) {
            return Ok(datetime);
        }
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .ok_or_else(|| expression_error(format!("{text:?} is not an ISO 8601 date")))
}

/// Turns the pattern's runs of one letter into `strftime` specifiers. `%` is escaped.
fn strftime_for(pattern: &str) -> Result<String, ProtocolError> {
    let mut output = String::new();
    let mut letters = pattern.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter.is_ascii_alphabetic() {
            let mut run = letter.to_string();
            while letters.peek() == Some(&letter) {
                run.push(letter);
                letters.next();
            }
            output.push_str(date_token(&run)?);
        } else if letter == '%' {
            output.push_str("%%");
        } else {
            output.push(letter);
        }
    }
    Ok(output)
}

fn date_token(run: &str) -> Result<&'static str, ProtocolError> {
    Ok(match run {
        "yyyy" => "%Y",
        "yy" => "%y",
        "MMMM" => "%B",
        "MMM" => "%b",
        "MM" => "%m",
        "M" => "%-m",
        "dd" => "%d",
        "d" => "%-d",
        "EEEE" => "%A",
        "EEE" | "E" => "%a",
        "HH" => "%H",
        "H" => "%-H",
        "hh" => "%I",
        "h" => "%-I",
        "mm" => "%M",
        "ss" => "%S",
        "a" => "%p",
        other => {
            return Err(expression_error(format!(
                "{other:?} is not a date pattern token"
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_model::DataModel;
    use crate::error::ErrorCode;
    use crate::functions::call_function;
    use serde_json::json;

    fn model() -> DataModel {
        DataModel::new(
            json!({"name": "Ada", "n": 3, "nothing": null, "guests": [{"name": "Grace"}]}),
        )
    }

    fn call(name: &str, args: Value) -> Result<Value, ProtocolError> {
        let model = model();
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

    fn text(value: &str) -> Result<Value, ProtocolError> {
        Ok(Value::String(value.to_string()))
    }

    #[test]
    fn scenario_format_string_expands_paths() {
        assert_eq!(
            call(
                "formatString",
                json!({"value": "Hi ${/name}, you have ${/n} ${/nothing}."})
            ),
            text("Hi Ada, you have 3 .")
        );
        assert_eq!(
            call("formatString", json!({"value": "no placeholders"})),
            text("no placeholders")
        );
        assert_eq!(
            call("formatString", json!({"value": "cost: $5 ${/missing}!"})),
            text("cost: $5 !")
        );
        assert_eq!(
            call("formatString", json!({"value": "literal \\${/name}"})),
            text("literal ${/name}"),
            "a backslash before the marker escapes it"
        );
    }

    #[test]
    fn format_string_rejects_bad_templates() {
        assert_eq!(
            code("formatString", json!({"value": "${/name"})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("formatString", json!({"value": "${formatNumber(/n)}"})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("formatString", json!({"value": "${/guests}"})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("formatString", json!({"value": 1})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn format_number_rounds_and_groups() {
        assert_eq!(call("formatNumber", json!({"value": 2.5})), text("2.5"));
        assert_eq!(
            call("formatNumber", json!({"value": 3, "decimals": 2})),
            text("3.00")
        );
        assert_eq!(
            call(
                "formatNumber",
                json!({"value": 1234567.25, "grouping": true})
            ),
            text("1,234,567.25")
        );
        assert_eq!(
            call("formatNumber", json!({"value": -9876, "grouping": true})),
            text("-9,876")
        );
    }

    #[test]
    fn format_number_groups_by_default() {
        assert_eq!(call("formatNumber", json!({"value": 1234})), text("1,234"));
        assert_eq!(
            call("formatNumber", json!({"value": 1234, "grouping": false})),
            text("1234")
        );
    }

    #[test]
    fn format_number_rejects_bad_arguments() {
        assert_eq!(
            code("formatNumber", json!({"value": "1"})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("formatNumber", json!({"value": 1, "decimals": -1})),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("formatNumber", json!({"value": 1, "grouping": "yes"})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn scenario_numbers_and_currency_format_deterministically() {
        assert_eq!(
            call(
                "formatNumber",
                json!({"value": 1234.5, "grouping": true, "decimals": 1})
            ),
            text("1,234.5")
        );
        assert_eq!(
            call(
                "formatCurrency",
                json!({"value": 1234.5, "currency": "USD"})
            ),
            text("$1,234.50")
        );
        assert_eq!(
            call(
                "formatCurrency",
                json!({"value": 1234.0, "currency": "JPY"})
            ),
            text("¥1,234")
        );
        assert_eq!(
            call("formatCurrency", json!({"value": -2, "currency": "EUR"})),
            text("-€2.00")
        );
        assert_eq!(
            call("formatCurrency", json!({"value": 1, "currency": "CHF"})),
            text("CHF 1.00")
        );
    }

    #[test]
    fn format_currency_takes_decimals_and_grouping() {
        assert_eq!(
            call(
                "formatCurrency",
                json!({"value": 1234.26, "currency": "USD", "decimals": 1})
            ),
            text("$1,234.3")
        );
        assert_eq!(
            call(
                "formatCurrency",
                json!({"value": 1234.5, "currency": "USD", "grouping": false})
            ),
            text("$1234.50")
        );
        assert_eq!(
            call(
                "formatCurrency",
                json!({"value": 1234.5, "currency": "JPY", "decimals": 2})
            ),
            text("¥1,234.50")
        );
    }

    #[test]
    fn format_currency_rejects_bad_codes() {
        for currency in ["usd", "US", "US1", ""] {
            assert_eq!(
                code("formatCurrency", json!({"value": 1, "currency": currency})),
                ErrorCode::ExpressionError,
                "{currency:?}"
            );
        }
        assert_eq!(
            code("formatCurrency", json!({"value": 1})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn scenario_dates_format_from_iso_8601() {
        assert_eq!(
            call(
                "formatDate",
                json!({"value": "2026-11-22", "format": "E MMM d, yyyy h:mm a"})
            ),
            text("Sun Nov 22, 2026 12:00 AM")
        );
        assert_eq!(
            call(
                "formatDate",
                json!({"value": "2026-11-22T09:30:00+01:00", "format": "E MMM d, yyyy h:mm a"})
            ),
            text("Sun Nov 22, 2026 9:30 AM"),
            "the offset is kept as written"
        );
        assert_eq!(
            call(
                "formatDate",
                json!({"value": "2026-03-05T14:07", "format": "MMMM dd yyyy HH:mm:ss"})
            ),
            text("March 05 2026 14:07:00")
        );
        assert_eq!(
            call(
                "formatDate",
                json!({"value": "2026-11-22", "format": "100% yyyy"})
            ),
            text("100% 2026")
        );
    }

    #[test]
    fn format_date_rejects_bad_input() {
        for value in ["2026-13-01", "22/11/2026", "2026-11-22T09:30:00.5", ""] {
            assert_eq!(
                code("formatDate", json!({"value": value, "format": "yyyy"})),
                ErrorCode::ExpressionError,
                "{value:?}"
            );
        }
        assert_eq!(
            code(
                "formatDate",
                json!({"value": "2026-11-22", "format": "yyyy q"})
            ),
            ErrorCode::ExpressionError,
            "unknown token"
        );
        assert_eq!(
            code(
                "formatDate",
                json!({"value": "2026-11-22", "format": "DD MM"})
            ),
            ErrorCode::ExpressionError,
            "D is the day of the year in TR35, which is not supported"
        );
        assert_eq!(
            code("formatDate", json!({"value": "2026-11-22"})),
            ErrorCode::ExpressionError,
            "missing format"
        );
    }

    #[test]
    fn scenario_pluralize_picks_a_form() {
        let args =
            |count: Value| json!({"value": count, "one": "item", "other": "items", "zero": "none"});
        assert_eq!(call("pluralize", args(json!(0))), text("none"));
        assert_eq!(call("pluralize", args(json!(1))), text("item"));
        assert_eq!(call("pluralize", args(json!(2))), text("items"));
        assert_eq!(call("pluralize", args(json!(2.5))), text("items"));
        assert_eq!(
            call(
                "pluralize",
                json!({"value": 0, "one": "item", "other": "items"})
            ),
            text("items"),
            "without zero, 0 is plural"
        );
    }

    #[test]
    fn pluralize_falls_back_to_other_for_missing_categories() {
        assert_eq!(
            call("pluralize", json!({"value": 1, "other": "items"})),
            text("items")
        );
        assert_eq!(
            call(
                "pluralize",
                json!({"value": 0, "zero": "none", "other": "items"})
            ),
            text("none")
        );
        assert_eq!(
            call(
                "pluralize",
                json!({"value": 2, "two": "pair", "other": "items"})
            ),
            text("items"),
            "two is never chosen under English rules"
        );
    }

    #[test]
    fn pluralize_rejects_bad_arguments() {
        assert_eq!(
            code("pluralize", json!({"value": 5, "one": "item"})),
            ErrorCode::ExpressionError,
            "the other form is needed"
        );
        assert_eq!(
            code(
                "pluralize",
                json!({"value": "1", "one": "item", "other": "items"})
            ),
            ErrorCode::ExpressionError
        );
        assert_eq!(
            code("pluralize", json!({"value": 1, "one": 1, "other": "items"})),
            ErrorCode::ExpressionError
        );
    }

    #[test]
    fn scenario_opening_a_url_needs_user_activation() {
        let error = call("openUrl", json!({"url": "https://a2ui.org/"})).expect_err("error");
        assert_eq!(error.code, ErrorCode::ExpressionError);
        assert_eq!(error.message, "requires user activation");
    }

    #[test]
    fn group_thousands_handles_short_and_signed_numbers() {
        assert_eq!(group_thousands("999"), "999");
        assert_eq!(group_thousands("1000"), "1,000");
        assert_eq!(group_thousands("-1000000.5"), "-1,000,000.5");
    }
}
