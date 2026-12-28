//! The chart view. It draws the grid, axes, tick labels, series lines or areas, a legend when
//! there is more than one series, and a tooltip for the point under the cursor. Geometry is built
//! from the data, in plot units, when the data changes. Each paint maps it to the pixels of the
//! bounds the chart is given, and the marks are rebuilt only when those bounds change.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementId, EntityId, MouseMoveEvent, Path, Pixels,
    Point, Render, Window, canvas, point, px, relative, size,
};
use serde_json::Value;
use ui::Tooltip;
use ui::prelude::*;

use crate::charts::Series;
use crate::charts::axis::{
    Bar, ChartScales, Margins, Orientation, PlotArea, TICK_COUNT, Tick, bar_layout, nearest_point,
    positions, ticks,
};
use crate::charts::format::{Format, format_value};
use crate::charts::paint::{area_path, paint_rect, polyline_path, smooth_line_path};
use crate::charts::palette::series_palette;
use crate::charts::scale::LinearScale;
use crate::charts::{group_categories, group_points, stack_series};
use crate::error::ProtocolError;

const MARGINS: Margins = Margins {
    left: 48.0,
    right: 12.0,
    top: 12.0,
    bottom: 28.0,
};
const NO_MARGINS: Margins = Margins {
    left: 0.0,
    right: 0.0,
    top: 0.0,
    bottom: 0.0,
};
/// The whole plot, in plot units. Geometry is built against it, and mapped to pixels on paint.
const UNIT_PLOT: PlotArea = PlotArea {
    left: 0.0,
    top: 0.0,
    width: 1.0,
    height: 1.0,
};
const LABEL_CHARACTER_WIDTH: f64 = 6.5;
const LABEL_GAP: f64 = 4.0;
const LABEL_HEIGHT: f64 = 16.0;
const MAX_CATEGORY_MARGIN: f64 = 200.0;
const HOVER_RADIUS: f64 = 12.0;
const LINE_WIDTH: f32 = 2.0;
const RULE_WIDTH: f32 = 1.0;
const AREA_OPACITY: f32 = 0.25;

/// How consecutive points of a series are joined.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Curve {
    #[default]
    Linear,
    /// A monotone cubic, so the line never overshoots between two points.
    Smooth,
}

/// What the chart draws. `annotated` adds the axes, tick labels, legend and tooltip. A sparkline
/// turns it off, so the series fills the whole frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameOptions {
    pub curve: Curve,
    /// Fills the area between each series and the zero line under it.
    pub area: bool,
    /// Adds each series to the total of the series before it.
    pub stacked: bool,
    /// Appended to tooltip values, for example "min".
    pub unit: Option<String>,
    pub annotated: bool,
    /// Draws bars instead of lines. The `x` of each point names its category.
    pub bar: Option<Orientation>,
    /// The width in pixels. `None` fills the width the chart is given.
    pub width: Option<f64>,
}

impl Default for FrameOptions {
    fn default() -> Self {
        Self {
            curve: Curve::Linear,
            area: false,
            stacked: false,
            unit: None,
            annotated: true,
            bar: None,
            width: None,
        }
    }
}

/// Space for the category names of a horizontal bar chart, which run down the left side.
fn margins_for(options: &FrameOptions, labels: &[String]) -> Margins {
    if !options.annotated {
        return NO_MARGINS;
    }
    if options.bar == Some(Orientation::Horizontal) {
        let longest = labels
            .iter()
            .map(|label| label.chars().count())
            .max()
            .unwrap_or(0);
        let left = (longest as f64 * LABEL_CHARACTER_WIDTH + MARGINS.left / 4.0)
            .clamp(MARGINS.left, MAX_CATEGORY_MARGIN);
        return Margins { left, ..MARGINS };
    }
    MARGINS
}

/// One tick per category, each at its index on `scale`.
fn category_ticks(labels: &[String], scale: &LinearScale) -> Vec<Tick> {
    labels
        .iter()
        .enumerate()
        .map(|(index, label)| Tick {
            position: scale.map(index as f64),
            label: label.clone(),
        })
        .collect()
}

/// The slot of a category label along the x axis, as (left, width) in plot units. Each category
/// gets an equal share of the plot width, so neighbouring labels cannot overlap. Its text is
/// truncated to that share, and the full name is in the tooltip.
pub(crate) fn category_slot(index: usize, count: usize) -> (f32, f32) {
    if count == 0 {
        return (0.0, 1.0);
    }
    let width = 1.0 / count as f32;
    (index as f32 * width, width)
}

/// How far each shown label may extend, in slots: up to the next shown label, or the end.
fn label_spans(shown: &[usize], count: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    shown.iter().enumerate().map(move |(position, &index)| {
        let next = shown.get(position + 1).copied().unwrap_or(count);
        (index, next.saturating_sub(index))
    })
}

/// Which category labels to show when each gets `slot` pixels along the axis and `widths` says
/// how much room each label needs. It shows every n-th label for the smallest n where every
/// shown label fits the room up to the next one, and the last label too when that still fits.
/// Only when not even a single label fits does it return just the first, to be truncated.
pub(crate) fn visible_labels(slot: f64, widths: &[f64]) -> Vec<usize> {
    let count = widths.len();
    let fits = |shown: &[usize]| {
        label_spans(shown, count).all(|(index, span)| {
            widths
                .get(index)
                .is_some_and(|width| width + LABEL_GAP <= span as f64 * slot)
        })
    };
    for stride in 1..=count {
        let shown: Vec<usize> = (0..count).step_by(stride).collect();
        if shown.last().is_some_and(|&last| last + 1 < count) {
            let mut with_last = shown.clone();
            with_last.push(count - 1);
            if fits(&with_last) {
                return with_last;
            }
        }
        if fits(&shown) {
            return shown;
        }
    }
    (0..count.min(1)).collect()
}

/// How the x axis reads each point: as a number, or as the index of a category in `labels`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum XMode {
    Numeric,
    Categories,
}

/// Everything derived from the data. Geometry is in plot units, where each axis runs from 0 to 1
/// with the top left at (0, 0), so it does not depend on the width the chart is given. Paint maps
/// it to pixels, using the bounds it is painted into.
struct ChartGeometry {
    source: Vec<Value>,
    series: Vec<Series>,
    labels: Vec<String>,
    x_mode: XMode,
    height: f64,
    format: Format,
    options: FrameOptions,
    margins: Margins,
    /// Where area fills end, in plot units: the zero line, or the bottom of the plot.
    baseline: f64,
    positions: Vec<Vec<(f64, f64)>>,
    bars: Vec<Vec<Bar>>,
    x_ticks: Vec<Tick>,
    y_ticks: Vec<Tick>,
    marks: RefCell<Option<CachedMarks>>,
    /// Whether the last paint was too narrow to draw. Render reads it to show a note instead
    /// of the axes, because only paint knows the width.
    too_narrow: Cell<bool>,
    /// The category labels the last paint found room for, or `None` before the first paint.
    /// Render reads it for the same reason it reads `too_narrow`.
    shown_labels: RefCell<Option<Vec<usize>>>,
}

/// The paths, bar rectangles and hover points in window coordinates, built for the bounds they
/// were painted into. A repaint with the same bounds reuses them.
struct CachedMarks {
    bounds: Bounds<Pixels>,
    fills: Vec<(usize, Path)>,
    lines: Vec<(usize, Path)>,
    bars: Vec<(usize, Bounds<Pixels>)>,
    /// The hover points in chart-local pixels, in the same order as `positions`.
    points: Vec<Vec<(f64, f64)>>,
}

impl ChartGeometry {
    fn new(
        data: &[Value],
        height: f64,
        format: Format,
        options: FrameOptions,
    ) -> Result<Self, ProtocolError> {
        let (mut series, labels) = match options.bar {
            Some(_) => {
                let categories = group_categories(data)?;
                (categories.series, categories.labels)
            }
            None => {
                let grouped = group_points(data)?;
                (grouped.series, grouped.labels)
            }
        };
        let x_mode = if labels.is_empty() {
            XMode::Numeric
        } else {
            XMode::Categories
        };
        for found in &mut series {
            found
                .points
                .sort_by(|first, second| first.x.total_cmp(&second.x));
        }
        if options.stacked {
            stack_series(&mut series);
        }
        let margins = margins_for(&options, &labels);
        let mut baseline = UNIT_PLOT.top + UNIT_PLOT.height;
        let (mut x_ticks, mut y_ticks, positions, bars) = match options.bar {
            Some(orientation) => {
                let layout = bar_layout(
                    &series,
                    &labels,
                    UNIT_PLOT,
                    orientation,
                    options.stacked,
                    &format,
                )?;
                match orientation {
                    Orientation::Vertical => (
                        layout.category_ticks,
                        layout.value_ticks,
                        layout.positions,
                        layout.bars,
                    ),
                    Orientation::Horizontal => (
                        layout.value_ticks,
                        layout.category_ticks,
                        layout.positions,
                        layout.bars,
                    ),
                }
            }
            None => {
                let mut scales = if options.area {
                    let scales = ChartScales::fit_from_zero(&series, UNIT_PLOT);
                    baseline = scales.y.map(0.0);
                    scales
                } else {
                    ChartScales::fit(&series, UNIT_PLOT)
                };
                if x_mode == XMode::Categories {
                    scales.x = LinearScale::for_categories(labels.len(), scales.x.range);
                }
                let positions = positions(&series, &scales);
                let x_ticks = if x_mode == XMode::Numeric {
                    ticks(&scales.x, TICK_COUNT, &format)?
                } else {
                    category_ticks(&labels, &scales.x)
                };
                let y_ticks = ticks(&scales.y, TICK_COUNT, &format)?;
                (x_ticks, y_ticks, positions, Vec::new())
            }
        };
        if !options.annotated {
            x_ticks.clear();
            y_ticks.clear();
        }
        Ok(Self {
            source: data.to_vec(),
            series,
            labels,
            x_mode,
            height,
            format,
            options,
            margins,
            baseline,
            positions,
            bars,
            x_ticks,
            y_ticks,
            marks: RefCell::new(None),
            too_narrow: Cell::new(false),
            shown_labels: RefCell::new(None),
        })
    }

    /// A chart with no points. It draws its frame and nothing else.
    fn blank(height: f64, options: FrameOptions) -> Self {
        Self {
            source: Vec::new(),
            series: Vec::new(),
            labels: Vec::new(),
            x_mode: XMode::Numeric,
            height,
            format: Format::Number,
            margins: margins_for(&options, &[]),
            options,
            baseline: UNIT_PLOT.top + UNIT_PLOT.height,
            positions: Vec::new(),
            bars: Vec::new(),
            x_ticks: Vec::new(),
            y_ticks: Vec::new(),
            marks: RefCell::new(None),
            too_narrow: Cell::new(false),
            shown_labels: RefCell::new(None),
        }
    }

    /// A legend only helps when several series need telling apart.
    fn shows_legend(&self) -> bool {
        self.options.annotated && self.series.len() > 1
    }

    /// The plot in chart-local pixels for a chart painted into `bounds`.
    fn plot_for(&self, bounds: Bounds<Pixels>) -> PlotArea {
        let width = f64::from(f32::from(bounds.size.width));
        let height = f64::from(f32::from(bounds.size.height));
        PlotArea::new((width, height), self.margins)
    }

    /// Rebuilds the marks when the bounds changed, and reports whether it did. A repaint with
    /// the same bounds keeps the marks, and the hover points with them.
    fn refresh_marks(&self, marks: &mut Option<CachedMarks>, bounds: Bounds<Pixels>) -> bool {
        let stale = marks.as_ref().is_none_or(|cached| cached.bounds != bounds);
        if stale {
            *marks = Some(self.build_marks(bounds, self.plot_for(bounds)));
        }
        stale
    }

    /// A vertical bar needs a pixel of plot width, and any other chart one pixel in all.
    fn is_too_narrow(&self, plot: PlotArea) -> bool {
        let needed = match self.options.bar {
            Some(Orientation::Vertical) => self.bars.iter().map(Vec::len).sum::<usize>().max(1),
            _ => 1,
        };
        self.options.annotated && plot.width < needed as f64
    }

    /// Whether the x axis names categories: vertical bars, and lines or areas with text `x`.
    fn has_x_categories(&self) -> bool {
        self.x_mode == XMode::Categories && self.options.bar != Some(Orientation::Horizontal)
    }

    /// Category labels run along the x axis, or down the y axis of horizontal bars. Widths are
    /// estimated from the character count, as for the left margin.
    fn update_shown_labels(&self, plot: PlotArea, view: EntityId, cx: &mut App) {
        let (slot, widths): (f64, Vec<f64>) = if self.has_x_categories() {
            (
                plot.width / self.x_ticks.len().max(1) as f64,
                self.x_ticks
                    .iter()
                    .map(|tick| tick.label.chars().count() as f64 * LABEL_CHARACTER_WIDTH)
                    .collect(),
            )
        } else if self.options.bar == Some(Orientation::Horizontal) {
            (
                plot.height / self.y_ticks.len().max(1) as f64,
                vec![LABEL_HEIGHT; self.y_ticks.len()],
            )
        } else {
            return;
        };
        let shown = Some(visible_labels(slot, &widths));
        if self.shown_labels.replace(shown.clone()) != shown {
            cx.notify(view);
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, view: EntityId, window: &mut Window, cx: &mut App) {
        let plot = self.plot_for(bounds);
        let too_narrow = self.is_too_narrow(plot);
        if self.too_narrow.replace(too_narrow) != too_narrow {
            cx.notify(view);
        }
        if too_narrow {
            return;
        }
        self.update_shown_labels(plot, view, cx);
        if self.options.annotated {
            self.paint_grid(bounds, plot, window, cx);
        }
        let mut marks = self.marks.borrow_mut();
        self.refresh_marks(&mut marks, bounds);
        if let Some(cached) = marks.as_ref() {
            for (series_index, path) in &cached.fills {
                let fill = series_palette(cx, *series_index).opacity(AREA_OPACITY);
                window.paint_path(path.clone(), fill);
            }
            for (series_index, path) in &cached.lines {
                window.paint_path(path.clone(), series_palette(cx, *series_index));
            }
            for (series_index, rect) in &cached.bars {
                paint_rect(window, *rect, series_palette(cx, *series_index));
            }
        }
    }

    fn build_marks(&self, bounds: Bounds<Pixels>, plot: PlotArea) -> CachedMarks {
        let to_local =
            |(x, y): (f64, f64)| (plot.left + x * plot.width, plot.top + y * plot.height);
        let points: Vec<Vec<(f64, f64)>> = self
            .positions
            .iter()
            .map(|series| series.iter().map(|&position| to_local(position)).collect())
            .collect();
        let bars = self
            .bars
            .iter()
            .enumerate()
            .flat_map(|(series_index, series_bars)| {
                series_bars.iter().map(move |bar| {
                    let origin = point(
                        bounds.origin.x + px((plot.left + bar.left * plot.width) as f32),
                        bounds.origin.y + px((plot.top + bar.top * plot.height) as f32),
                    );
                    let extent = size(
                        px((bar.width * plot.width) as f32),
                        px((bar.height * plot.height) as f32),
                    );
                    (series_index, Bounds::new(origin, extent))
                })
            })
            .collect();
        let mut fills = Vec::new();
        let mut lines = Vec::new();
        if self.options.bar.is_none() {
            let baseline = bounds.origin.y + px((plot.top + self.baseline * plot.height) as f32);
            for (series_index, local) in points.iter().enumerate() {
                let window_points: Vec<Point<Pixels>> = local
                    .iter()
                    .map(|(x, y)| {
                        point(
                            bounds.origin.x + px(*x as f32),
                            bounds.origin.y + px(*y as f32),
                        )
                    })
                    .collect();
                if self.options.area {
                    if let Some(path) = area_path(&window_points, baseline) {
                        fills.push((series_index, path));
                    }
                }
                if let Some(path) = line_path(&window_points, self.options.curve) {
                    lines.push((series_index, path));
                }
            }
        }
        CachedMarks {
            bounds,
            fills,
            lines,
            bars,
            points,
        }
    }

    fn paint_grid(&self, bounds: Bounds<Pixels>, plot: PlotArea, window: &mut Window, cx: &App) {
        let grid = cx.theme().colors().border_variant;
        let rule = cx.theme().colors().border;
        let origin = bounds.origin;
        for tick in &self.y_ticks {
            let y = plot.top + tick.position * plot.height;
            paint_rect(
                window,
                Bounds::new(
                    point(origin.x + px(plot.left as f32), origin.y + px(y as f32)),
                    size(px(plot.width as f32), px(RULE_WIDTH)),
                ),
                grid,
            );
        }
        for tick in &self.x_ticks {
            let x = plot.left + tick.position * plot.width;
            paint_rect(
                window,
                Bounds::new(
                    point(origin.x + px(x as f32), origin.y + px(plot.top as f32)),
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

fn line_path(points: &[Point<Pixels>], curve: Curve) -> Option<Path> {
    match curve {
        Curve::Linear => polyline_path(points, px(LINE_WIDTH)),
        Curve::Smooth => smooth_line_path(points, px(LINE_WIDTH)),
    }
}

fn legend(geometry: &ChartGeometry, cx: &App) -> Div {
    h_flex()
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
        }))
}

pub struct ChartFrame {
    geometry: Rc<ChartGeometry>,
    hovered: Option<(usize, usize)>,
}

impl ChartFrame {
    pub fn new(
        data: &[Value],
        height: f64,
        format: Format,
        options: FrameOptions,
    ) -> Result<Self, ProtocolError> {
        Ok(Self {
            geometry: Rc::new(ChartGeometry::new(data, height, format, options)?),
            hovered: None,
        })
    }

    /// A frame with no data yet. Its geometry is rebuilt by the first `set_data` call.
    pub fn empty(height: f64, options: FrameOptions) -> Self {
        Self {
            geometry: Rc::new(ChartGeometry::blank(height, options)),
            hovered: None,
        }
    }

    /// Replaces the data, height, format and options, and rebuilds the geometry only when one of
    /// them changed. Hover survives a re-render with the same data, because the component
    /// calls this on every render.
    pub fn set_data(
        &mut self,
        data: &[Value],
        height: f64,
        format: Format,
        options: FrameOptions,
    ) -> Result<(), ProtocolError> {
        let unchanged = self.geometry.source == data
            && self.geometry.height == height
            && self.geometry.format == format
            && self.geometry.options == options;
        if unchanged {
            return Ok(());
        }
        self.geometry = Rc::new(ChartGeometry::new(data, height, format, options)?);
        self.hovered = None;
        Ok(())
    }

    /// The (series index, point index) under the cursor, if any.
    pub fn hovered(&self) -> Option<(usize, usize)> {
        self.hovered
    }

    pub fn shows_legend(&self) -> bool {
        self.geometry.shows_legend()
    }

    fn hover_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.geometry.options.annotated || self.geometry.too_narrow.get() {
            return;
        }
        let hovered = {
            let marks = self.geometry.marks.borrow();
            let Some(cached) = marks.as_ref() else {
                return;
            };
            let cursor = (
                f64::from(f32::from(position.x - cached.bounds.origin.x)),
                f64::from(f32::from(position.y - cached.bounds.origin.y)),
            );
            nearest_point(&cached.points, cursor, HOVER_RADIUS)
        };
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    fn tooltip_text(&self, (series_index, point_index): (usize, usize)) -> Option<String> {
        let series = self.geometry.series.get(series_index)?;
        let chart_point = series.points.get(point_index)?;
        let format = &self.geometry.format;
        let x = match self.geometry.labels.get(chart_point.x as usize) {
            Some(label) => label.clone(),
            None => format_value(chart_point.x, &Format::Number)
                .unwrap_or_else(|error| error.to_string()),
        };
        let y = format_value(chart_point.y, format).unwrap_or_else(|error| error.to_string());
        let value = match &self.geometry.options.unit {
            Some(unit) => format!("{y} {unit}"),
            None => y,
        };
        let name = if series.name.is_empty() {
            "Value"
        } else {
            series.name.as_str()
        };
        Some(format!("{name} at {x}: {value}"))
    }
}

impl Render for ChartFrame {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let geometry = self.geometry.clone();
        let plot = PlotArea::new((0.0, geometry.height), geometry.margins);
        let x_labels: Vec<AnyElement> = if geometry.has_x_categories() {
            let count = geometry.x_ticks.len();
            let shown = geometry.shown_labels.borrow().clone();
            let all: Vec<usize> = (0..count).collect();
            let spans: Vec<(usize, usize)> =
                label_spans(shown.as_deref().unwrap_or(&all), count).collect();
            spans
                .into_iter()
                .filter_map(|(index, span)| Some((index, span, geometry.x_ticks.get(index)?)))
                .map(|(index, span, tick)| {
                    let (left, slot_width) = category_slot(index, count);
                    let width = slot_width * span as f32;
                    div()
                        .id(ElementId::from(format!("a2ui-category/{index}")))
                        .absolute()
                        .left(relative(left))
                        .w(relative(width))
                        .top(px((plot.top + plot.height + 6.0) as f32))
                        .overflow_hidden()
                        .tooltip(Tooltip::text(tick.label.clone()))
                        .child(
                            Label::new(tick.label.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        )
                        .into_any_element()
                })
                .collect()
        } else {
            geometry
                .x_ticks
                .iter()
                .map(|tick| {
                    div()
                        .absolute()
                        .left(relative(tick.position as f32))
                        .top(px((plot.top + plot.height + 6.0) as f32))
                        .child(
                            Label::new(tick.label.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .into_any_element()
                })
                .collect()
        };
        let x_band = div()
            .absolute()
            .top(px(0.))
            .h_full()
            .left(px(geometry.margins.left as f32))
            .right(px(geometry.margins.right as f32))
            .children(x_labels);
        let shown_rows = if geometry.options.bar == Some(Orientation::Horizontal) {
            geometry.shown_labels.borrow().clone()
        } else {
            None
        };
        let y_labels = geometry
            .y_ticks
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                shown_rows
                    .as_ref()
                    .is_none_or(|shown| shown.contains(index))
            })
            .map(|(_, tick)| {
                let y = plot.top + tick.position * plot.height;
                div()
                    .absolute()
                    .left(px(4.))
                    .top(px((y - 8.0) as f32))
                    .child(
                        Label::new(tick.label.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
            });
        let too_narrow = geometry.too_narrow.get();
        let view = cx.entity_id();
        let chart = div()
            .id("a2ui-chart-frame")
            .relative()
            .h(px(geometry.height as f32))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.hover_at(event.position, cx);
            }))
            .child(
                canvas(|_, _, _| {}, {
                    let geometry = geometry.clone();
                    move |bounds, _, window, cx| geometry.paint(bounds, view, window, cx)
                })
                .absolute()
                .size_full(),
            )
            .when(too_narrow, |chart| {
                chart.child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_center()
                        .debug_selector(|| "a2ui-chart-too-narrow".to_string())
                        .child(
                            Label::new("Too narrow to draw")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
            })
            .when(!too_narrow, |chart| chart.child(x_band).children(y_labels));
        let mut chart = match geometry.options.width {
            Some(width) => chart.w(px(width as f32)),
            None => chart.w_full(),
        };
        if let Some(text) = self.hovered.and_then(|hit| self.tooltip_text(hit)) {
            chart = chart.tooltip(Tooltip::text(text));
        }
        v_flex()
            .gap_2()
            .when(geometry.shows_legend() && !too_narrow, |column| {
                column.child(legend(&geometry, cx))
            })
            .child(chart)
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

    fn geometry(data: &[Value], options: FrameOptions) -> ChartGeometry {
        ChartGeometry::new(data, 200.0, Format::Number, options).expect("valid data")
    }

    fn days() -> Vec<Value> {
        [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ]
        .into_iter()
        .map(|day| json!({"x": day, "y": 1}))
        .collect()
    }

    #[test]
    fn scenario_line_and_area_charts_space_text_x_values_evenly() {
        for area in [false, true] {
            let chart = geometry(
                &days(),
                FrameOptions {
                    area,
                    ..FrameOptions::default()
                },
            );
            let ticks: Vec<(&str, f64)> = chart
                .x_ticks
                .iter()
                .map(|tick| (tick.label.as_str(), tick.position))
                .collect();
            assert_eq!(ticks[0].0, "Monday");
            assert_eq!(ticks[6].0, "Sunday");
            for (index, (_, position)) in ticks.iter().enumerate() {
                assert!((position - (index as f64 + 0.5) / 7.0).abs() < 1e-9);
                assert!((chart.positions[0][index].0 - position).abs() < 1e-9);
            }
            assert!(chart.has_x_categories());
        }
    }

    #[gpui::test]
    fn scenario_a_line_chart_thins_out_text_labels_that_do_not_fit(cx: &mut TestAppContext) {
        init(cx);
        let (frame, cx) = cx.add_window_view(|_, _| {
            ChartFrame::new(&days(), 200.0, Format::Number, FrameOptions::default())
                .expect("valid data")
        });
        let (margins, labels_width) = frame.read_with(cx, |frame, _| {
            let labels_width: f64 = frame
                .geometry
                .x_ticks
                .iter()
                .map(|tick| tick.label.chars().count() as f64 * LABEL_CHARACTER_WIDTH)
                .sum();
            (frame.geometry.margins, labels_width)
        });
        // The plot is half as wide as its labels need, so some of them must go.
        let pane_width = margins.left + margins.right + labels_width / 2.0;
        cx.simulate_resize(size(px(pane_width as f32), px(300.)));
        cx.run_until_parked();
        let shown = frame.read_with(cx, |frame, _| frame.geometry.shown_labels.borrow().clone());
        let shown = shown.expect("the chart was painted");
        assert_eq!(shown.first(), Some(&0));
        assert!(shown.len() < 7, "{shown:?}");
    }

    #[test]
    fn a_point_that_is_not_an_object_is_an_error() {
        assert!(
            ChartFrame::new(&[json!(5)], 200.0, Format::Number, FrameOptions::default()).is_err()
        );
    }

    #[test]
    fn set_data_rebuilds_the_geometry_and_keeps_the_size() {
        let mut frame = ChartFrame::new(
            &two_points(),
            200.0,
            Format::Number,
            FrameOptions::default(),
        )
        .expect("valid data");
        frame.hovered = Some((0, 1));
        frame
            .set_data(
                &[json!({"x": 1, "y": 1})],
                200.0,
                Format::Compact,
                FrameOptions::default(),
            )
            .expect("valid data");
        assert_eq!(frame.geometry.series.len(), 1);
        assert_eq!(frame.geometry.height, 200.0);
        assert_eq!(frame.hovered(), None);
        assert!(
            frame
                .set_data(&[json!(5)], 200.0, Format::Number, FrameOptions::default())
                .is_err()
        );
    }

    #[test]
    fn set_data_with_the_same_inputs_keeps_the_hover() {
        let mut frame = ChartFrame::new(
            &two_points(),
            200.0,
            Format::Number,
            FrameOptions::default(),
        )
        .expect("valid data");
        frame.hovered = Some((0, 1));
        frame
            .set_data(
                &two_points(),
                200.0,
                Format::Number,
                FrameOptions::default(),
            )
            .expect("valid data");
        assert_eq!(frame.hovered(), Some((0, 1)));
    }

    #[test]
    fn an_empty_frame_takes_its_first_data() {
        let options = FrameOptions::default();
        let mut frame = ChartFrame::empty(200.0, options.clone());
        assert!(!frame.shows_legend());
        frame
            .set_data(&two_points(), 200.0, Format::Number, options)
            .expect("valid data");
        assert_eq!(frame.geometry.series.len(), 1);
    }

    #[test]
    fn tooltips_name_the_series_and_format_the_values() {
        let frame = ChartFrame::new(
            &two_points(),
            200.0,
            Format::Number,
            FrameOptions::default(),
        )
        .expect("valid data");
        assert_eq!(
            frame.tooltip_text((0, 1)),
            Some("rise at 10: 10".to_string())
        );
        assert_eq!(frame.tooltip_text((0, 0)), Some("rise at 0: 0".to_string()));
        assert_eq!(frame.tooltip_text((1, 0)), None);
        assert_eq!(frame.tooltip_text((0, 9)), None);
    }

    #[test]
    fn tooltips_append_the_unit() {
        let options = FrameOptions {
            unit: Some("min".to_string()),
            ..FrameOptions::default()
        };
        let frame =
            ChartFrame::new(&two_points(), 200.0, Format::Number, options).expect("valid data");
        assert_eq!(
            frame.tooltip_text((0, 1)),
            Some("rise at 10: 10 min".to_string())
        );
    }

    #[test]
    fn the_legend_is_shown_only_for_more_than_one_series() {
        let one = [json!({"x": 1, "y": 1, "series": "a"})];
        let two = [
            json!({"x": 1, "y": 1, "series": "a"}),
            json!({"x": 1, "y": 2, "series": "b"}),
        ];
        assert!(!geometry(&one, FrameOptions::default()).shows_legend());
        assert!(!geometry(&[], FrameOptions::default()).shows_legend());
        assert!(geometry(&two, FrameOptions::default()).shows_legend());
        let unannotated = FrameOptions {
            annotated: false,
            ..FrameOptions::default()
        };
        assert!(!geometry(&two, unannotated).shows_legend());
    }

    #[test]
    fn points_are_joined_in_x_order() {
        let data = [
            json!({"x": 3, "y": 3}),
            json!({"x": 1, "y": 1}),
            json!({"x": 2, "y": 2}),
        ];
        let geometry = geometry(&data, FrameOptions::default());
        let xs: Vec<f64> = geometry.series[0].points.iter().map(|p| p.x).collect();
        assert_eq!(xs, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn stacked_series_are_drawn_on_top_of_the_series_before_them() {
        let data = [
            json!({"x": 1, "y": 2, "series": "a"}),
            json!({"x": 1, "y": 3, "series": "b"}),
        ];
        let options = FrameOptions {
            stacked: true,
            ..FrameOptions::default()
        };
        let geometry = geometry(&data, options);
        assert_eq!(geometry.series[0].points[0].y, 2.0);
        assert_eq!(geometry.series[1].points[0].y, 5.0);
    }

    #[test]
    fn areas_fill_to_the_zero_line() {
        let data = [json!({"x": 0, "y": -10}), json!({"x": 1, "y": 10})];
        let area = FrameOptions {
            area: true,
            ..FrameOptions::default()
        };
        let geometry = geometry(&data, area);
        assert!((geometry.baseline - 0.5).abs() < 1e-9);
        let line = self::geometry(&data, FrameOptions::default());
        assert_eq!(line.baseline, 1.0);
    }

    #[test]
    fn an_unannotated_chart_has_no_ticks_and_no_margins() {
        let options = FrameOptions {
            annotated: false,
            ..FrameOptions::default()
        };
        let geometry = geometry(&two_points(), options);
        assert!(geometry.x_ticks.is_empty());
        assert!(geometry.y_ticks.is_empty());
        assert_eq!(geometry.margins, NO_MARGINS);
    }

    #[test]
    fn a_horizontal_bar_chart_leaves_room_for_its_category_names() {
        let horizontal = FrameOptions {
            bar: Some(Orientation::Horizontal),
            ..FrameOptions::default()
        };
        let short = vec!["a".to_string()];
        let long = vec!["x".repeat(60)];
        assert_eq!(margins_for(&horizontal, &short).left, MARGINS.left);
        assert_eq!(margins_for(&horizontal, &long).left, MAX_CATEGORY_MARGIN);
        let vertical = FrameOptions {
            bar: Some(Orientation::Vertical),
            ..FrameOptions::default()
        };
        assert_eq!(margins_for(&vertical, &long), MARGINS);
    }

    #[test]
    fn a_bar_tooltip_names_the_category_instead_of_its_index() {
        let data = [json!({"x": "tests", "y": 4})];
        let options = FrameOptions {
            bar: Some(Orientation::Vertical),
            ..FrameOptions::default()
        };
        let frame = ChartFrame::new(&data, 200.0, Format::Number, options).expect("valid data");
        assert_eq!(
            frame.tooltip_text((0, 0)),
            Some("Value at tests: 4".to_string())
        );
    }

    #[test]
    fn a_line_path_needs_two_points_for_either_curve() {
        let one = [point(px(0.0), px(0.0))];
        let two = [point(px(0.0), px(0.0)), point(px(10.0), px(5.0))];
        assert!(line_path(&one, Curve::Linear).is_none());
        assert!(line_path(&one, Curve::Smooth).is_none());
        assert!(line_path(&two, Curve::Linear).is_some());
        assert!(line_path(&two, Curve::Smooth).is_some());
    }

    #[test]
    fn scenario_the_legend_lists_series_in_first_appearance_order() {
        let data = [
            json!({"x": 1, "y": 1, "series": "b"}),
            json!({"x": 2, "y": 2, "series": "a"}),
            json!({"x": 3, "y": 3, "series": "b"}),
        ];
        let geometry = geometry(&data, FrameOptions::default());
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
            ChartFrame::new(
                &two_points(),
                200.0,
                Format::Number,
                FrameOptions::default(),
            )
            .expect("valid data")
        });
        let window = cx.add_empty_window();
        window.draw(
            point(px(0.0), px(0.0)),
            size(px(300.0), px(200.0)),
            |_window, _cx| {
                gpui::div()
                    .w(px(300.0))
                    .child(frame.clone())
                    .into_any_element()
            },
        );
        let origin = frame.read_with(cx, |frame, _| {
            let marks = frame.geometry.marks.borrow();
            let origin = marks.as_ref().map(|cached| cached.bounds.origin);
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
            ChartFrame::new(&[], 200.0, Format::Number, FrameOptions::default())
                .expect("no data is valid")
        });
        let window = cx.add_empty_window();
        window.draw(
            point(px(0.0), px(0.0)),
            size(px(300.0), px(200.0)),
            |_window, _cx| frame.clone().into_any_element(),
        );
        assert_eq!(frame.read_with(cx, |frame, _| frame.hovered()), None);
    }

    fn bounds(width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(height)))
    }

    #[test]
    fn scenario_a_chart_reuses_its_marks_while_its_bounds_do_not_change() {
        let geometry = geometry(&two_points(), FrameOptions::default());
        let mut marks = None;
        assert!(geometry.refresh_marks(&mut marks, bounds(480.0, 200.0)));
        assert!(!geometry.refresh_marks(&mut marks, bounds(480.0, 200.0)));
        assert!(geometry.refresh_marks(&mut marks, bounds(900.0, 200.0)));
    }

    #[test]
    fn scenario_a_chart_fills_the_width_it_is_given() {
        let geometry = geometry(&two_points(), FrameOptions::default());
        let last_x = |width: f32| {
            let mut marks = None;
            geometry.refresh_marks(&mut marks, bounds(width, 200.0));
            marks
                .and_then(|cached| cached.points[0].last().copied())
                .map(|(x, _)| x)
        };
        assert_eq!(last_x(480.0), Some(468.0));
        assert_eq!(last_x(900.0), Some(888.0));
    }

    #[test]
    fn scenario_a_bar_chart_draws_seven_bars_in_120_pixels() {
        let data: Vec<Value> = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .iter()
            .enumerate()
            .map(|(index, day)| json!({"x": day, "y": index + 1}))
            .collect();
        let options = FrameOptions {
            bar: Some(Orientation::Vertical),
            ..FrameOptions::default()
        };
        let geometry = geometry(&data, options);
        let chart = bounds(120.0, 200.0);
        assert!(!geometry.is_too_narrow(geometry.plot_for(chart)));
        let mut marks = None;
        geometry.refresh_marks(&mut marks, chart);
        let bars = marks.map(|cached| cached.bars).unwrap_or_default();
        assert_eq!(bars.len(), 7);
        assert!(bars.iter().all(|(_, bar)| bar.size.width >= px(1.0)));
    }

    #[test]
    fn scenario_a_bar_label_fits_its_category_band() {
        assert_eq!(category_slot(0, 4), (0.0, 0.25));
        assert_eq!(category_slot(3, 4), (0.75, 0.25));
        assert_eq!(category_slot(0, 0), (0.0, 1.0));
    }

    #[test]
    fn labels_that_all_fit_are_all_shown() {
        assert_eq!(visible_labels(40.0, &[30.0; 4]), vec![0, 1, 2, 3]);
    }

    #[test]
    fn labels_too_wide_for_their_slot_show_every_second_one() {
        assert_eq!(visible_labels(20.0, &[30.0; 6]), vec![0, 2, 4]);
    }

    #[test]
    fn labels_show_every_third_one_and_the_last_when_it_fits() {
        let mut widths = vec![50.0; 6];
        widths.push(10.0);
        assert_eq!(visible_labels(20.0, &widths), vec![0, 3, 6]);
    }

    #[test]
    fn a_last_label_that_would_collide_is_dropped() {
        assert_eq!(visible_labels(20.0, &[30.0; 4]), vec![0, 2]);
    }

    #[test]
    fn a_single_label_that_does_not_fit_is_kept_for_truncation() {
        assert_eq!(visible_labels(10.0, &[500.0; 3]), vec![0]);
        assert_eq!(visible_labels(10.0, &[]), Vec::<usize>::new());
    }

    #[test]
    fn scenario_a_bar_chart_thins_out_labels_that_do_not_fit() {
        let widths: Vec<f64> = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .iter()
            .map(|day| day.chars().count() as f64 * LABEL_CHARACTER_WIDTH)
            .collect();
        let shown = visible_labels(96.0 / 7.0, &widths);
        assert_eq!(shown.first(), Some(&0));
        assert!(shown.len() < 7);
        assert_eq!(visible_labels(60.0, &widths), (0..7).collect::<Vec<_>>());
    }
}
