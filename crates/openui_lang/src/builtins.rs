//! The built-in functions of spec section 3.4, except `@Each`, which needs the
//! evaluator and lives there. Each one follows `parser/builtins.ts` in lang-core
//! where the spec table leaves a detail open.

use crate::coerce::to_number;
use crate::value::Value;

/// Calls the built-in `name` (without `@`) on evaluated arguments. `None` means
/// `name` is not a built-in.
pub fn call_builtin(name: &str, args: &[Value]) -> Option<Value> {
    let first = args.first().unwrap_or(&Value::Null);
    let elements = match first {
        Value::Array(elements) => Some(elements.as_slice()),
        _ => None,
    };
    let numbers = || elements.unwrap_or_default().iter().map(to_number);
    let count = elements.map_or(0, <[Value]>::len);
    let result = match name {
        "Count" => Value::Number(count as f64),
        "First" => elements
            .and_then(<[Value]>::first)
            .cloned()
            .unwrap_or(Value::Null),
        "Last" => elements
            .and_then(<[Value]>::last)
            .cloned()
            .unwrap_or(Value::Null),
        "Sum" => Value::Number(numbers().sum()),
        "Avg" if count > 0 => Value::Number(numbers().sum::<f64>() / count as f64),
        "Avg" => Value::Number(0.0),
        "Min" => Value::Number(numbers().reduce(f64::min).unwrap_or(0.0)),
        "Max" => Value::Number(numbers().reduce(f64::max).unwrap_or(0.0)),
        "Round" => {
            let decimals = args.get(1).map_or(0.0, to_number);
            let factor = 10f64.powf(decimals);
            elementwise(first, &|number| javascript_round(number * factor) / factor)
        }
        "Abs" => elementwise(first, &f64::abs),
        "Floor" => elementwise(first, &f64::floor),
        "Ceil" => elementwise(first, &f64::ceil),
        _ => return None,
    };
    Some(result)
}

/// Applies `function` to a number, or to each element of a list, nested lists
/// included, keeping the shape.
fn elementwise(value: &Value, function: &dyn Fn(f64) -> f64) -> Value {
    match value {
        Value::Array(elements) => Value::Array(
            elements
                .iter()
                .map(|element| elementwise(element, function))
                .collect(),
        ),
        other => Value::Number(function(to_number(other))),
    }
}

/// `Math.round`: a half rounds toward +∞, and the sign of zero is kept.
fn javascript_round(number: f64) -> f64 {
    let floor = number.floor();
    let rounded = if number - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };
    if rounded == 0.0 {
        0.0f64.copysign(number)
    } else {
        rounded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn call(name: &str, args: Vec<Value>) -> Value {
        call_builtin(name, &args).unwrap_or_else(|| panic!("@{name} is not a built-in"))
    }

    fn number(number: f64) -> Value {
        Value::Number(number)
    }

    fn string(text: &str) -> Value {
        Value::String(text.into())
    }

    fn array(values: Vec<Value>) -> Value {
        Value::Array(values)
    }

    fn numbers(values: &[f64]) -> Value {
        array(values.iter().copied().map(number).collect())
    }

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    #[test]
    fn unknown_names_are_not_built_ins() {
        assert_eq!(call_builtin("Upper", &[string("a")]), None);
        assert_eq!(call_builtin("count", &[]), None);
        assert_eq!(call_builtin("Each", &[]), None);
    }

    #[test]
    fn count_first_and_last() {
        let values = array(vec![string("a"), Value::Null, number(3.0)]);
        assert_eq!(call("Count", vec![values.clone()]), number(3.0));
        assert_eq!(call("First", vec![values.clone()]), string("a"));
        assert_eq!(call("Last", vec![values]), number(3.0));
        for non_array in [Value::Null, string("abc"), object(vec![])] {
            assert_eq!(call("Count", vec![non_array.clone()]), number(0.0));
            assert_eq!(call("First", vec![non_array.clone()]), Value::Null);
            assert_eq!(call("Last", vec![non_array]), Value::Null);
        }
        assert_eq!(call("Count", vec![]), number(0.0));
        assert_eq!(call("First", vec![array(vec![])]), Value::Null);
        assert_eq!(call("Last", vec![array(vec![])]), Value::Null);
    }

    #[test]
    fn aggregates_use_to_number() {
        let values = array(vec![
            number(4.0),
            string("6"),
            Value::Bool(true),
            Value::Null,
            string("x"),
            numbers(&[100.0]),
        ]);
        assert_eq!(call("Sum", vec![values.clone()]), number(11.0));
        assert_eq!(call("Avg", vec![values.clone()]), number(11.0 / 6.0));
        assert_eq!(call("Min", vec![values.clone()]), number(0.0));
        assert_eq!(call("Max", vec![values]), number(6.0));
        assert_eq!(call("Min", vec![numbers(&[3.0, -2.0, 5.0])]), number(-2.0));
        for name in ["Sum", "Avg", "Min", "Max"] {
            assert_eq!(call(name, vec![array(vec![])]), number(0.0), "@{name}([])");
            assert_eq!(
                call(name, vec![string("12")]),
                number(0.0),
                "@{name}(\"12\")"
            );
            assert_eq!(call(name, vec![]), number(0.0), "@{name}()");
        }
    }

    #[test]
    fn rounding_follows_math_round() {
        assert_eq!(call("Round", vec![number(2.5)]), number(3.0));
        assert_eq!(call("Round", vec![number(-2.5)]), number(-2.0));
        assert_eq!(
            call("Round", vec![number(0.49999999999999994)]),
            number(0.0)
        );
        assert_eq!(
            call("Round", vec![number(1.2345), number(2.0)]),
            number(1.23)
        );
        assert_eq!(call("Round", vec![number(1.005), number(2.0)]), number(1.0));
        assert_eq!(
            call("Round", vec![number(1234.0), number(-2.0)]),
            number(1200.0)
        );
        assert_eq!(call("Round", vec![string("2.6"), Value::Null]), number(3.0));
        assert_eq!(call("Round", vec![Value::Null]), number(0.0));
        let Value::Number(negative_zero) = call("Round", vec![number(-0.4)]) else {
            panic!("@Round gives a number");
        };
        assert!(negative_zero == 0.0 && negative_zero.is_sign_negative());
    }

    #[test]
    fn math_functions_keep_list_shape() {
        let nested = array(vec![
            number(1.25),
            Value::Null,
            array(vec![string("-2.5"), array(vec![number(3.75)])]),
        ]);
        assert_eq!(
            call("Round", vec![nested.clone(), number(1.0)]),
            array(vec![
                number(1.3),
                number(0.0),
                array(vec![number(-2.5), array(vec![number(3.8)])]),
            ])
        );
        assert_eq!(
            call("Abs", vec![nested.clone()]),
            array(vec![
                number(1.25),
                number(0.0),
                array(vec![number(2.5), array(vec![number(3.75)])]),
            ])
        );
        assert_eq!(
            call("Floor", vec![nested.clone()]),
            array(vec![
                number(1.0),
                number(0.0),
                array(vec![number(-3.0), array(vec![number(3.0)])]),
            ])
        );
        assert_eq!(
            call("Ceil", vec![nested]),
            array(vec![
                number(2.0),
                number(0.0),
                array(vec![number(-2.0), array(vec![number(4.0)])]),
            ])
        );
        assert_eq!(call("Abs", vec![string("-7")]), number(7.0));
        assert_eq!(call("Floor", vec![Value::Bool(true)]), number(1.0));
        assert_eq!(call("Ceil", vec![array(vec![])]), array(vec![]));
    }

    // Mirrors the built-in parts of evaluation/010-function-registered and
    // evaluation/012-kind-query-dollar-name.
    #[test]
    fn fixtures_010_and_012_count() {
        let count = call("Count", vec![numbers(&[1.0, 2.0])]);
        assert_eq!(count, number(2.0));
        assert_eq!(call("Count", vec![Value::Null]), number(0.0));
    }
}
