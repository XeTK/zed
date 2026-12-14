//! The built-in functions of spec section 3.4, except `@Each`, which needs the
//! evaluator and lives there. Each one follows `parser/builtins.ts` in lang-core
//! where the spec table leaves a detail open.

use std::cmp::Ordering;

use crate::coerce::{loosely_equal, string_to_number, to_display_string, to_number};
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
    let rest = args.get(1..).unwrap_or_default();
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
        "Filter" => Value::Array(filter(elements.unwrap_or_default(), rest)),
        "Sort" => match elements {
            Some(elements) => Value::Array(sort(elements, rest)),
            None => first.clone(),
        },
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

/// `args` are the ones after the array: field, op, value.
fn filter(elements: &[Value], args: &[Value]) -> Vec<Value> {
    let field = args.first().map(to_display_string).unwrap_or_default();
    let operator = match args.get(1) {
        None | Some(Value::Null) => "==".to_string(),
        Some(operator) => to_display_string(operator),
    };
    let expected = args.get(2).unwrap_or(&Value::Null);
    elements
        .iter()
        .filter(|element| {
            let actual = read_field(element, &field);
            match operator.as_str() {
                "==" => loosely_equal(actual, expected),
                "!=" => !loosely_equal(actual, expected),
                ">" => to_number(actual) > to_number(expected),
                "<" => to_number(actual) < to_number(expected),
                ">=" => to_number(actual) >= to_number(expected),
                "<=" => to_number(actual) <= to_number(expected),
                "contains" => to_display_string(actual).contains(&to_display_string(expected)),
                _ => false,
            }
        })
        .cloned()
        .collect()
}

/// `args` are the ones after the array: field, direction.
fn sort(elements: &[Value], args: &[Value]) -> Vec<Value> {
    let field = args.first().map(to_display_string).unwrap_or_default();
    let descending = args
        .get(1)
        .is_some_and(|direction| to_display_string(direction) == "desc");
    let mut sorted = elements.to_vec();
    merge_sort(&mut sorted, &|left, right| {
        let ordering = compare_for_sort(read_field(left, &field), read_field(right, &field));
        if descending {
            ordering.reverse()
        } else {
            ordering
        }
    });
    sorted
}

fn compare_for_sort(left: &Value, right: &Value) -> Ordering {
    let is_numeric = |value: &Value| match value {
        Value::Number(_) => true,
        Value::String(text) => !text.is_empty() && !string_to_number(text).is_nan(),
        _ => false,
    };
    if is_numeric(left) && is_numeric(right) {
        // A NaN difference counts as equal, as in Array.prototype.sort.
        to_number(left)
            .partial_cmp(&to_number(right))
            .unwrap_or(Ordering::Equal)
    } else {
        locale_compare(&to_display_string(left), &to_display_string(right))
    }
}

/// A stable merge sort. `slice::sort_by` may panic when the comparison is not a
/// total order, and mixing numeric and string comparison is not one.
fn merge_sort(items: &mut Vec<Value>, compare: &dyn Fn(&Value, &Value) -> Ordering) {
    if items.len() < 2 {
        return;
    }
    let mut right = items.split_off(items.len() / 2);
    let mut left = std::mem::take(items);
    merge_sort(&mut left, compare);
    merge_sort(&mut right, compare);
    let mut left = left.into_iter().peekable();
    let mut right = right.into_iter().peekable();
    while let (Some(left_item), Some(right_item)) = (left.peek(), right.peek()) {
        let next = if compare(right_item, left_item) == Ordering::Less {
            right.next()
        } else {
            left.next()
        };
        items.extend(next);
    }
    items.extend(left);
    items.extend(right);
}

/// An approximation of `String.prototype.localeCompare` with no arguments, which
/// is ICU's root collation in browsers: base letters first, ignoring case and
/// accents, then accents, then lowercase before uppercase. Whitespace sorts
/// before punctuation and symbols, those before digits, and digits before letters.
/// shortcut: accents fold only for Latin-1 letters, and expansions such as `ß`
/// and `æ` are not handled; use a real collator (ICU) if users notice.
fn locale_compare(left: &str, right: &str) -> Ordering {
    let keys = |text: &str| -> Vec<(u8, char, char, bool)> {
        text.chars()
            .map(|character| {
                let lower = character.to_lowercase().next().unwrap_or(character);
                let group = if character.is_whitespace() {
                    0
                } else if !character.is_alphanumeric() {
                    1
                } else if character.is_numeric() {
                    2
                } else {
                    3
                };
                (group, base_letter(lower), lower, character != lower)
            })
            .collect()
    };
    let (left, right) = (keys(left), keys(right));
    let primary = |keys: &[(u8, char, char, bool)]| -> Vec<(u8, char)> {
        keys.iter().map(|key| (key.0, key.1)).collect()
    };
    primary(&left)
        .cmp(&primary(&right))
        .then_with(|| {
            left.iter()
                .map(|key| key.2)
                .cmp(right.iter().map(|key| key.2))
        })
        .then_with(|| {
            left.iter()
                .map(|key| key.3)
                .cmp(right.iter().map(|key| key.3))
        })
}

fn base_letter(lowercase: char) -> char {
    match lowercase {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

/// A dot path such as `customer.name`. An empty path is the value itself, and a
/// missing field is null.
/// shortcut: segments read object fields only, not an array's `length` or
/// indexes as JavaScript's `obj[p]` would; add them if programs need them.
fn read_field<'a>(value: &'a Value, path: &str) -> &'a Value {
    if path.is_empty() {
        return value;
    }
    path.split('.')
        .try_fold(value, |current, segment| match current {
            Value::Object(fields) => fields.get(segment),
            _ => None,
        })
        .unwrap_or(&Value::Null)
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

    fn strings(values: &[&str]) -> Value {
        array(values.iter().copied().map(string).collect())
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
        assert_eq!(call("Sort", vec![]), Value::Null);
        assert_eq!(call("Filter", vec![]), array(vec![]));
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
    fn filter_ops() {
        let rows = array(vec![
            object(vec![("status", string("open")), ("n", number(1.0))]),
            object(vec![("status", string("closed")), ("n", string("5"))]),
            object(vec![("n", number(10.0))]),
        ]);
        let filter = |field: &str, operator: Value, value: Value| {
            call("Filter", vec![rows.clone(), string(field), operator, value])
        };
        let count = |result: Value| call("Count", vec![result]);
        assert_eq!(
            filter("status", string("=="), string("open")),
            array(vec![object(vec![
                ("status", string("open")),
                ("n", number(1.0))
            ])])
        );
        assert_eq!(count(filter("n", string("=="), number(5.0))), number(1.0));
        assert_eq!(count(filter("n", string("!="), string("5"))), number(2.0));
        assert_eq!(
            count(filter("status", string("=="), Value::Null)),
            number(1.0)
        );
        assert_eq!(count(filter("n", string(">"), string("1"))), number(2.0));
        assert_eq!(count(filter("n", string("<"), number(5.0))), number(1.0));
        assert_eq!(count(filter("n", string(">="), number(5.0))), number(2.0));
        assert_eq!(count(filter("n", string("<="), number(5.0))), number(2.0));
        assert_eq!(
            count(filter("status", string("contains"), string("o"))),
            number(2.0)
        );
        assert_eq!(
            count(filter("status", string("contains"), string("O"))),
            number(0.0)
        );
        assert_eq!(count(filter("n", string("~"), number(1.0))), number(0.0));
        assert_eq!(count(filter("n", Value::Null, number(1.0))), number(1.0));
        assert_eq!(
            call("Filter", vec![rows.clone(), string("n")]),
            array(vec![])
        );
        assert_eq!(
            call(
                "Filter",
                vec![
                    numbers(&[1.0, 5.0, 9.0]),
                    string(""),
                    string(">"),
                    number(4.0)
                ]
            ),
            numbers(&[5.0, 9.0])
        );
        assert_eq!(
            call(
                "Filter",
                vec![string("abc"), string(""), string("=="), string("abc")]
            ),
            array(vec![])
        );
    }

    #[test]
    fn filter_and_sort_follow_dot_paths() {
        let row = |name: &str, city: Value| {
            object(vec![(
                "customer",
                object(vec![("name", string(name)), ("city", city)]),
            )])
        };
        let rows = array(vec![
            row("Bo", string("Oslo")),
            row("Al", Value::Null),
            row("Cy", string("Bergen")),
        ]);
        assert_eq!(
            call(
                "Filter",
                vec![
                    rows.clone(),
                    string("customer.name"),
                    string("=="),
                    string("Al")
                ]
            ),
            array(vec![row("Al", Value::Null)])
        );
        assert_eq!(
            call("Sort", vec![rows, string("customer.city")]),
            array(vec![
                row("Al", Value::Null),
                row("Cy", string("Bergen")),
                row("Bo", string("Oslo")),
            ])
        );
    }

    #[test]
    fn sort_is_stable_in_both_directions() {
        let row = |n: f64, id: &str| object(vec![("n", number(n)), ("id", string(id))]);
        let rows = array(vec![
            row(1.0, "a"),
            row(2.0, "b"),
            row(1.0, "c"),
            row(2.0, "d"),
        ]);
        assert_eq!(
            call("Sort", vec![rows.clone(), string("n")]),
            array(vec![
                row(1.0, "a"),
                row(1.0, "c"),
                row(2.0, "b"),
                row(2.0, "d")
            ])
        );
        assert_eq!(
            call("Sort", vec![rows.clone(), string("n"), string("desc")]),
            array(vec![
                row(2.0, "b"),
                row(2.0, "d"),
                row(1.0, "a"),
                row(1.0, "c")
            ])
        );
        assert_eq!(
            call("Sort", vec![rows, string("n"), string("DESC")]),
            call(
                "Sort",
                vec![
                    array(vec![
                        row(1.0, "a"),
                        row(2.0, "b"),
                        row(1.0, "c"),
                        row(2.0, "d")
                    ]),
                    string("n"),
                ]
            )
        );
    }

    #[test]
    fn sort_mixes_numbers_and_strings_without_panicking() {
        // Numeric and string comparison together are not a total order.
        let mixed = array(vec![
            number(10.0),
            string("9"),
            string("1a"),
            Value::Null,
            string(" "),
            Value::Bool(true),
            string("x"),
            number(-1.0),
        ]);
        let sorted = call("Sort", vec![mixed, string("")]);
        assert_eq!(call("Count", vec![sorted]), number(8.0));
        assert_eq!(
            call("Sort", vec![strings(&["10", "9", "x", "-1"]), string("")]),
            strings(&["-1", "9", "10", "x"])
        );
    }

    #[test]
    fn locale_compare_orders_case_accents_and_classes() {
        assert_eq!(
            call(
                "Sort",
                vec![
                    strings(&[
                        "résumé", "Resume", "resume", "apple", "Äpfel", "!", " ", "Zebra"
                    ]),
                    string(""),
                ]
            ),
            strings(&[
                " ", "!", "Äpfel", "apple", "resume", "Resume", "résumé", "Zebra"
            ])
        );
        assert_eq!(locale_compare("a", "a"), Ordering::Equal);
        assert_eq!(locale_compare("", "a"), Ordering::Less);
        assert_eq!(locale_compare("a1", "aa"), Ordering::Less);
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

    // Mirrors evaluation/008-builtin-sort-locale.
    #[test]
    fn fixture_008_builtin_sort_locale() {
        let row = |n: f64, id: &str| object(vec![("n", number(n)), ("id", string(id))]);
        let rows = array(vec![row(1.0, "a"), row(3.0, "b"), row(2.0, "c")]);
        assert_eq!(
            call(
                "Sort",
                vec![strings(&["b", "B", "a", "é", "Z"]), string("")]
            ),
            strings(&["a", "b", "B", "é", "Z"])
        );
        assert_eq!(
            call("Sort", vec![strings(&["10", "9", "100"]), string("")]),
            strings(&["9", "10", "100"])
        );
        assert_eq!(
            call("Sort", vec![rows, string("n"), string("desc")]),
            array(vec![row(3.0, "b"), row(2.0, "c"), row(1.0, "a")])
        );
        assert_eq!(call("Sort", vec![string("x"), string("")]), string("x"));
        let keyed = |key: Value| object(vec![("k", key)]);
        assert_eq!(
            call(
                "Sort",
                vec![
                    array(vec![
                        keyed(string("b")),
                        keyed(Value::Null),
                        keyed(string("a"))
                    ]),
                    string("k"),
                ]
            ),
            array(vec![
                keyed(Value::Null),
                keyed(string("a")),
                keyed(string("b"))
            ])
        );
    }

    // Mirrors the built-in parts of evaluation/010-function-registered and
    // evaluation/012-kind-query-dollar-name.
    #[test]
    fn fixtures_010_and_012_count() {
        let count = call("Count", vec![numbers(&[1.0, 2.0])]);
        assert_eq!(to_display_string(&count), "2");
        assert_eq!(call("Count", vec![Value::Null]), number(0.0));
    }
}
