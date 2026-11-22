//! Shared chart core: scales, number formats, series palettes and drawing helpers.

pub mod axis;
pub mod format;
pub mod frame;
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
