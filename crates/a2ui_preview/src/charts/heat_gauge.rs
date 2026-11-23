//! `Heatmap` draws a grid of `{x, y, value}` cells. Each cell is shaded from the element
//! background towards the theme's error colour, in proportion to its value.

use std::f32::consts::PI;

use gpui::{AnyElement, App, Bounds, ElementId, FontWeight, Window, canvas, div, point, px, size};
use serde_json::Value;
use ui::Tooltip;
use ui::prelude::*;

use crate::binding::{expression_error, kind};
use crate::catalog::Catalog;
use crate::charts::basic::{FORMATS, FormatName, format_of};
use crate::charts::category_label;
use crate::charts::format::{Format, format_value};
use crate::charts::paint::{paint_arc, paint_rect};
use crate::components::layout::{choice, invalid, non_negative};
use crate::components::report::{EmptyStateProps, Tone, empty_state};
use crate::error::ProtocolError;
use crate::formatting::number_argument;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Heatmap", render_heatmap);
    catalog.register("Gauge", render_gauge);
}

const CELL_HEIGHT: f32 = 18.0;
const ROW_LABEL_WIDTH: f32 = 40.0;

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

#[derive(Clone, Debug, PartialEq)]
pub struct HeatmapProps {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub height: Option<f32>,
    pub format: Format,
    pub unit: Option<String>,
    pub grid: HeatGrid,
}

/// <https://a2ui.open.bot/components/Heatmap>. `data` is required; `format` takes the four
/// values the page lists.
pub fn parse_heatmap_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<HeatmapProps, ProtocolError> {
    let data = context
        .list(spec, "data")
        .ok_or_else(|| invalid(spec, "data", "is required".to_string()))?;
    let grid = group_heat_cells(&data)?;
    let format_text = context.string(spec, "format");
    let format_name = choice(spec, "format", format_text, FORMATS, FormatName::Number)?;
    let height = non_negative(spec, "height", context.number(spec, "height"))?;
    Ok(HeatmapProps {
        title: context.string(spec, "title"),
        subtitle: context.string(spec, "subtitle"),
        height,
        format: format_of(format_name),
        unit: context.string(spec, "unit"),
        grid,
    })
}

/// <https://a2ui.open.bot/components/Heatmap>
pub fn render_heatmap(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = match parse_heatmap_props(spec, context) {
        Ok(props) => props,
        Err(error) => {
            context.report(error);
            return no_data_state();
        }
    };
    let body = if props.grid.rows.is_empty() || props.grid.columns.is_empty() {
        no_data_state()
    } else {
        heatmap_grid(spec, context, &props, cx)
    };
    v_flex()
        .gap_1()
        .when_some(props.title, |element, title| {
            element.child(Label::new(title).weight(FontWeight::BOLD))
        })
        .when_some(props.subtitle, |element, subtitle| {
            element.child(
                Label::new(subtitle)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        })
        .child(body)
        .into_any_element()
}

fn heatmap_grid(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    props: &HeatmapProps,
    cx: &App,
) -> AnyElement {
    let largest = props.grid.largest();
    let background = cx.theme().colors().element_background;
    let error_color = Color::Error.color(cx);
    let row_count = props.grid.rows.len().max(1) as f32;
    let row_height = props
        .height
        .map_or(CELL_HEIGHT, |height| height / row_count);
    let unit_suffix = props
        .unit
        .as_deref()
        .map_or(String::new(), |unit| format!(" {unit}"));

    let header = h_flex()
        .gap_0p5()
        .child(div().w(px(ROW_LABEL_WIDTH)))
        .children(props.grid.columns.iter().map(|column| {
            div().flex_1().text_center().child(
                Label::new(column.clone())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
        }));

    let mut rows = Vec::with_capacity(props.grid.rows.len());
    for (row_index, row_label) in props.grid.rows.iter().enumerate() {
        let mut cells: Vec<AnyElement> = Vec::with_capacity(props.grid.columns.len());
        for (column_index, column_label) in props.grid.columns.iter().enumerate() {
            let cell = match props.grid.value(row_index, column_index) {
                Some(value) => {
                    let text = match format_value(value, &props.format) {
                        Ok(text) => text,
                        Err(error) => {
                            context.report(error);
                            String::new()
                        }
                    };
                    let tooltip = format!("{row_label}, {column_label}: {text}{unit_suffix}");
                    let color =
                        background.blend(error_color.opacity(heat_fraction(value, largest)));
                    div()
                        .id(ElementId::from(format!(
                            "{}/{row_index}/{column_index}",
                            spec.id
                        )))
                        .flex_1()
                        .h(px(row_height))
                        .rounded_sm()
                        .bg(color)
                        .tooltip(Tooltip::text(tooltip))
                        .into_any_element()
                }
                None => div()
                    .flex_1()
                    .h(px(row_height))
                    .rounded_sm()
                    .bg(background)
                    .into_any_element(),
            };
            cells.push(cell);
        }
        rows.push(
            h_flex()
                .gap_0p5()
                .items_center()
                .child(
                    div().w(px(ROW_LABEL_WIDTH)).child(
                        Label::new(row_label.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
                )
                .children(cells),
        );
    }

    v_flex()
        .gap_0p5()
        .child(header)
        .children(rows)
        .into_any_element()
}

const GAUGE_WIDTH: f32 = 160.0;
const GAUGE_STROKE: f32 = 14.0;
const GAUGE_HEIGHT: f32 = GAUGE_WIDTH / 2.0 + GAUGE_STROKE;
const GAUGE_TICK: f32 = 3.0;

#[derive(Clone, Debug, PartialEq)]
pub struct GaugeProps {
    pub title: Option<String>,
    pub label: Option<String>,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub format: Format,
    pub thresholds: Vec<GaugeThreshold>,
}

/// A value at which the gauge's fill changes to `tone`.
#[derive(Clone, Debug, PartialEq)]
pub struct GaugeThreshold {
    pub value: f64,
    pub tone: Tone,
}

/// `error` maps to the theme's error colour, which `Tone` calls `Negative`.
const GAUGE_TONES: &[(&str, Tone)] = &[
    ("default", Tone::Default),
    ("positive", Tone::Positive),
    ("warning", Tone::Warning),
    ("error", Tone::Negative),
];

/// The tone of the highest threshold at or below `value`, or `None` when `value` is below all
/// of them. Input order does not matter, and a tie on the value keeps the later threshold.
pub fn threshold_tone(value: f64, thresholds: &[GaugeThreshold]) -> Option<Tone> {
    let mut reached: Option<&GaugeThreshold> = None;
    for threshold in thresholds {
        if threshold.value <= value && reached.is_none_or(|found| threshold.value >= found.value) {
            reached = Some(threshold);
        }
    }
    reached.map(|threshold| threshold.tone)
}

/// Reads `thresholds` as a list of `{value, tone}` objects, and the shorthand `warning` and
/// `error` numbers. Both forms are a fork extension (#153), not on the Gauge page. A bad entry
/// is reported and left out, so the rest of the gauge still renders.
fn parse_thresholds(spec: &ComponentSpec, context: &mut RenderContext) -> Vec<GaugeThreshold> {
    let mut thresholds = Vec::new();
    for item in context.list(spec, "thresholds").unwrap_or_default() {
        let Value::Object(fields) = &item else {
            context.report(invalid(
                spec,
                "thresholds",
                format!("each threshold must be an object, found {}", kind(&item)),
            ));
            continue;
        };
        let value = match number_argument(fields, "value") {
            Ok(value) => value,
            Err(error) => {
                context.report(error);
                continue;
            }
        };
        let tone_text = match fields.get("tone") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(other) => {
                context.report(invalid(
                    spec,
                    "thresholds",
                    format!("`tone` must be text, found {}", kind(other)),
                ));
                continue;
            }
        };
        match choice(spec, "thresholds", tone_text, GAUGE_TONES, Tone::Default) {
            Ok(tone) => thresholds.push(GaugeThreshold { value, tone }),
            Err(error) => context.report(error),
        }
    }
    for (name, tone) in [("warning", Tone::Warning), ("error", Tone::Negative)] {
        if let Some(value) = context.number(spec, name) {
            thresholds.push(GaugeThreshold { value, tone });
        }
    }
    thresholds
}

/// Where `value` sits between `min` and `max`, from 0 to 1. The value is clamped first. A span
/// that is not positive and finite gives 0, so the division never sees a zero span.
pub fn gauge_fraction(value: f64, min: f64, max: f64) -> f32 {
    let span = max - min;
    if !value.is_finite() || !span.is_finite() || span <= 0.0 {
        return 0.0;
    }
    ((value.clamp(min, max) - min) / span) as f32
}

/// <https://a2ui.open.bot/components/Gauge>. The page lists `min` and `max` without defaults.
/// Here `min` defaults to 0, and `max` is required, because the arc needs a span above zero.
/// `thresholds` (or `warning` and `error` numbers) is a fork extension (#153): the fill takes
/// the tone of the highest threshold reached, and each threshold draws a tick on the arc.
pub fn parse_gauge_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<GaugeProps, ProtocolError> {
    let value = context
        .number(spec, "value")
        .ok_or_else(|| invalid(spec, "value", "is required".to_string()))?;
    let min = context.number(spec, "min").unwrap_or(0.0);
    let max = context
        .number(spec, "max")
        .ok_or_else(|| invalid(spec, "max", "is required".to_string()))?;
    if !min.is_finite() || !max.is_finite() || max <= min {
        return Err(invalid(
            spec,
            "max",
            format!("{max} must be greater than min {min}"),
        ));
    }
    let format_text = context.string(spec, "format");
    let format_name = choice(spec, "format", format_text, FORMATS, FormatName::Number)?;
    Ok(GaugeProps {
        title: context.string(spec, "title"),
        label: context.string(spec, "label"),
        value,
        min,
        max,
        format: format_of(format_name),
        thresholds: parse_thresholds(spec, context),
    })
}

/// <https://a2ui.open.bot/components/Gauge>
pub fn render_gauge(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = match parse_gauge_props(spec, context) {
        Ok(props) => props,
        Err(error) => {
            context.report(error);
            return no_data_state();
        }
    };
    let value_text = match format_value(props.value, &props.format) {
        Ok(text) => text,
        Err(error) => {
            context.report(error);
            String::new()
        }
    };
    let fraction = gauge_fraction(props.value, props.min, props.max);
    let track = cx.theme().colors().border;
    let fill = threshold_tone(props.value, &props.thresholds)
        .map_or(Color::Accent, Tone::color)
        .color(cx);
    let tick_color = cx.theme().colors().text;
    let tick_fractions: Vec<f32> = props
        .thresholds
        .iter()
        .map(|threshold| gauge_fraction(threshold.value, props.min, props.max))
        .collect();
    let dial = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let stroke = px(GAUGE_STROKE);
            let radius = bounds.size.width / 2.0 - stroke / 2.0;
            let center = point(
                bounds.origin.x + bounds.size.width / 2.0,
                bounds.origin.y + bounds.size.height - stroke / 2.0,
            );
            paint_arc(window, center, radius, PI, PI, stroke, track);
            paint_arc(window, center, radius, PI, PI * fraction, stroke, fill);
            for &tick in &tick_fractions {
                let angle = PI + PI * tick;
                let tick_center = point(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                );
                let origin = point(
                    tick_center.x - px(GAUGE_TICK / 2.0),
                    tick_center.y - px(GAUGE_TICK / 2.0),
                );
                paint_rect(
                    window,
                    Bounds::new(origin, size(px(GAUGE_TICK), px(GAUGE_TICK))),
                    tick_color,
                );
            }
        },
    )
    .absolute()
    .size_full();
    let value_label = div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_full()
        .text_center()
        .child(
            Label::new(value_text)
                .size(LabelSize::Large)
                .weight(FontWeight::BOLD),
        );
    let arc = div()
        .relative()
        .w_full()
        .max_w(px(GAUGE_WIDTH))
        .aspect_ratio(GAUGE_WIDTH / GAUGE_HEIGHT)
        .debug_selector(|| "a2ui-gauge-arc".to_string())
        .child(dial)
        .child(value_label);
    v_flex()
        .gap_1()
        .when_some(props.title, |element, title| {
            element.child(Label::new(title).weight(FontWeight::BOLD))
        })
        .child(v_flex().items_center().gap_0p5().child(arc).when_some(
            props.label,
            |column, label| {
                column.child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
            },
        ))
        .into_any_element()
}

fn no_data_state() -> AnyElement {
    empty_state(EmptyStateProps {
        title: "No data".to_string(),
        ..EmptyStateProps::default()
    })
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use serde_json::json;

    use super::*;
    use crate::render_context::test_view::{render_at_width, render_in_view};
    use crate::surface::Surface;

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    fn parse_with(component: Value) -> (Result<HeatmapProps, ProtocolError>, Vec<ProtocolError>) {
        let surface = Surface::new("test");
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_heatmap_props(&spec, &mut context);
        (result, context.take_errors())
    }

    fn cell(x: &str, y: &str, value: Value) -> Value {
        json!({"x": x, "y": y, "value": value})
    }

    #[test]
    fn scenario_a_heatmap_reads_its_title_subtitle_format_and_unit() {
        let (result, errors) = parse_with(json!({
            "id": "heat", "component": "Heatmap", "title": "When failures happen",
            "subtitle": "By weekday", "format": "percent", "unit": "min", "height": 120,
            "data": [cell("00", "Mon", json!(1))]
        }));
        let props = result.expect("valid heatmap");
        assert!(errors.is_empty());
        assert_eq!(props.title.as_deref(), Some("When failures happen"));
        assert_eq!(props.subtitle.as_deref(), Some("By weekday"));
        assert_eq!(props.format, Format::Percent);
        assert_eq!(props.unit.as_deref(), Some("min"));
        assert_eq!(props.height, Some(120.0));
        assert_eq!(props.grid.rows, ["Mon"]);
    }

    #[test]
    fn scenario_a_heatmap_needs_a_data_list() {
        let (missing, _) = parse_with(json!({"id": "heat", "component": "Heatmap"}));
        assert_eq!(
            missing.expect_err("data is required").code,
            crate::error::ErrorCode::ParseError
        );
        let (text, _) =
            parse_with(json!({"id": "heat", "component": "Heatmap", "data": "not a list"}));
        assert_eq!(
            text.expect_err("data must be a list").code,
            crate::error::ErrorCode::ParseError
        );
    }

    #[test]
    fn negative_heatmap_height_and_unknown_format_are_errors() {
        let (negative, _) =
            parse_with(json!({"id": "heat", "component": "Heatmap", "height": -4, "data": []}));
        assert_eq!(
            negative.expect_err("height is not negative").code,
            crate::error::ErrorCode::ParseError
        );
        let (format, _) = parse_with(
            json!({"id": "heat", "component": "Heatmap", "format": "bytes", "data": []}),
        );
        assert_eq!(
            format.expect_err("format is a known choice").code,
            crate::error::ErrorCode::ParseError
        );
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
            assert_eq!(
                error.code,
                crate::error::ErrorCode::ExpressionError,
                "{case}"
            );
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
        assert_eq!(
            heat_fraction(grid.value(0, 0).unwrap_or(0.0), grid.largest()),
            0.0
        );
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

    #[gpui::test]
    fn scenario_a_heatmap_with_no_data_shows_the_empty_state(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({"id": "heat", "component": "Heatmap", "data": []}))
                .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["heat"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_heatmaps_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": "heat", "component": "Heatmap", "title": "When", "format": "compact",
                "unit": "runs", "data": [
                    cell("00", "Mon", json!(0)), cell("04", "Mon", json!(-2)),
                    cell("08", "Tue", json!(3)), cell("12", "Tue", json!(1200))
                ]
            }))
            .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["heat"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    fn parse_gauge_with(
        component: Value,
    ) -> (Result<GaugeProps, ProtocolError>, Vec<ProtocolError>) {
        let surface = Surface::new("test");
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_gauge_props(&spec, &mut context);
        (result, context.take_errors())
    }

    #[test]
    fn scenario_a_gauge_reads_its_value_min_max_label_and_format() {
        let (result, errors) = parse_gauge_with(json!({
            "id": "gauge", "component": "Gauge", "title": "Runner load", "value": 11.4,
            "min": 1, "max": 16, "label": "load avg", "format": "compact"
        }));
        let props = result.expect("valid gauge");
        assert!(errors.is_empty());
        assert_eq!(props.title.as_deref(), Some("Runner load"));
        assert_eq!(props.label.as_deref(), Some("load avg"));
        assert_eq!(props.value, 11.4);
        assert_eq!(props.min, 1.0);
        assert_eq!(props.max, 16.0);
        assert_eq!(props.format, Format::Compact);
    }

    #[test]
    fn scenario_a_gauge_needs_a_value_and_a_max_above_its_min() {
        let cases = [
            json!({"id": "gauge", "component": "Gauge", "max": 16}),
            json!({"id": "gauge", "component": "Gauge", "value": 1}),
            json!({"id": "gauge", "component": "Gauge", "value": 1, "max": 0}),
            json!({"id": "gauge", "component": "Gauge", "value": 1, "max": -5}),
            json!({"id": "gauge", "component": "Gauge", "value": 1, "min": 4, "max": 4}),
        ];
        for case in cases {
            let (result, _) = parse_gauge_with(case.clone());
            assert_eq!(
                result.expect_err("invalid gauge").code,
                crate::error::ErrorCode::ParseError,
                "{case}"
            );
        }
    }

    #[test]
    fn scenario_a_gauge_fills_to_its_value_and_is_clamped_to_its_range() {
        assert_eq!(gauge_fraction(0.0, 0.0, 16.0), 0.0);
        assert_eq!(gauge_fraction(4.0, 0.0, 16.0), 0.25);
        assert_eq!(gauge_fraction(16.0, 0.0, 16.0), 1.0);
        assert_eq!(gauge_fraction(-3.0, 0.0, 16.0), 0.0);
        assert_eq!(gauge_fraction(40.0, 0.0, 16.0), 1.0);
        assert_eq!(gauge_fraction(0.0, -10.0, 10.0), 0.5);
        assert_eq!(gauge_fraction(f64::NAN, 0.0, 16.0), 0.0);
        assert_eq!(gauge_fraction(5.0, 4.0, 4.0), 0.0);
        assert_eq!(gauge_fraction(5.0, f64::MIN, f64::MAX), 0.0);
    }

    #[gpui::test]
    fn scenario_gauges_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        for component in [
            json!({"id": "gauge", "component": "Gauge", "title": "Runner load at failure",
                   "value": 11.4, "max": 16, "label": "load avg"}),
            json!({"id": "over", "component": "Gauge", "value": 40, "max": 16}),
            json!({"id": "under", "component": "Gauge", "value": -2, "min": -4, "max": 16}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["gauge", "over", "under"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_a_gauge_scales_down_to_fit_its_cell_and_stays_centred(cx: &mut TestAppContext) {
        init(cx);
        let arc_at = |width: f32, cx: &mut TestAppContext| {
            let mut surface = Surface::new("test");
            surface.upsert_component(
                ComponentSpec::from_value(
                    json!({"id": "gauge", "component": "Gauge", "value": 3, "max": 10}),
                )
                .expect("valid component"),
            );
            let mut catalog = Catalog::new();
            register(&mut catalog);
            let cx = render_at_width(cx, surface, catalog, "gauge", width);
            cx.debug_bounds("a2ui-gauge-arc")
                .expect("the arc was laid out")
        };
        let narrow = arc_at(80., cx);
        assert_eq!(narrow.size.width, px(80.));
        assert_eq!(narrow.size.height, px(GAUGE_HEIGHT / 2.));
        let wide = arc_at(400., cx);
        assert_eq!(wide.size.width, px(GAUGE_WIDTH));
        assert_eq!(wide.left(), px((400. - GAUGE_WIDTH) / 2.));
    }

    fn threshold(value: f64, tone: Tone) -> GaugeThreshold {
        GaugeThreshold { value, tone }
    }

    fn warn_at_six_and_alert_at_ten() -> Vec<GaugeThreshold> {
        vec![
            threshold(6.0, Tone::Warning),
            threshold(10.0, Tone::Negative),
        ]
    }

    #[test]
    fn scenario_a_gauge_below_all_its_thresholds_keeps_the_accent_colour() {
        assert_eq!(threshold_tone(2.0, &warn_at_six_and_alert_at_ten()), None);
        assert_eq!(threshold_tone(2.0, &[]), None);
    }

    #[test]
    fn scenario_a_gauge_between_thresholds_takes_the_tone_of_the_highest_one_it_has_reached() {
        assert_eq!(
            threshold_tone(8.0, &warn_at_six_and_alert_at_ten()),
            Some(Tone::Warning)
        );
    }

    #[test]
    fn scenario_a_gauge_exactly_at_a_threshold_takes_the_tone_of_that_threshold() {
        let thresholds = warn_at_six_and_alert_at_ten();
        assert_eq!(threshold_tone(6.0, &thresholds), Some(Tone::Warning));
        assert_eq!(threshold_tone(10.0, &thresholds), Some(Tone::Negative));
    }

    #[test]
    fn scenario_a_gauge_above_all_its_thresholds_takes_the_tone_of_the_highest() {
        let thresholds = warn_at_six_and_alert_at_ten();
        assert_eq!(threshold_tone(11.4, &thresholds), Some(Tone::Negative));
        assert_eq!(threshold_tone(1000.0, &thresholds), Some(Tone::Negative));
    }

    #[test]
    fn scenario_unsorted_thresholds_pick_the_same_tone_as_sorted_ones() {
        let unsorted = vec![
            threshold(10.0, Tone::Negative),
            threshold(6.0, Tone::Warning),
        ];
        for value in [2.0, 6.0, 8.0, 10.0, 11.4] {
            assert_eq!(
                threshold_tone(value, &unsorted),
                threshold_tone(value, &warn_at_six_and_alert_at_ten()),
                "value {value}"
            );
        }
    }

    #[test]
    fn a_tie_on_a_threshold_value_takes_the_later_threshold() {
        let tied = vec![
            threshold(6.0, Tone::Warning),
            threshold(6.0, Tone::Positive),
        ];
        assert_eq!(threshold_tone(6.0, &tied), Some(Tone::Positive));
    }

    #[test]
    fn scenario_a_gauge_reads_thresholds_as_a_list_or_as_warning_and_error_numbers() {
        let (listed, listed_errors) = parse_gauge_with(json!({
            "id": "gauge", "component": "Gauge", "value": 11.4, "max": 16,
            "thresholds": [{"value": 6, "tone": "warning"}, {"value": 10, "tone": "error"}]
        }));
        let (shorthand, shorthand_errors) = parse_gauge_with(json!({
            "id": "gauge", "component": "Gauge", "value": 11.4, "max": 16,
            "warning": 6, "error": 10
        }));
        assert!(listed_errors.is_empty(), "{listed_errors:?}");
        assert!(shorthand_errors.is_empty(), "{shorthand_errors:?}");
        let expected = warn_at_six_and_alert_at_ten();
        assert_eq!(listed.expect("valid gauge").thresholds, expected);
        assert_eq!(shorthand.expect("valid gauge").thresholds, expected);
    }

    #[test]
    fn scenario_a_threshold_outside_the_gauge_range_keeps_its_colour() {
        let beyond = vec![threshold(40.0, Tone::Negative)];
        assert_eq!(threshold_tone(41.0, &beyond), Some(Tone::Negative));
        assert_eq!(gauge_fraction(40.0, 0.0, 16.0), 1.0);
        assert_eq!(gauge_fraction(-5.0, 0.0, 16.0), 0.0);
    }

    #[test]
    fn scenario_invalid_thresholds_are_reported_and_left_out() {
        let (result, errors) = parse_gauge_with(json!({
            "id": "gauge", "component": "Gauge", "value": 11.4, "max": 16,
            "thresholds": [
                {"value": "high", "tone": "warning"},
                {"value": 2, "tone": "purple"},
                "six",
                {"value": 3, "tone": 5},
                {"tone": "warning"},
                {"value": 6, "tone": "warning"}
            ],
            "warning": "soon"
        }));
        let props = result.expect("the gauge still parses");
        assert_eq!(props.thresholds, [threshold(6.0, Tone::Warning)]);
        assert_eq!(errors.len(), 6, "{errors:?}");
    }

    #[gpui::test]
    fn scenario_gauges_with_thresholds_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        for component in [
            json!({"id": "tiers", "component": "Gauge", "value": 11.4, "max": 16,
                   "thresholds": [{"value": 6, "tone": "warning"}, {"value": 10, "tone": "error"}]}),
            json!({"id": "shorthand", "component": "Gauge", "value": 2, "max": 16,
                   "warning": 6, "error": 10}),
            json!({"id": "beyond", "component": "Gauge", "value": 40, "max": 16,
                   "thresholds": [{"value": 40, "tone": "error"}, {"value": -4, "tone": "warning"}]}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["tiers", "shorthand", "beyond"]);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
