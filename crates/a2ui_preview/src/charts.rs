//! Shared chart core: scales, number formats, series palettes and drawing helpers.

pub mod axis;
pub mod basic;
pub mod format;
pub mod frame;
pub mod heat_gauge;
pub mod paint;
pub mod palette;
pub mod scale;

use serde_json::{Map, Value};

use crate::binding::{expression_error, kind};
use crate::error::ProtocolError;
use crate::formatting::{number_argument, optional_text_argument};

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub points: Vec<Point>,
}

/// Groups `[{x, y, series?}]` into series, in the order each series first appears. A point
/// without a `series` (or with `null`) belongs to the series named "". Points keep their order.
pub fn group_series(data: &[Value]) -> Result<Vec<Series>, ProtocolError> {
    let mut series: Vec<Series> = Vec::new();
    for item in data {
        let Value::Object(fields) = item else {
            return Err(expression_error(format!(
                "a chart point must be an object, found {}",
                kind(item)
            )));
        };
        let point = parse_point(fields)?;
        let name = optional_text_argument(fields, "series")?
            .unwrap_or_default()
            .to_string();
        match series.iter_mut().find(|found| found.name == name) {
            Some(found) => found.points.push(point),
            None => series.push(Series {
                name,
                points: vec![point],
            }),
        }
    }
    Ok(series)
}

/// Groups the points of a line or area chart. One text `x` makes every `x` a category, numbers
/// included; otherwise `x` stays numeric and `labels` is empty.
pub fn group_points(data: &[Value]) -> Result<Categories, ProtocolError> {
    if data
        .iter()
        .any(|item| item.get("x").is_some_and(Value::is_string))
    {
        return group_categories(data);
    }
    Ok(Categories {
        labels: Vec::new(),
        series: group_series(data)?,
    })
}

/// Points whose `x` is a category label (text or a number). Each distinct label
/// gets the next index, in first-appearance order, and a point's `x` becomes that index.
#[derive(Clone, Debug, PartialEq)]
pub struct Categories {
    pub labels: Vec<String>,
    pub series: Vec<Series>,
}

pub fn group_categories(data: &[Value]) -> Result<Categories, ProtocolError> {
    let mut labels: Vec<String> = Vec::new();
    let mut series: Vec<Series> = Vec::new();
    for item in data {
        let Value::Object(fields) = item else {
            return Err(expression_error(format!(
                "a chart point must be an object, found {}",
                kind(item)
            )));
        };
        let label = category_label(fields, "x")?;
        let index = match labels.iter().position(|found| *found == label) {
            Some(index) => index,
            None => {
                labels.push(label);
                labels.len() - 1
            }
        };
        let point = Point {
            x: index as f64,
            y: number_argument(fields, "y")?,
        };
        let name = optional_text_argument(fields, "series")?
            .unwrap_or_default()
            .to_string();
        match series.iter_mut().find(|found| found.name == name) {
            Some(found) => found.points.push(point),
            None => series.push(Series {
                name,
                points: vec![point],
            }),
        }
    }
    Ok(Categories { labels, series })
}

pub(crate) fn category_label(
    fields: &Map<String, Value>,
    key: &str,
) -> Result<String, ProtocolError> {
    match fields.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        _ => Err(expression_error(format!(
            "a category point needs `{key}` that is text or a number"
        ))),
    }
}

/// Adds each series to the running total of the series before it, at the same `x`. A series
/// with no point at some `x` adds nothing there.
pub fn stack_series(series: &mut [Series]) {
    let mut totals: Vec<(f64, f64)> = Vec::new();
    for found in series.iter_mut() {
        for point in found.points.iter_mut() {
            match totals.iter_mut().find(|(x, _)| *x == point.x) {
                Some((_, total)) => {
                    *total += point.y;
                    point.y = *total;
                }
                None => totals.push((point.x, point.y)),
            }
        }
    }
}

fn parse_point(fields: &Map<String, Value>) -> Result<Point, ProtocolError> {
    Ok(Point {
        x: number_argument(fields, "x")?,
        y: number_argument(fields, "y")?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::error::ErrorCode;

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn scenario_series_keep_the_order_they_first_appear() {
        let data = [
            json!({"x": 1, "y": 10, "series": "b"}),
            json!({"x": 2, "y": 20, "series": "a"}),
            json!({"x": 3, "y": 30, "series": "b"}),
        ];
        assert_eq!(
            group_series(&data).expect("valid points"),
            vec![
                Series {
                    name: "b".into(),
                    points: vec![at(1.0, 10.0), at(3.0, 30.0)],
                },
                Series {
                    name: "a".into(),
                    points: vec![at(2.0, 20.0)],
                },
            ]
        );
    }

    #[test]
    fn points_without_a_series_form_one_unnamed_series() {
        let data = [
            json!({"x": 1, "y": 1}),
            json!({"x": 2, "y": 4, "series": null}),
        ];
        let series = group_series(&data).expect("valid points");
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].name, "");
        assert_eq!(series[0].points, vec![at(1.0, 1.0), at(2.0, 4.0)]);
    }

    #[test]
    fn categories_are_indexed_in_first_appearance_order() {
        let data = [
            json!({"x": "tests", "y": 4, "series": "a"}),
            json!({"x": "docs", "y": 2, "series": "a"}),
            json!({"x": "tests", "y": 6, "series": "b"}),
            json!({"x": 2024, "y": 1}),
        ];
        let categories = group_categories(&data).expect("valid points");
        assert_eq!(categories.labels, ["tests", "docs", "2024"]);
        assert_eq!(categories.series.len(), 3);
        assert_eq!(categories.series[0].name, "a");
        assert_eq!(
            categories.series[0].points,
            vec![at(0.0, 4.0), at(1.0, 2.0)]
        );
        assert_eq!(categories.series[1].points, vec![at(0.0, 6.0)]);
        assert_eq!(categories.series[2].points, vec![at(2.0, 1.0)]);
    }

    #[test]
    fn invalid_categories_are_expression_errors() {
        let cases = [
            json!(5),
            json!({"y": 1}),
            json!({"x": null, "y": 1}),
            json!({"x": ["a"], "y": 1}),
            json!({"x": "a"}),
            json!({"x": "a", "y": 1, "series": 3}),
        ];
        for case in cases {
            let error = group_categories(std::slice::from_ref(&case)).expect_err("invalid point");
            assert_eq!(error.code, ErrorCode::ExpressionError, "{case}");
        }
    }

    #[test]
    fn stacking_adds_each_series_to_the_ones_before_it() {
        let mut series = vec![
            Series {
                name: "a".into(),
                points: vec![at(0.0, 1.0), at(1.0, 2.0)],
            },
            Series {
                name: "b".into(),
                points: vec![at(0.0, 10.0)],
            },
            Series {
                name: "c".into(),
                points: vec![at(1.0, 5.0)],
            },
        ];
        stack_series(&mut series);
        assert_eq!(series[0].points, vec![at(0.0, 1.0), at(1.0, 2.0)]);
        assert_eq!(series[1].points, vec![at(0.0, 11.0)]);
        assert_eq!(series[2].points, vec![at(1.0, 7.0)]);
    }

    #[test]
    fn one_text_x_makes_every_x_a_category() {
        let data = [
            json!({"x": 10, "y": 1}),
            json!({"x": "later", "y": 2}),
            json!({"x": 1, "y": 3}),
        ];
        let grouped = group_points(&data).expect("valid points");
        assert_eq!(grouped.labels, ["10", "later", "1"]);
        assert_eq!(
            grouped.series[0].points,
            vec![at(0.0, 1.0), at(1.0, 2.0), at(2.0, 3.0)]
        );
    }

    #[test]
    fn numeric_x_keeps_its_value() {
        let grouped = group_points(&[json!({"x": 10, "y": 1})]).expect("valid points");
        assert!(grouped.labels.is_empty());
        assert_eq!(grouped.series[0].points, vec![at(10.0, 1.0)]);
    }

    #[test]
    fn no_points_give_no_series() {
        assert_eq!(group_series(&[]).expect("empty is valid"), Vec::new());
    }

    #[test]
    fn invalid_points_are_expression_errors() {
        let cases = [
            json!(5),
            json!({"y": 1}),
            json!({"x": 1}),
            json!({"x": "one", "y": 1}),
            json!({"x": 1, "y": null}),
            json!({"x": 1, "y": 1, "series": 3}),
        ];
        for case in cases {
            let error = group_series(std::slice::from_ref(&case)).expect_err("invalid point");
            assert_eq!(error.code, ErrorCode::ExpressionError, "{case}");
        }
    }
}
