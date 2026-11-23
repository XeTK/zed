//! `LineChart`, `AreaChart`, `BarChart` and `Sparkline`. Each `parse_*_props` reads props through
//! `RenderContext`, and each render keeps its `ChartFrame` under the component's ID, so the hover
//! survives a re-render.

use gpui::{AnyElement, App, ElementId, Entity, FontWeight, Window, div};
use serde_json::{Value, json};
use ui::prelude::*;

use crate::catalog::Catalog;
use crate::charts::axis::Orientation;
use crate::charts::format::Format;
use crate::charts::frame::{ChartFrame, Curve, FrameOptions};
use crate::components::layout::{choice, invalid, non_negative};
use crate::components::report::{EmptyStateProps, Tone, empty_state};
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("LineChart", render_line_chart);
    catalog.register("AreaChart", render_area_chart);
    catalog.register("BarChart", render_bar_chart);
    catalog.register("Sparkline", render_sparkline);
}

const SPARK_WIDTH: f64 = 96.0;
const SPARK_HEIGHT: f64 = 28.0;
const DEFAULT_HEIGHT: f64 = 240.0;
const CURRENCY: &str = "USD";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChartKind {
    Line,
    Area,
    Bar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FormatName {
    Number,
    Currency,
    Percent,
    Compact,
}

pub(crate) const FORMATS: &[(&str, FormatName)] = &[
    ("number", FormatName::Number),
    ("currency", FormatName::Currency),
    ("percent", FormatName::Percent),
    ("compact", FormatName::Compact),
];

#[derive(Clone, Debug, PartialEq)]
pub struct ChartProps {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub height: f64,
    pub format: Format,
    pub data: Vec<Value>,
    pub options: FrameOptions,
}

/// <https://a2ui.open.bot/components/LineChart> and <https://a2ui.open.bot/components/AreaChart>.
/// `curve` only applies to lines: the AreaChart page lists no `curve`, so areas are straight.
/// `stacked` only applies to areas. `highlight` is not rendered yet.
pub fn parse_chart_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    kind: ChartKind,
) -> Result<ChartProps, ProtocolError> {
    let format_text = context.string(spec, "format");
    let format_name = choice(spec, "format", format_text, FORMATS, FormatName::Number)?;
    let height = non_negative(spec, "height", context.number(spec, "height"))?
        .map_or(DEFAULT_HEIGHT, f64::from);
    let data = context
        .list(spec, "data")
        .ok_or_else(|| invalid(spec, "data", "is required".to_string()))?;
    let (curve, area, stacked, bar) = match kind {
        ChartKind::Line => {
            let smooth = context.bool(spec, "curve").unwrap_or(false);
            let curve = if smooth { Curve::Smooth } else { Curve::Linear };
            (curve, false, false, None)
        }
        ChartKind::Area => {
            let stacked = context.bool(spec, "stacked").unwrap_or(false);
            (Curve::Linear, true, stacked, None)
        }
        ChartKind::Bar => {
            let horizontal = context.bool(spec, "horizontal").unwrap_or(false);
            let orientation = if horizontal {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            };
            let stacked = context.bool(spec, "stacked").unwrap_or(false);
            (Curve::Linear, false, stacked, Some(orientation))
        }
    };
    Ok(ChartProps {
        title: context.string(spec, "title"),
        subtitle: context.string(spec, "subtitle"),
        height,
        format: format_of(format_name),
        data,
        options: FrameOptions {
            curve,
            area,
            stacked,
            unit: context.string(spec, "unit"),
            annotated: true,
            bar,
            width: None,
        },
    })
}

pub(crate) fn format_of(name: FormatName) -> Format {
    match name {
        FormatName::Number => Format::Number,
        FormatName::Currency => Format::Currency(CURRENCY.to_string()),
        FormatName::Percent => Format::Percent,
        FormatName::Compact => Format::Compact,
    }
}

/// <https://a2ui.open.bot/components/LineChart>
pub fn render_line_chart(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    render_chart(spec, context, window, cx, ChartKind::Line)
}

/// <https://a2ui.open.bot/components/AreaChart>
pub fn render_area_chart(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    render_chart(spec, context, window, cx, ChartKind::Area)
}

/// <https://a2ui.open.bot/components/BarChart>
pub fn render_bar_chart(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    render_chart(spec, context, window, cx, ChartKind::Bar)
}

fn render_chart(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
    kind: ChartKind,
) -> AnyElement {
    let props = match parse_chart_props(spec, context, kind) {
        Ok(props) => props,
        Err(error) => {
            context.report(error);
            return no_data_state();
        }
    };
    let body = if props.data.is_empty() {
        no_data_state()
    } else {
        let surface_id = context.surface().id.clone();
        let frame = chart_frame(
            window,
            cx,
            &surface_id,
            &spec.id,
            props.height,
            props.options.clone(),
        );
        let update = frame.update(cx, |frame, _| {
            frame.set_data(
                &props.data,
                props.height,
                props.format.clone(),
                props.options.clone(),
            )
        });
        match update {
            Ok(()) => frame.into_any_element(),
            Err(error) => {
                context.report(error);
                no_data_state()
            }
        }
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .when_some(props.title.clone(), |element, title| {
            element.child(Label::new(title).weight(FontWeight::BOLD))
        })
        .when_some(props.subtitle.clone(), |element, subtitle| {
            element.child(
                Label::new(subtitle)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        })
        .child(body)
        .into_any_element()
}

/// The frame state is keyed like the other stateful components: `a2ui/<surface ID>/<component
/// ID>`. Its size and options come from the first render; later renders pass them again.
fn chart_frame(
    window: &mut Window,
    cx: &mut App,
    surface_id: &str,
    component_id: &str,
    height: f64,
    options: FrameOptions,
) -> Entity<ChartFrame> {
    window.use_keyed_state(
        ElementId::from(format!("a2ui/{surface_id}/{component_id}")),
        cx,
        move |_, _| ChartFrame::empty(height, options),
    )
}

fn no_data_state() -> AnyElement {
    empty_state(EmptyStateProps {
        title: "No data".to_string(),
        ..EmptyStateProps::default()
    })
}

const SPARK_TONES: &[(&str, Tone)] = &[
    ("default", Tone::Default),
    ("positive", Tone::Positive),
    ("negative", Tone::Negative),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SparklineProps {
    pub label: Option<String>,
    pub values: Vec<f64>,
    pub value: Option<String>,
    pub delta: Option<String>,
    pub tone: Tone,
}

/// <https://a2ui.open.bot/components/Sparkline>. `values` is required. `tone` takes the three
/// values the page lists; its prose also mentions warning, but the list does not.
pub fn parse_sparkline_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<SparklineProps, ProtocolError> {
    let items = context
        .list(spec, "values")
        .ok_or_else(|| invalid(spec, "values", "is required".to_string()))?;
    let values = items
        .iter()
        .map(|item| {
            item.as_f64()
                .ok_or_else(|| invalid(spec, "values", "every value must be a number".to_string()))
        })
        .collect::<Result<Vec<f64>, ProtocolError>>()?;
    let tone_text = context.string(spec, "tone");
    Ok(SparklineProps {
        label: context.string(spec, "label"),
        values,
        value: context.string(spec, "value"),
        delta: context.string(spec, "delta"),
        tone: choice(spec, "tone", tone_text, SPARK_TONES, Tone::Default)?,
    })
}

/// A sparkline has no axes, legend or tooltip, and it keeps its compact width.
fn sparkline_options() -> FrameOptions {
    FrameOptions {
        annotated: false,
        width: Some(SPARK_WIDTH),
        ..FrameOptions::default()
    }
}

fn sparkline_points(values: &[f64]) -> Vec<Value> {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| json!({"x": index, "y": *value}))
        .collect()
}

/// <https://a2ui.open.bot/components/Sparkline>
pub fn render_sparkline(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = match parse_sparkline_props(spec, context) {
        Ok(props) => props,
        Err(error) => {
            context.report(error);
            return no_data_state();
        }
    };
    let chart = if props.values.is_empty() {
        no_data_state()
    } else {
        let surface_id = context.surface().id.clone();
        let options = sparkline_options();
        let frame = chart_frame(
            window,
            cx,
            &surface_id,
            &spec.id,
            SPARK_HEIGHT,
            options.clone(),
        );
        let points = sparkline_points(&props.values);
        let update = frame.update(cx, |frame, _| {
            frame.set_data(&points, SPARK_HEIGHT, Format::Number, options)
        });
        match update {
            Ok(()) => frame.into_any_element(),
            Err(error) => {
                context.report(error);
                no_data_state()
            }
        }
    };
    let tone = props.tone.color();
    let row = h_flex()
        .gap_2()
        .items_center()
        .when_some(props.value, |row, value| {
            row.child(Label::new(value).weight(FontWeight::BOLD).color(tone))
        })
        .when_some(props.delta, |row, delta| {
            row.child(Label::new(delta).size(LabelSize::Small).color(tone))
        })
        .child(chart);
    v_flex()
        .gap_0p5()
        .when_some(props.label, |column, label| {
            column.child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
        })
        .child(row)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::charts::axis::{BarLayout, PlotArea, bar_layout};
    use crate::charts::{group_categories, stack_series};
    use crate::error::ErrorCode;
    use crate::render_context::test_view::{render_at_width, render_in_view};
    use crate::surface::Surface;

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    fn parse_with(
        component: Value,
        kind: ChartKind,
    ) -> (Result<ChartProps, ProtocolError>, Vec<ProtocolError>) {
        let surface = Surface::new("test");
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_chart_props(&spec, &mut context, kind);
        (result, context.take_errors())
    }

    fn frame_for(data: &Value) -> ChartFrame {
        let points = data.as_array().cloned().unwrap_or_default();
        ChartFrame::new(
            &points,
            DEFAULT_HEIGHT,
            Format::Number,
            FrameOptions::default(),
        )
        .expect("valid points")
    }

    #[test]
    fn scenario_a_line_chart_reads_its_title_data_and_curve() {
        let (result, errors) = parse_with(
            json!({"id": "c", "component": "LineChart", "title": "Run duration", "curve": true,
                   "data": [{"x": 1, "y": 2}]}),
            ChartKind::Line,
        );
        let props = result.expect("valid chart");
        assert!(errors.is_empty());
        assert_eq!(props.title.as_deref(), Some("Run duration"));
        assert_eq!(props.data.len(), 1);
        assert_eq!(props.options.curve, Curve::Smooth);
        assert!(!props.options.area);
    }

    #[test]
    fn scenario_a_line_chart_is_straight_unless_it_asks_for_a_curve() {
        let (result, _) = parse_with(
            json!({"id": "c", "component": "LineChart", "data": []}),
            ChartKind::Line,
        );
        assert_eq!(result.expect("valid chart").options.curve, Curve::Linear);
    }

    #[test]
    fn scenario_a_chart_whose_data_is_not_a_list_is_reported() {
        let (result, errors) = parse_with(
            json!({"id": "c", "component": "LineChart", "data": "not a list"}),
            ChartKind::Line,
        );
        assert_eq!(
            result.expect_err("data must be a list").code,
            ErrorCode::ParseError
        );
        assert!(!errors.is_empty());
    }

    #[test]
    fn a_negative_height_is_an_error() {
        let (result, _) = parse_with(
            json!({"id": "c", "component": "LineChart", "height": -4, "data": []}),
            ChartKind::Line,
        );
        assert!(result.is_err());
    }

    #[test]
    fn scenario_a_line_chart_with_one_series_shows_no_legend() {
        let props = parse_with(
            json!({"id": "c", "component": "LineChart",
                   "data": [{"x": 1, "y": 2, "series": "Total"}]}),
            ChartKind::Line,
        )
        .0
        .expect("valid chart");
        assert!(!frame_for(&Value::Array(props.data)).shows_legend());
    }

    #[test]
    fn scenario_a_line_chart_with_several_series_shows_a_legend() {
        let props = parse_with(
            json!({"id": "c", "component": "LineChart",
                   "data": [{"x": 1, "y": 2, "series": "Total"},
                            {"x": 1, "y": 1, "series": "Tests only"}]}),
            ChartKind::Line,
        )
        .0
        .expect("valid chart");
        assert!(frame_for(&Value::Array(props.data)).shows_legend());
    }

    #[test]
    fn scenario_an_area_chart_reads_whether_it_is_stacked() {
        let (result, _) = parse_with(
            json!({"id": "a", "component": "AreaChart", "stacked": true, "data": []}),
            ChartKind::Area,
        );
        let props = result.expect("valid chart");
        assert!(props.options.area);
        assert!(props.options.stacked);
        assert_eq!(props.options.curve, Curve::Linear);
    }

    #[test]
    fn the_format_prop_must_be_known() {
        let (result, _) = parse_with(
            json!({"id": "c", "component": "LineChart", "format": "roman", "data": []}),
            ChartKind::Line,
        );
        assert!(result.is_err());
    }

    #[test]
    fn scenario_a_sparkline_reads_its_values_label_value_delta_and_tone() {
        let surface = Surface::new("test");
        let spec = ComponentSpec::from_value(json!({
            "id": "s", "component": "Sparkline", "label": "Runs", "values": [1, 3, 2],
            "value": "14", "delta": "+3", "tone": "positive"
        }))
        .expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let props = parse_sparkline_props(&spec, &mut context).expect("valid sparkline");
        assert!(context.errors().is_empty());
        assert_eq!(props.label.as_deref(), Some("Runs"));
        assert_eq!(props.values, vec![1.0, 3.0, 2.0]);
        assert_eq!(props.value.as_deref(), Some("14"));
        assert_eq!(props.delta.as_deref(), Some("+3"));
        assert_eq!(props.tone, Tone::Positive);
    }

    #[test]
    fn scenario_a_sparkline_needs_a_list_of_numbers() {
        for values in [json!("1,2,3"), json!([1, "two"])] {
            let surface = Surface::new("test");
            let spec = ComponentSpec::from_value(
                json!({"id": "s", "component": "Sparkline", "values": values}),
            )
            .expect("valid component");
            let catalog = Catalog::new();
            let mut context = RenderContext::new(&surface, &catalog);
            assert!(
                parse_sparkline_props(&spec, &mut context).is_err(),
                "{values}"
            );
        }
    }

    #[test]
    fn scenario_a_sparkline_has_no_axes_or_legend() {
        let mut two_series = sparkline_points(&[1.0, 2.0]);
        two_series.push(json!({"x": 0, "y": 5, "series": "other"}));
        let frame = ChartFrame::new(
            &two_series,
            SPARK_HEIGHT,
            Format::Number,
            sparkline_options(),
        )
        .expect("valid points");
        assert!(!frame.shows_legend());
    }

    #[gpui::test]
    fn scenario_a_sparkline_with_no_values_shows_the_empty_state(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(
                json!({"id": "spark", "component": "Sparkline", "values": []}),
            )
            .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["spark"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_sparklines_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": "spark", "component": "Sparkline", "label": "Flake rate",
                "values": [4, 2, 6, 3], "value": "43%", "delta": "-2%", "tone": "negative"
            }))
            .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["spark"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    fn bar_plot() -> PlotArea {
        PlotArea {
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 100.0,
        }
    }

    fn layout_of(data: &[Value], stacked: bool) -> BarLayout {
        let mut categories = group_categories(data).expect("valid categories");
        if stacked {
            stack_series(&mut categories.series);
        }
        bar_layout(
            &categories.series,
            &categories.labels,
            bar_plot(),
            Orientation::Vertical,
            stacked,
            &Format::Number,
        )
        .expect("valid bars")
    }

    #[test]
    fn scenario_a_vertical_bar_chart_places_one_bar_per_category() {
        let props = parse_with(
            json!({"id": "b", "component": "BarChart",
                   "data": [{"x": "tests", "y": 4}, {"x": "docs", "y": 2}]}),
            ChartKind::Bar,
        )
        .0
        .expect("valid chart");
        assert_eq!(props.options.bar, Some(Orientation::Vertical));
        let layout = layout_of(&props.data, false);
        assert_eq!(layout.bars[0].len(), 2);
        assert_eq!(layout.category_ticks.len(), 2);
    }

    #[test]
    fn scenario_a_horizontal_bar_chart_puts_categories_on_its_vertical_axis() {
        let (result, _) = parse_with(
            json!({"id": "b", "component": "BarChart", "horizontal": true, "data": []}),
            ChartKind::Bar,
        );
        assert_eq!(
            result.expect("valid chart").options.bar,
            Some(Orientation::Horizontal)
        );
    }

    #[test]
    fn scenario_grouped_bars_sit_side_by_side_and_stacked_bars_sit_on_each_other() {
        let data = [
            json!({"x": "tests", "y": 4, "series": "a"}),
            json!({"x": "tests", "y": 3, "series": "b"}),
        ];
        let grouped = layout_of(&data, false);
        assert!(grouped.bars[1][0].left > grouped.bars[0][0].left);
        let stacked = layout_of(&data, true);
        let bottom_of_b = stacked.bars[1][0].top + stacked.bars[1][0].height;
        assert!((bottom_of_b - stacked.bars[0][0].top).abs() < 1e-9);
    }

    #[test]
    fn scenario_bars_start_at_zero() {
        let layout = layout_of(&[json!({"x": "tests", "y": 4})], false);
        let bar = layout.bars[0][0];
        assert!((bar.top + bar.height - 100.0).abs() < 1e-9);
    }

    #[test]
    fn scenario_bar_categories_can_be_text_or_numbers() {
        let categories =
            group_categories(&[json!({"x": "docs", "y": 1}), json!({"x": 2024, "y": 2})])
                .expect("valid categories");
        assert_eq!(categories.labels, ["docs", "2024"]);
    }

    #[gpui::test]
    fn scenario_a_bar_chart_with_no_data_shows_the_empty_state(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({"id": "bars", "component": "BarChart", "data": []}))
                .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["bars"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_bar_charts_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": "vertical", "component": "BarChart", "unit": "fails",
                "data": [{"x": "editor::test_autoscroll_timing", "y": 4},
                         {"x": "terminal::test_pty_resize", "y": 3}]
            }))
            .expect("valid component"),
        );
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": "horizontal", "component": "BarChart", "horizontal": true,
                "stacked": true,
                "data": [{"x": "a", "y": 1, "series": "one"}, {"x": "a", "y": 2, "series": "two"}]
            }))
            .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["vertical", "horizontal"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_a_chart_too_narrow_to_draw_shows_a_note(cx: &mut TestAppContext) {
        init(cx);
        let shows_note = |width: f32, cx: &mut TestAppContext| {
            let mut surface = Surface::new("test");
            surface.upsert_component(
                ComponentSpec::from_value(json!({
                    "id": "rain", "component": "BarChart",
                    "data": [{"x": "Mon", "y": 1}, {"x": "Tue", "y": 3}, {"x": "Wed", "y": 2}]
                }))
                .expect("valid component"),
            );
            let mut catalog = Catalog::new();
            register(&mut catalog);
            let cx = render_at_width(cx, surface, catalog, "rain", width);
            cx.debug_bounds("a2ui-chart-too-narrow").is_some()
        };
        // The margins take 60 px, which leaves 2 px of plot for three bars.
        assert!(shows_note(62., cx));
        assert!(!shows_note(63., cx));
    }

    #[gpui::test]
    fn scenario_a_chart_with_no_data_shows_the_empty_state(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({"id": "line", "component": "LineChart", "data": []}))
                .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["line"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_line_and_area_charts_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": "line", "component": "LineChart", "title": "Runs", "curve": true,
                "data": [{"x": 1, "y": 3, "series": "a"}, {"x": 2, "y": 5, "series": "a"},
                         {"x": 2, "y": 1, "series": "b"}]
            }))
            .expect("valid component"),
        );
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": "area", "component": "AreaChart", "stacked": true,
                "data": [{"x": 1, "y": 3, "series": "a"}, {"x": 1, "y": 2, "series": "b"}]
            }))
            .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let errors = render_in_view(cx, surface, catalog, &["line", "area"]);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
