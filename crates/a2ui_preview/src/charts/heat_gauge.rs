//! `Heatmap` draws a grid of `{x, y, value}` cells. Each cell is shaded from the element
//! background towards the theme's error colour, in proportion to its value.

use gpui::{AnyElement, App, ElementId, FontWeight, Window, div};
use serde_json::Value;
use ui::Tooltip;
use ui::prelude::*;

use crate::binding::{expression_error, kind};
use crate::catalog::Catalog;
use crate::charts::basic::{FORMATS, FormatName, format_of};
use crate::charts::category_label;
use crate::charts::format::{Format, format_value};
use crate::components::layout::{choice, invalid, non_negative};
use crate::components::report::{EmptyStateProps, empty_state};
use crate::error::ProtocolError;
use crate::formatting::number_argument;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Heatmap", render_heatmap);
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
    use crate::render_context::test_view::render_in_view;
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
}
