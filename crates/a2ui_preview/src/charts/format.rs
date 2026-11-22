//! Number formats for axis labels and tooltips. The number and currency formats call the same
//! functions as `formatNumber` and `formatCurrency`, so charts and text print values alike.

use serde_json::{Map, Value};

use crate::binding::{expression_error, kind};
use crate::error::ProtocolError;
use crate::formatting::{format_currency, format_number};

#[derive(Clone, Debug, PartialEq)]
pub enum Format {
    /// Grouped with commas, in the shortest exact form.
    Number,
    /// An ISO 4217 code such as "USD", with the symbol and decimals of `formatCurrency`.
    Currency(String),
    /// The value is a fraction, so 0.25 is "25%". Rounded to whole percents.
    Percent,
    /// One decimal and a k, M, B or T suffix, so 1200 is "1.2k".
    Compact,
}

/// Returns an empty string for a value that is not finite, because there is nothing to print.
pub fn format_value(value: f64, format: &Format) -> Result<String, ProtocolError> {
    if !value.is_finite() {
        return Ok(String::new());
    }
    match format {
        Format::Number => text(format_number(&arguments([("value", Value::from(value))]))),
        Format::Currency(code) => text(format_currency(&arguments([
            ("value", Value::from(value)),
            ("currency", Value::from(code.as_str())),
        ]))),
        Format::Percent => text(format_number(&arguments([
            ("value", Value::from(value * 100.0)),
            ("decimals", Value::from(0)),
        ])))
        .map(|percent| format!("{percent}%")),
        Format::Compact => Ok(compact(value)),
    }
}

const COMPACT_UNITS: [(f64, &str); 5] =
    [(1.0, ""), (1e3, "k"), (1e6, "M"), (1e9, "B"), (1e12, "T")];

fn compact(value: f64) -> String {
    let magnitude = value.abs();
    let base = COMPACT_UNITS
        .iter()
        .rposition(|(scale, _)| magnitude >= *scale)
        .unwrap_or(0);
    // One decimal rounds 999.96k up to 1000.0k, which reads better as 1M.
    let unit = match COMPACT_UNITS.get(base) {
        Some((scale, _)) if magnitude / scale >= 999.95 && base + 1 < COMPACT_UNITS.len() => {
            base + 1
        }
        _ => base,
    };
    let (scale, suffix) = COMPACT_UNITS.get(unit).copied().unwrap_or((1.0, ""));
    let scaled = format!("{:.1}", magnitude / scale);
    let number = scaled.strip_suffix(".0").unwrap_or(&scaled);
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}{number}{suffix}")
}

fn arguments<const COUNT: usize>(entries: [(&str, Value); COUNT]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// The formatting functions always return text on success, so this only fails if that changes.
fn text(result: Result<Value, ProtocolError>) -> Result<String, ProtocolError> {
    match result? {
        Value::String(text) => Ok(text),
        other => Err(expression_error(format!(
            "expected text from a number format, found {}",
            kind(&other)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    fn formatted(value: f64, format: Format) -> String {
        format_value(value, &format).expect("a valid format")
    }

    #[test]
    fn number_format_groups_and_keeps_the_shortest_form() {
        assert_eq!(formatted(1234.5, Format::Number), "1,234.5");
        assert_eq!(formatted(-9876.0, Format::Number), "-9,876");
        assert_eq!(formatted(0.5, Format::Number), "0.5");
    }

    #[test]
    fn currency_format_uses_the_currency_symbol() {
        assert_eq!(
            formatted(1234.5, Format::Currency("USD".into())),
            "$1,234.50"
        );
        assert_eq!(formatted(1234.0, Format::Currency("JPY".into())), "¥1,234");
        assert_eq!(formatted(-2.0, Format::Currency("CHF".into())), "-CHF 2.00");
    }

    #[test]
    fn currency_format_rejects_a_bad_code() {
        let error = format_value(1.0, &Format::Currency("usd".into()))
            .expect_err("lower-case codes are rejected");
        assert_eq!(error.code, ErrorCode::ExpressionError);
    }

    #[test]
    fn percent_format_scales_a_fraction() {
        assert_eq!(formatted(0.25, Format::Percent), "25%");
        assert_eq!(formatted(0.07, Format::Percent), "7%");
        assert_eq!(formatted(-0.5, Format::Percent), "-50%");
        assert_eq!(formatted(1.5, Format::Percent), "150%");
    }

    #[test]
    fn compact_format_uses_one_decimal_and_a_suffix() {
        assert_eq!(formatted(1234.0, Format::Compact), "1.2k");
        assert_eq!(formatted(1200.0, Format::Compact), "1.2k");
        assert_eq!(formatted(1000.0, Format::Compact), "1k");
        assert_eq!(formatted(3_400_000.0, Format::Compact), "3.4M");
        assert_eq!(formatted(2.5e9, Format::Compact), "2.5B");
        assert_eq!(formatted(7.1e12, Format::Compact), "7.1T");
        assert_eq!(formatted(999.0, Format::Compact), "999");
        assert_eq!(formatted(12.34, Format::Compact), "12.3");
        assert_eq!(formatted(0.5, Format::Compact), "0.5");
        assert_eq!(formatted(0.0, Format::Compact), "0");
        assert_eq!(formatted(-2500.0, Format::Compact), "-2.5k");
    }

    #[test]
    fn compact_format_rounds_up_into_the_next_unit() {
        assert_eq!(formatted(999.96, Format::Compact), "1k");
        assert_eq!(formatted(999_960.0, Format::Compact), "1M");
        assert_eq!(formatted(999_950.0, Format::Compact), "1M");
        assert_eq!(formatted(1.0e15, Format::Compact), "1000T");
    }

    #[test]
    fn non_finite_values_format_as_empty_text() {
        for format_kind in [
            Format::Number,
            Format::Currency("USD".into()),
            Format::Percent,
            Format::Compact,
        ] {
            assert_eq!(formatted(f64::NAN, format_kind.clone()), "");
            assert_eq!(formatted(f64::INFINITY, format_kind), "");
        }
    }

    #[test]
    fn scenario_values_are_formatted_as_numbers_currency_percent_or_compact() {
        assert_eq!(formatted(1234.5, Format::Number), "1,234.5");
        assert_eq!(
            formatted(1234.5, Format::Currency("GBP".into())),
            "£1,234.50"
        );
        assert_eq!(formatted(0.2, Format::Percent), "20%");
        assert_eq!(formatted(3_400_000.0, Format::Compact), "3.4M");
    }
}
