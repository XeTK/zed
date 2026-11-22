//! Chart geometry in chart-local pixels, with the origin at the top left. The x axis runs left
//! to right and the y axis bottom to top. Everything here is pure, so the frame can test it
//! without a window.

use crate::charts::format::{Format, format_value};
use crate::charts::scale::{BandScale, LinearScale};
use crate::charts::{Point, Series};
use crate::error::ProtocolError;

/// Space around the plot for tick labels and the legend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Margins {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

/// The rectangle the data is drawn in. Its width and height are never negative.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotArea {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl PlotArea {
    pub fn new(size: (f64, f64), margins: Margins) -> Self {
        PlotArea {
            left: margins.left,
            top: margins.top,
            width: (size.0 - margins.left - margins.right).max(0.0),
            height: (size.1 - margins.top - margins.bottom).max(0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartScales {
    pub x: LinearScale,
    pub y: LinearScale,
}

impl ChartScales {
    /// Fits both axes to the data. With no points, both axes cover 0 to 1.
    pub fn fit(series: &[Series], plot: PlotArea) -> Self {
        Self::fit_to(series, plot, false)
    }

    /// Like `fit`, but the y axis always reaches zero, so areas fill from the zero line.
    pub fn fit_from_zero(series: &[Series], plot: PlotArea) -> Self {
        Self::fit_to(series, plot, true)
    }

    fn fit_to(series: &[Series], plot: PlotArea, include_zero: bool) -> Self {
        let ((x_low, x_high), (mut y_low, mut y_high)) = extent(series);
        if include_zero {
            y_low = y_low.min(0.0);
            y_high = y_high.max(0.0);
        }
        ChartScales {
            x: LinearScale {
                domain: (x_low, x_high),
                range: (plot.left, plot.left + plot.width),
            },
            y: LinearScale {
                domain: (y_low, y_high),
                range: (plot.top + plot.height, plot.top),
            },
        }
    }

    pub fn project(&self, point: &Point) -> (f64, f64) {
        (self.x.map(point.x), self.y.map(point.y))
    }
}

/// The pixel position of every point, grouped by series in the same order as `series`.
pub fn positions(series: &[Series], scales: &ChartScales) -> Vec<Vec<(f64, f64)>> {
    series
        .iter()
        .map(|found| {
            found
                .points
                .iter()
                .map(|point| scales.project(point))
                .collect()
        })
        .collect()
}

fn extent(series: &[Series]) -> ((f64, f64), (f64, f64)) {
    let (x_low, x_high, y_low, y_high) = series.iter().flat_map(|found| found.points.iter()).fold(
        (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ),
        |(x_low, x_high, y_low, y_high), point| {
            (
                x_low.min(point.x),
                x_high.max(point.x),
                y_low.min(point.y),
                y_high.max(point.y),
            )
        },
    );
    if x_low > x_high {
        ((0.0, 1.0), (0.0, 1.0))
    } else {
        ((x_low, x_high), (y_low, y_high))
    }
}

/// A tick on an axis: where it sits in chart-local pixels, and its formatted value.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub position: f64,
    pub label: String,
}

/// Round ticks along `scale`, about `count` of them, each formatted with `format`.
pub fn ticks(
    scale: &LinearScale,
    count: usize,
    format: &Format,
) -> Result<Vec<Tick>, ProtocolError> {
    scale
        .nice_ticks(count)
        .into_iter()
        .map(|value| {
            Ok(Tick {
                position: scale.map(value),
                label: format_value(value, format)?,
            })
        })
        .collect()
}

/// The point nearest to `cursor` within `radius` pixels, as (series index, point index). Ties go
/// to the earlier series and point.
pub fn nearest_point(
    positions: &[Vec<(f64, f64)>],
    cursor: (f64, f64),
    radius: f64,
) -> Option<(usize, usize)> {
    let mut nearest: Option<((usize, usize), f64)> = None;
    for (series_index, series) in positions.iter().enumerate() {
        for (point_index, (x, y)) in series.iter().enumerate() {
            let distance = (x - cursor.0).hypot(y - cursor.1);
            if distance <= radius && nearest.is_none_or(|(_, best)| distance < best) {
                nearest = Some(((series_index, point_index), distance));
            }
        }
    }
    nearest.map(|(index, _)| index)
}

/// The number of ticks asked for on a value axis.
pub const TICK_COUNT: usize = 5;
const BAR_PADDING: f64 = 0.2;

/// The axis the categories of a bar chart run along. The bars grow along the other one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Orientation {
    Vertical,
    Horizontal,
}

/// A bar in chart-local pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// What a bar chart draws. `positions` holds the end of each bar, for hit testing.
#[derive(Clone, Debug, PartialEq)]
pub struct BarLayout {
    pub bars: Vec<Vec<Bar>>,
    pub positions: Vec<Vec<(f64, f64)>>,
    pub category_ticks: Vec<Tick>,
    pub value_ticks: Vec<Tick>,
}

/// Lays out bars for `series`, whose `x` values are indexes into `labels`. Series sit side by
/// side in each category, or on each other when `stacked`. Every bar starts at zero, or at the
/// total of the series below it when stacked.
pub fn bar_layout(
    series: &[Series],
    labels: &[String],
    plot: PlotArea,
    orientation: Orientation,
    stacked: bool,
    format: &Format,
) -> Result<BarLayout, ProtocolError> {
    let (category_range, value_range) = match orientation {
        Orientation::Vertical => (
            (plot.left, plot.left + plot.width),
            (plot.top + plot.height, plot.top),
        ),
        Orientation::Horizontal => (
            (plot.top, plot.top + plot.height),
            (plot.left, plot.left + plot.width),
        ),
    };
    let band = BandScale {
        count: labels.len(),
        range: category_range,
        padding: BAR_PADDING,
    };
    let value = value_scale(series, value_range);
    let mut bars = Vec::with_capacity(series.len());
    let mut positions = Vec::with_capacity(series.len());
    for (series_index, found) in series.iter().enumerate() {
        let mut series_bars = Vec::with_capacity(found.points.len());
        let mut series_positions = Vec::with_capacity(found.points.len());
        for point in &found.points {
            let Some(band_start) = band.band_start(point.x as usize) else {
                continue;
            };
            let (span_start, span_width) = if stacked {
                (band_start, band.band_width())
            } else {
                let slot = band.band_width() / series.len() as f64;
                (band_start + slot * series_index as f64, slot)
            };
            let base = if stacked {
                stacked_base(series, series_index, point.x)
            } else {
                0.0
            };
            let from = value.map(base);
            let to = value.map(point.y);
            let bar = match orientation {
                Orientation::Vertical => Bar {
                    left: span_start,
                    top: from.min(to),
                    width: span_width,
                    height: (to - from).abs(),
                },
                Orientation::Horizontal => Bar {
                    left: from.min(to),
                    top: span_start,
                    width: (to - from).abs(),
                    height: span_width,
                },
            };
            let end = match orientation {
                Orientation::Vertical => (bar.left + bar.width / 2.0, bar.top),
                Orientation::Horizontal => (bar.left + bar.width, bar.top + bar.height / 2.0),
            };
            series_bars.push(bar);
            series_positions.push(end);
        }
        bars.push(series_bars);
        positions.push(series_positions);
    }
    let category_ticks = labels
        .iter()
        .enumerate()
        .filter_map(|(index, label)| {
            band.band_start(index).map(|start| Tick {
                position: start + band.band_width() / 2.0,
                label: label.clone(),
            })
        })
        .collect();
    Ok(BarLayout {
        bars,
        positions,
        category_ticks,
        value_ticks: ticks(&value, TICK_COUNT, format)?,
    })
}

/// The value axis of a bar chart: from zero to the largest value, mapped onto `range`.
fn value_scale(series: &[Series], range: (f64, f64)) -> LinearScale {
    let ((_, _), (low, high)) = extent(series);
    LinearScale {
        domain: (low.min(0.0), high.max(0.0)),
        range,
    }
}

/// The total of the series below `series_index` at `x`, where a stacked bar starts. Stacking
/// makes each point the running total, so the last earlier series at `x` holds the total.
fn stacked_base(series: &[Series], series_index: usize, x: f64) -> f64 {
    series
        .iter()
        .take(series_index)
        .filter_map(|found| found.points.iter().find(|point| point.x == x))
        .map(|point| point.y)
        .next_back()
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(name: &str, points: &[(f64, f64)]) -> Series {
        Series {
            name: name.into(),
            points: points.iter().map(|(x, y)| Point { x: *x, y: *y }).collect(),
        }
    }

    fn plot() -> PlotArea {
        PlotArea {
            left: 40.0,
            top: 10.0,
            width: 200.0,
            height: 100.0,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} is not close to {expected}"
        );
    }

    #[test]
    fn plot_area_is_the_size_less_the_margins_and_never_negative() {
        let margins = Margins {
            left: 40.0,
            right: 10.0,
            top: 5.0,
            bottom: 20.0,
        };
        let area = PlotArea::new((300.0, 200.0), margins);
        assert_eq!(area.left, 40.0);
        assert_eq!(area.top, 5.0);
        assert_eq!(area.width, 250.0);
        assert_eq!(area.height, 175.0);
        let cramped = PlotArea::new((10.0, f64::NAN), margins);
        assert_eq!(cramped.width, 0.0);
        assert_eq!(cramped.height, 0.0);
    }

    #[test]
    fn the_y_axis_runs_bottom_to_top() {
        let data = [series("a", &[(0.0, 0.0), (10.0, 10.0)])];
        let scales = ChartScales::fit(&data, plot());
        assert_eq!(scales.project(&Point { x: 0.0, y: 0.0 }), (40.0, 110.0));
        assert_eq!(scales.project(&Point { x: 10.0, y: 10.0 }), (240.0, 10.0));
    }

    #[test]
    fn a_single_point_sits_in_the_middle_of_the_plot() {
        let data = [series("a", &[(5.0, 5.0)])];
        let scales = ChartScales::fit(&data, plot());
        assert_eq!(scales.project(&Point { x: 5.0, y: 5.0 }), (140.0, 60.0));
    }

    #[test]
    fn no_points_fit_both_axes_to_zero_to_one() {
        let scales = ChartScales::fit(&[], plot());
        assert_eq!(scales.x.domain, (0.0, 1.0));
        assert_eq!(scales.y.domain, (0.0, 1.0));
        let (x, y) = scales.project(&Point { x: 0.5, y: 0.5 });
        assert!(x.is_finite() && y.is_finite());
    }

    fn bar_plot() -> PlotArea {
        PlotArea {
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 100.0,
        }
    }

    fn assert_bar(actual: Bar, left: f64, top: f64, width: f64, height: f64) {
        for (actual, expected) in [
            (actual.left, left),
            (actual.top, top),
            (actual.width, width),
            (actual.height, height),
        ] {
            assert_close(actual, expected);
        }
    }

    #[test]
    fn vertical_bars_sit_side_by_side_in_each_category() {
        let data = [
            series("a", &[(0.0, 10.0), (1.0, 5.0)]),
            series("b", &[(0.0, 4.0)]),
        ];
        let labels = ["tests".to_string(), "docs".to_string()];
        let layout = bar_layout(
            &data,
            &labels,
            bar_plot(),
            Orientation::Vertical,
            false,
            &Format::Number,
        )
        .expect("valid bars");
        assert_bar(layout.bars[0][0], 5.0, 0.0, 20.0, 100.0);
        assert_bar(layout.bars[1][0], 25.0, 60.0, 20.0, 40.0);
        assert_eq!(layout.bars[0].len(), 2);
        assert_eq!(layout.category_ticks.len(), 2);
        assert_close(layout.category_ticks[0].position, 25.0);
        assert_close(layout.category_ticks[1].position, 75.0);
        assert_eq!(layout.category_ticks[1].label, "docs");
    }

    #[test]
    fn stacked_bars_start_where_the_series_below_them_end() {
        let data = [series("a", &[(0.0, 10.0)]), series("b", &[(0.0, 14.0)])];
        let labels = ["tests".to_string()];
        let layout = bar_layout(
            &data,
            &labels,
            bar_plot(),
            Orientation::Vertical,
            true,
            &Format::Number,
        )
        .expect("valid bars");
        let tenth = 100.0 * 10.0 / 14.0;
        assert_bar(layout.bars[0][0], 10.0, 100.0 - tenth, 80.0, tenth);
        assert_bar(layout.bars[1][0], 10.0, 0.0, 80.0, 100.0 * 4.0 / 14.0);
    }

    #[test]
    fn horizontal_bars_grow_from_the_left_and_stack_down_the_categories() {
        let data = [series("a", &[(0.0, 10.0)])];
        let labels = ["tests".to_string()];
        let layout = bar_layout(
            &data,
            &labels,
            bar_plot(),
            Orientation::Horizontal,
            false,
            &Format::Number,
        )
        .expect("valid bars");
        assert_bar(layout.bars[0][0], 0.0, 10.0, 100.0, 80.0);
        assert_close(layout.category_ticks[0].position, 50.0);
        assert_eq!(layout.value_ticks[0].label, "0");
    }

    #[test]
    fn a_bar_end_is_the_hover_point() {
        let data = [series("a", &[(0.0, 10.0)])];
        let labels = ["tests".to_string()];
        let vertical = bar_layout(
            &data,
            &labels,
            bar_plot(),
            Orientation::Vertical,
            false,
            &Format::Number,
        )
        .expect("valid bars");
        assert_eq!(vertical.positions[0], vec![(50.0, 0.0)]);
        let horizontal = bar_layout(
            &data,
            &labels,
            bar_plot(),
            Orientation::Horizontal,
            false,
            &Format::Number,
        )
        .expect("valid bars");
        assert_eq!(horizontal.positions[0], vec![(100.0, 50.0)]);
    }

    #[test]
    fn a_point_outside_the_labels_draws_no_bar() {
        let data = [series("a", &[(3.0, 10.0)])];
        let labels = ["tests".to_string()];
        let layout = bar_layout(
            &data,
            &labels,
            bar_plot(),
            Orientation::Vertical,
            false,
            &Format::Number,
        )
        .expect("valid bars");
        assert!(layout.bars[0].is_empty());
    }

    #[test]
    fn zero_based_scales_reach_zero_even_when_the_data_does_not() {
        let data = [series("a", &[(0.0, 5.0), (10.0, 10.0)])];
        assert_eq!(ChartScales::fit(&data, plot()).y.domain, (5.0, 10.0));
        assert_eq!(
            ChartScales::fit_from_zero(&data, plot()).y.domain,
            (0.0, 10.0)
        );
    }

    #[test]
    fn positions_keep_the_series_grouping() {
        let data = [
            series("a", &[(0.0, 0.0)]),
            series("b", &[(10.0, 10.0), (5.0, 5.0)]),
        ];
        let scales = ChartScales::fit(&data, plot());
        let grouped = positions(&data, &scales);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0], vec![(40.0, 110.0)]);
        assert_eq!(grouped[1].len(), 2);
    }

    #[test]
    fn ticks_sit_inside_the_plot_and_carry_their_labels() {
        let scale = LinearScale {
            domain: (0.0, 10.0),
            range: (40.0, 240.0),
        };
        let labels = ticks(&scale, 5, &Format::Number).expect("valid ticks");
        assert_eq!(labels.len(), 6);
        let first = &labels[0];
        assert_close(first.position, 40.0);
        assert_eq!(first.label, "0");
        assert_close(labels[5].position, 240.0);
        assert_eq!(labels[5].label, "10");
    }

    #[test]
    fn tick_labels_use_the_format() {
        let scale = LinearScale {
            domain: (0.0, 2000.0),
            range: (0.0, 100.0),
        };
        let labels = ticks(&scale, 4, &Format::Compact).expect("valid ticks");
        let text: Vec<&str> = labels.iter().map(|tick| tick.label.as_str()).collect();
        assert_eq!(text, ["0", "500", "1k", "1.5k", "2k"]);
    }

    #[test]
    fn a_bad_currency_code_is_an_error_not_a_label() {
        let scale = LinearScale {
            domain: (0.0, 10.0),
            range: (0.0, 1.0),
        };
        assert!(ticks(&scale, 5, &Format::Currency("usd".into())).is_err());
    }

    #[test]
    fn the_nearest_point_within_reach_is_hit() {
        let positions = [vec![(0.0, 0.0), (10.0, 10.0)], vec![(4.0, 4.0)]];
        assert_eq!(nearest_point(&positions, (3.0, 3.0), 5.0), Some((1, 0)));
        assert_eq!(nearest_point(&positions, (9.0, 9.0), 5.0), Some((0, 1)));
    }

    #[test]
    fn nothing_is_hit_outside_the_radius_or_with_no_points() {
        let positions = [vec![(0.0, 0.0)]];
        assert_eq!(nearest_point(&positions, (30.0, 40.0), 10.0), None);
        assert_eq!(nearest_point(&[], (0.0, 0.0), 10.0), None);
        assert_eq!(nearest_point(&[vec![]], (0.0, 0.0), 10.0), None);
    }

    #[test]
    fn a_tie_goes_to_the_earlier_point() {
        let positions = [vec![(0.0, 0.0)], vec![(2.0, 0.0)]];
        assert_eq!(nearest_point(&positions, (1.0, 0.0), 5.0), Some((0, 0)));
    }

    #[test]
    fn a_non_finite_cursor_hits_nothing() {
        let positions = [vec![(0.0, 0.0)]];
        assert_eq!(nearest_point(&positions, (f64::NAN, 0.0), 10.0), None);
        assert_eq!(nearest_point(&positions, (0.0, 0.0), f64::NAN), None);
    }

    #[test]
    fn scenario_the_hovered_point_is_the_nearest_one_within_reach() {
        let positions = [vec![(0.0, 0.0), (100.0, 0.0)]];
        assert_eq!(nearest_point(&positions, (100.0, 3.0), 10.0), Some((0, 1)));
        assert_eq!(nearest_point(&positions, (50.0, 50.0), 10.0), None);
    }

    #[test]
    fn scenario_axis_labels_are_formatted_round_numbers() {
        let scale = LinearScale {
            domain: (-3.0, 7.0),
            range: (0.0, 100.0),
        };
        let labels = ticks(&scale, 5, &Format::Number).expect("valid ticks");
        let text: Vec<&str> = labels.iter().map(|tick| tick.label.as_str()).collect();
        assert_eq!(text, ["-2", "0", "2", "4", "6"]);
    }
}
