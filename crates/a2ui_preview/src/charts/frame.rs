//! The chart view. It draws the grid, axes, tick labels and series lines, a legend, and a
//! tooltip for the point under the cursor. Geometry is built when the data changes, and the
//! line paths are built when the chart's bounds change, not on every frame.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, MouseMoveEvent, Path, Pixels, Point, Render, Window, canvas, point, px,
    size,
};
use serde_json::Value;
use ui::Tooltip;
use ui::prelude::*;

use crate::charts::Series;
use crate::charts::axis::{ChartScales, Margins, PlotArea, Tick, nearest_point, positions, ticks};
use crate::charts::format::{Format, format_value};
use crate::charts::group_series;
use crate::charts::paint::{paint_rect, polyline_path};
use crate::charts::palette::series_palette;
use crate::error::ProtocolError;

const MARGINS: Margins = Margins {
    left: 48.0,
    right: 12.0,
    top: 12.0,
    bottom: 28.0,
};
const TICK_COUNT: usize = 5;
const HOVER_RADIUS: f64 = 12.0;
const LINE_WIDTH: f32 = 2.0;
const RULE_WIDTH: f32 = 1.0;

/// Everything derived from the data and the chart size. Built once for each set of data.
struct ChartGeometry {
    series: Vec<Series>,
    size: (f64, f64),
    format: Format,
    plot: PlotArea,
    positions: Vec<Vec<(f64, f64)>>,
    x_ticks: Vec<Tick>,
    y_ticks: Vec<Tick>,
    lines: RefCell<Option<CachedLines>>,
}

/// The series lines as paths in window coordinates, built for the bounds they were painted into.
struct CachedLines {
    bounds: Bounds<Pixels>,
    paths: Vec<(usize, Path<Pixels>)>,
}

impl ChartGeometry {
    fn new(data: &[Value], size: (f64, f64), format: Format) -> Result<Self, ProtocolError> {
        let series = group_series(data)?;
        let plot = PlotArea::new(size, MARGINS);
        let scales = ChartScales::fit(&series, plot);
        let positions = positions(&series, &scales);
        let x_ticks = ticks(&scales.x, TICK_COUNT, &format)?;
        let y_ticks = ticks(&scales.y, TICK_COUNT, &format)?;
        Ok(Self {
            series,
            size,
            format,
            plot,
            positions,
            x_ticks,
            y_ticks,
            lines: RefCell::new(None),
        })
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        self.paint_grid(bounds, window, cx);
        let mut lines = self.lines.borrow_mut();
        let stale = lines.as_ref().is_none_or(|cached| cached.bounds != bounds);
        if stale {
            *lines = Some(CachedLines {
                bounds,
                paths: self.build_lines(bounds),
            });
        }
        if let Some(cached) = lines.as_ref() {
            for (series_index, path) in &cached.paths {
                window.paint_path(path.clone(), series_palette(cx, *series_index));
            }
        }
    }

    fn build_lines(&self, bounds: Bounds<Pixels>) -> Vec<(usize, Path<Pixels>)> {
        self.positions
            .iter()
            .enumerate()
            .filter_map(|(series_index, series_positions)| {
                let points: Vec<Point<Pixels>> = series_positions
                    .iter()
                    .map(|(x, y)| {
                        point(
                            bounds.origin.x + px(*x as f32),
                            bounds.origin.y + px(*y as f32),
                        )
                    })
                    .collect();
                polyline_path(&points, px(LINE_WIDTH)).map(|path| (series_index, path))
            })
            .collect()
    }

    fn paint_grid(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
        let grid = cx.theme().colors().border_variant;
        let rule = cx.theme().colors().border;
        let plot = self.plot;
        let origin = bounds.origin;
        for tick in &self.y_ticks {
            paint_rect(
                window,
                Bounds::new(
                    point(
                        origin.x + px(plot.left as f32),
                        origin.y + px(tick.position as f32),
                    ),
                    size(px(plot.width as f32), px(RULE_WIDTH)),
                ),
                grid,
            );
        }
        for tick in &self.x_ticks {
            paint_rect(
                window,
                Bounds::new(
                    point(
                        origin.x + px(tick.position as f32),
                        origin.y + px(plot.top as f32),
                    ),
                    size(px(RULE_WIDTH), px(plot.height as f32)),
                ),
                grid,
            );
        }
        let bottom = (plot.top + plot.height) as f32;
        paint_rect(
            window,
            Bounds::new(
                point(origin.x + px(plot.left as f32), origin.y + px(bottom)),
                size(px(plot.width as f32), px(RULE_WIDTH)),
            ),
            rule,
        );
        paint_rect(
            window,
            Bounds::new(
                point(
                    origin.x + px(plot.left as f32),
                    origin.y + px(plot.top as f32),
                ),
                size(px(RULE_WIDTH), px(plot.height as f32)),
            ),
            rule,
        );
    }
}

pub struct ChartFrame {
    geometry: Rc<ChartGeometry>,
    hovered: Option<(usize, usize)>,
}

impl ChartFrame {
    pub fn new(data: &[Value], size: (f64, f64), format: Format) -> Result<Self, ProtocolError> {
        Ok(Self {
            geometry: Rc::new(ChartGeometry::new(data, size, format)?),
            hovered: None,
        })
    }

    /// Replaces the data and rebuilds the geometry. The chart keeps its size.
    pub fn set_data(&mut self, data: &[Value], format: Format) -> Result<(), ProtocolError> {
        let size = self.geometry.size;
        self.geometry = Rc::new(ChartGeometry::new(data, size, format)?);
        self.hovered = None;
        Ok(())
    }

    /// The (series index, point index) under the cursor, if any.
    pub fn hovered(&self) -> Option<(usize, usize)> {
        self.hovered
    }

    fn hover_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(origin) = self
            .geometry
            .lines
            .borrow()
            .as_ref()
            .map(|cached| cached.bounds.origin)
        else {
            return;
        };
        let cursor = (
            f64::from(f32::from(position.x - origin.x)),
            f64::from(f32::from(position.y - origin.y)),
        );
        let hovered = nearest_point(&self.geometry.positions, cursor, HOVER_RADIUS);
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    fn tooltip_text(&self, (series_index, point_index): (usize, usize)) -> Option<String> {
        let series = self.geometry.series.get(series_index)?;
        let chart_point = series.points.get(point_index)?;
        let format = &self.geometry.format;
        let x =
            format_value(chart_point.x, &Format::Number).unwrap_or_else(|error| error.to_string());
        let y = format_value(chart_point.y, format).unwrap_or_else(|error| error.to_string());
        let name = if series.name.is_empty() {
            "Value"
        } else {
            series.name.as_str()
        };
        Some(format!("{name} at {x}: {y}"))
    }
}

impl Render for ChartFrame {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let geometry = self.geometry.clone();
        let legend = h_flex()
            .gap_2()
            .children(geometry.series.iter().enumerate().map(|(index, series)| {
                let name = if series.name.is_empty() {
                    "Value".to_string()
                } else {
                    series.name.clone()
                };
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(8.))
                            .rounded_sm()
                            .bg(series_palette(cx, index)),
                    )
                    .child(Label::new(name).size(LabelSize::Small).color(Color::Muted))
            }));
        let x_labels = geometry.x_ticks.iter().map(|tick| {
            div()
                .absolute()
                .left(px(tick.position as f32))
                .top(px((geometry.plot.top + geometry.plot.height + 6.0) as f32))
                .child(
                    Label::new(tick.label.clone())
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
        });
        let y_labels = geometry.y_ticks.iter().map(|tick| {
            div()
                .absolute()
                .left(px(4.))
                .top(px((tick.position - 8.0) as f32))
                .child(
                    Label::new(tick.label.clone())
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
        });
        let mut chart = div()
            .id("a2ui-chart-frame")
            .relative()
            .w(px(geometry.size.0 as f32))
            .h(px(geometry.size.1 as f32))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.hover_at(event.position, cx);
            }))
            .child(
                canvas(|_, _, _| {}, {
                    let geometry = geometry.clone();
                    move |bounds, _, window, cx| geometry.paint(bounds, window, cx)
                })
                .absolute()
                .size_full(),
            )
            .children(x_labels)
            .children(y_labels);
        if let Some(text) = self.hovered.and_then(|hit| self.tooltip_text(hit)) {
            chart = chart.tooltip(Tooltip::text(text));
        }
        v_flex().gap_2().child(legend).child(chart)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, point, px, size};
    use serde_json::json;

    use super::*;

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    fn two_points() -> Vec<Value> {
        vec![
            json!({"x": 0, "y": 0, "series": "rise"}),
            json!({"x": 10, "y": 10, "series": "rise"}),
        ]
    }

    #[test]
    fn a_point_that_is_not_an_object_is_an_error() {
        assert!(ChartFrame::new(&[json!(5)], (300.0, 200.0), Format::Number).is_err());
    }

    #[test]
    fn set_data_rebuilds_the_geometry_and_keeps_the_size() {
        let mut frame =
            ChartFrame::new(&two_points(), (300.0, 200.0), Format::Number).expect("valid data");
        frame.hovered = Some((0, 1));
        frame
            .set_data(&[json!({"x": 1, "y": 1})], Format::Compact)
            .expect("valid data");
        assert_eq!(frame.geometry.series.len(), 1);
        assert_eq!(frame.geometry.size, (300.0, 200.0));
        assert_eq!(frame.hovered(), None);
        assert!(frame.set_data(&[json!(5)], Format::Number).is_err());
    }

    #[test]
    fn tooltips_name_the_series_and_format_the_values() {
        let frame =
            ChartFrame::new(&two_points(), (300.0, 200.0), Format::Number).expect("valid data");
        assert_eq!(
            frame.tooltip_text((0, 1)),
            Some("rise at 10: 10".to_string())
        );
        assert_eq!(frame.tooltip_text((0, 0)), Some("rise at 0: 0".to_string()));
        assert_eq!(frame.tooltip_text((1, 0)), None);
        assert_eq!(frame.tooltip_text((0, 9)), None);
    }

    #[test]
    fn scenario_the_legend_lists_series_in_first_appearance_order() {
        let data = [
            json!({"x": 1, "y": 1, "series": "b"}),
            json!({"x": 2, "y": 2, "series": "a"}),
            json!({"x": 3, "y": 3, "series": "b"}),
        ];
        let geometry = ChartGeometry::new(&data, (300.0, 200.0), Format::Number).expect("valid");
        let names: Vec<&str> = geometry
            .series
            .iter()
            .map(|series| series.name.as_str())
            .collect();
        assert_eq!(names, ["b", "a"]);
    }

    #[gpui::test]
    fn scenario_hovering_a_point_selects_it_for_the_tooltip(cx: &mut TestAppContext) {
        init(cx);
        let frame = cx.new(|_| {
            ChartFrame::new(&two_points(), (300.0, 200.0), Format::Number).expect("valid data")
        });
        let window = cx.add_empty_window();
        window.draw(
            point(px(0.0), px(0.0)),
            size(px(300.0), px(200.0)),
            |_window, _cx| frame.clone().into_any_element(),
        );
        let origin = frame.read_with(cx, |frame, _| {
            let lines = frame.geometry.lines.borrow();
            let origin = lines.as_ref().map(|cached| cached.bounds.origin);
            origin
        });
        let origin = origin.expect("the chart was painted");
        let top_right = point(origin.x + px(288.0), origin.y + px(12.0));
        frame.update(cx, |frame, cx| frame.hover_at(top_right, cx));
        assert_eq!(
            frame.read_with(cx, |frame, _| frame.hovered()),
            Some((0, 1))
        );
        let far_away = point(origin.x + px(150.0), origin.y + px(100.0));
        frame.update(cx, |frame, cx| frame.hover_at(far_away, cx));
        assert_eq!(frame.read_with(cx, |frame, _| frame.hovered()), None);
    }

    #[gpui::test]
    fn scenario_a_chart_with_no_data_still_draws_its_frame(cx: &mut TestAppContext) {
        init(cx);
        let frame = cx.new(|_| {
            ChartFrame::new(&[], (300.0, 200.0), Format::Number).expect("no data is valid")
        });
        let window = cx.add_empty_window();
        window.draw(
            point(px(0.0), px(0.0)),
            size(px(300.0), px(200.0)),
            |_window, _cx| frame.clone().into_any_element(),
        );
        assert_eq!(frame.read_with(cx, |frame, _| frame.hovered()), None);
    }
}
