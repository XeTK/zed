//! `Heatmap` cells, grouped into a grid of categories and shaded by value. The component's
//! props and rendering follow in a later slice.

use serde_json::Value;

use crate::binding::{expression_error, kind};
use crate::charts::category_label;
use crate::error::ProtocolError;
use crate::formatting::number_argument;

/// The distinct `x` labels (columns) and `y` labels (rows), each in order of first appearance.
/// `values[row][column]` is `None` where no point was given. A repeated `x` and `y` keeps the
/// last value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeatGrid {
    pub columns: Vec<String>,
    pub rows: Vec<String>,
    values: Vec<Vec<Option<f64>>>,
}

impl HeatGrid {
    pub fn value(&self, row: usize, column: usize) -> Option<f64> {
        self.values.get(row)?.get(column).copied().flatten()
    }

    /// The largest value, or 0 when no value is above zero. Negative values are not shaded, so
    /// they do not count towards the largest.
    pub fn largest(&self) -> f64 {
        self.values
            .iter()
            .flatten()
            .flatten()
            .copied()
            .fold(0.0, f64::max)
    }
}

pub fn group_heat_cells(data: &[Value]) -> Result<HeatGrid, ProtocolError> {
    let mut grid = HeatGrid::default();
    let mut cells = Vec::with_capacity(data.len());
    for item in data {
        let Value::Object(fields) = item else {
            return Err(expression_error(format!(
                "a heatmap cell must be an object, found {}",
                kind(item)
            )));
        };
        let column = position_of(&mut grid.columns, category_label(fields, "x")?);
        let row = position_of(&mut grid.rows, category_label(fields, "y")?);
        cells.push((row, column, number_argument(fields, "value")?));
    }
    grid.values = vec![vec![None; grid.columns.len()]; grid.rows.len()];
    for (row, column, value) in cells {
        if let Some(slot) = grid
            .values
            .get_mut(row)
            .and_then(|found| found.get_mut(column))
        {
            *slot = Some(value);
        }
    }
    Ok(grid)
}

fn position_of(labels: &mut Vec<String>, label: String) -> usize {
    match labels.iter().position(|found| *found == label) {
        Some(index) => index,
        None => {
            labels.push(label);
            labels.len() - 1
        }
    }
}

/// How strongly a cell is shaded, from 0 (the background) to 1 (the full error colour). Zero,
/// negative and non-finite values, and a grid with nothing above zero, are not shaded, so the
/// division never sees a zero or negative largest value.
pub fn heat_fraction(value: f64, largest: f64) -> f32 {
    if value <= 0.0 || !value.is_finite() || largest <= 0.0 || !largest.is_finite() {
        return 0.0;
    }
    (value / largest).min(1.0) as f32
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::error::ErrorCode;

    fn cell(x: &str, y: &str, value: Value) -> Value {
        json!({"x": x, "y": y, "value": value})
    }

    #[test]
    fn scenario_cells_take_their_columns_and_rows_in_order_of_first_appearance() {
        let grid = group_heat_cells(&[
            cell("00", "Mon", json!(0)),
            cell("04", "Mon", json!(2)),
            cell("00", "Tue", json!(5)),
            cell("00", "Mon", json!(3)),
        ])
        .expect("valid cells");
        assert_eq!(grid.columns, ["00", "04"]);
        assert_eq!(grid.rows, ["Mon", "Tue"]);
        assert_eq!(grid.value(0, 0), Some(3.0));
        assert_eq!(grid.value(0, 1), Some(2.0));
        assert_eq!(grid.value(1, 0), Some(5.0));
        assert_eq!(grid.value(1, 1), None);
        assert_eq!(grid.value(2, 0), None);
    }

    #[test]
    fn numeric_labels_are_categories_too() {
        let grid = group_heat_cells(&[json!({"x": 2024, "y": 1, "value": 1})]).expect("valid");
        assert_eq!(grid.columns, ["2024"]);
        assert_eq!(grid.rows, ["1"]);
    }

    #[test]
    fn invalid_heatmap_cells_are_expression_errors() {
        let cases = [
            json!(5),
            json!({"y": "Mon", "value": 1}),
            json!({"x": "00", "value": 1}),
            json!({"x": "00", "y": "Mon"}),
            json!({"x": "00", "y": "Mon", "value": "hot"}),
        ];
        for case in cases {
            let error = group_heat_cells(std::slice::from_ref(&case)).expect_err("invalid cell");
            assert_eq!(error.code, ErrorCode::ExpressionError, "{case}");
        }
    }

    #[test]
    fn scenario_a_zero_or_negative_value_is_not_shaded() {
        assert_eq!(heat_fraction(0.0, 4.0), 0.0);
        assert_eq!(heat_fraction(-3.0, 4.0), 0.0);
        assert_eq!(heat_fraction(f64::NAN, 4.0), 0.0);
        let grid = group_heat_cells(&[cell("00", "Mon", json!(-3)), cell("04", "Mon", json!(0))])
            .expect("valid cells");
        assert_eq!(grid.largest(), 0.0);
        assert_eq!(heat_fraction(-3.0, grid.largest()), 0.0);
    }

    #[test]
    fn scenario_a_heatmap_with_every_value_zero_or_a_single_cell_does_not_divide_by_zero() {
        assert_eq!(heat_fraction(0.0, 0.0), 0.0);
        assert_eq!(heat_fraction(2.0, 0.0), 0.0);
        assert_eq!(heat_fraction(2.0, f64::INFINITY), 0.0);
        let zeros = group_heat_cells(&[cell("00", "Mon", json!(0))]).expect("valid cells");
        assert_eq!(zeros.largest(), 0.0);
        let single = group_heat_cells(&[cell("00", "Mon", json!(5))]).expect("valid cells");
        assert_eq!(heat_fraction(5.0, single.largest()), 1.0);
    }

    #[test]
    fn scenario_a_heatmap_cell_is_shaded_in_proportion_to_its_share_of_the_largest_value() {
        assert_eq!(heat_fraction(1.0, 4.0), 0.25);
        assert_eq!(heat_fraction(2.0, 4.0), 0.5);
        assert_eq!(heat_fraction(4.0, 4.0), 1.0);
        assert_eq!(heat_fraction(9.0, 4.0), 1.0);
        let grid = group_heat_cells(&[cell("00", "Mon", json!(1)), cell("04", "Mon", json!(4))])
            .expect("valid cells");
        assert_eq!(grid.largest(), 4.0);
    }
}
