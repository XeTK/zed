//! `DataTable` props and the filtering, sorting and paging state behind the table. The state is
//! plain data with no GPUI dependency, so the logic is tested without a window. Props are read
//! through `RenderContext`, like every other component.

use gpui::{
    AnyElement, App, Context, ElementId, Entity, FontWeight, Styled, Subscription, Window, div, px,
};
use serde_json::{Map, Value};
use ui::{Button, Label, Table, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};

use super::layout::{choice, invalid};
use super::report::Tone;
use crate::catalog::Catalog;
use crate::charts::format::{Format, format_value};
use crate::error::ProtocolError;
use crate::formatting::format_date;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub const DEFAULT_PAGE_SIZE: usize = 10;

/// The props carry no currency code, so amounts show in US dollars.
const CURRENCY: &str = "USD";
const DATE_PATTERN: &str = "MMM d, yyyy";
/// Columns do not shrink below this; a table that does not fit scrolls sideways instead.
const MIN_COLUMN_WIDTH: f32 = 80.0;

pub fn register(catalog: &mut Catalog) {
    catalog.register("DataTable", render_data_table);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ColumnFormat {
    #[default]
    Text,
    Number,
    Currency,
    Percent,
    Compact,
    Badge,
    Date,
}

const FORMATS: &[(&str, ColumnFormat)] = &[
    ("text", ColumnFormat::Text),
    ("number", ColumnFormat::Number),
    ("currency", ColumnFormat::Currency),
    ("percent", ColumnFormat::Percent),
    ("compact", ColumnFormat::Compact),
    ("badge", ColumnFormat::Badge),
    ("date", ColumnFormat::Date),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

const ALIGNS: &[(&str, Align)] = &[
    ("left", Align::Left),
    ("center", Align::Center),
    ("right", Align::Right),
];

/// Where a column's text sits. Headers and cells both use it, so a right-aligned number column
/// has a right-aligned heading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    Start,
    Center,
    End,
}

impl Align {
    pub fn placement(self) -> Placement {
        match self {
            Align::Left => Placement::Start,
            Align::Center => Placement::Center,
            Align::Right => Placement::End,
        }
    }
}

fn place<Element: Styled>(element: Element, placement: Placement) -> Element {
    match placement {
        Placement::Start => element,
        Placement::Center => element.justify_center(),
        Placement::End => element.justify_end(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnProps {
    pub key: String,
    pub label: String,
    pub format: ColumnFormat,
    pub align: Align,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataTableProps {
    pub title: Option<String>,
    pub columns: Vec<ColumnProps>,
    pub rows: Vec<Value>,
    pub searchable: bool,
    pub page_size: usize,
}

/// <https://a2ui.open.bot/components/DataTable>. A column without a `label` shows its `key`.
/// A `pageSize` below 1 is an error, and the table falls back to `DEFAULT_PAGE_SIZE`.
pub fn parse_data_table_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<DataTableProps, ProtocolError> {
    let title = context.string(spec, "title");
    let Some(column_values) = context.list(spec, "columns") else {
        return Err(invalid(spec, "columns", "is required".into()));
    };
    let mut columns: Vec<ColumnProps> = Vec::new();
    // By position, for rows written as arrays. A null column keeps its place and is not shown.
    let mut keys = Vec::new();
    for (index, value) in column_values.iter().enumerate() {
        let column = match value {
            Value::Null => {
                keys.push(None);
                continue;
            }
            Value::String(label) => {
                // Two columns with one label must not read the same cell.
                let mut key = label.clone();
                while columns.iter().any(|column| column.key == key) {
                    key = format!("{key}#{index}");
                }
                ColumnProps {
                    key,
                    label: label.clone(),
                    format: ColumnFormat::default(),
                    align: Align::default(),
                }
            }
            value => parse_column(spec, value)?,
        };
        keys.push(Some(column.key.clone()));
        columns.push(column);
    }
    let Some(rows) = context.list(spec, "rows") else {
        return Err(invalid(spec, "rows", "is required".into()));
    };
    let rows = rows.into_iter().map(|row| keyed_row(row, &keys)).collect();
    let searchable = context.bool(spec, "searchable").unwrap_or(false);
    let page_size = match context.number(spec, "pageSize") {
        None => DEFAULT_PAGE_SIZE,
        Some(size) if size.is_finite() && size >= 1.0 => size as usize,
        Some(size) => {
            return Err(invalid(spec, "pageSize", format!("{size} is less than 1")));
        }
    };
    Ok(DataTableProps {
        title,
        columns,
        rows,
        searchable,
        page_size,
    })
}

/// A row written as an array, as an object keyed by column. Extra cells are dropped.
fn keyed_row(row: Value, keys: &[Option<String>]) -> Value {
    match row {
        Value::Array(cells) => Value::Object(
            keys.iter()
                .zip(cells)
                .filter_map(|(key, cell)| Some((key.clone()?, cell)))
                .collect(),
        ),
        row => row,
    }
}

fn parse_column(spec: &ComponentSpec, value: &Value) -> Result<ColumnProps, ProtocolError> {
    let Some(object) = value.as_object() else {
        return Err(invalid(
            spec,
            "columns",
            "each column must be an object".into(),
        ));
    };
    let Some(key) = text_field(object, "key") else {
        return Err(invalid(spec, "columns", "each column needs a `key`".into()));
    };
    let label = text_field(object, "label").unwrap_or_else(|| key.clone());
    let format = choice(
        spec,
        "format",
        text_field(object, "format"),
        FORMATS,
        ColumnFormat::Text,
    )?;
    let align = choice(
        spec,
        "align",
        text_field(object, "align"),
        ALIGNS,
        Align::Left,
    )?;
    Ok(ColumnProps {
        key,
        label,
        format,
        align,
    })
}

fn text_field(object: &Map<String, Value>, name: &str) -> Option<String> {
    object.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// The text a cell shows and searches on. A missing cell is empty.
pub fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

/// Numbers sort before text, so a column with both still has a total order. Numbers compare as
/// numbers and text compares as text.
#[derive(Clone, Debug)]
enum SortKey {
    Number(f64),
    Text(String),
}

impl SortKey {
    fn of(value: &Value) -> Self {
        match value.as_f64() {
            Some(number) => SortKey::Number(number),
            None => SortKey::Text(cell_text(value)),
        }
    }
}

impl Ord for SortKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (SortKey::Number(left), SortKey::Number(right)) => left.total_cmp(right),
            (SortKey::Number(_), SortKey::Text(_)) => std::cmp::Ordering::Less,
            (SortKey::Text(_), SortKey::Number(_)) => std::cmp::Ordering::Greater,
            (SortKey::Text(left), SortKey::Text(right)) => left.cmp(right),
        }
    }
}

impl PartialOrd for SortKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SortKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for SortKey {}

/// Rows are normalised to one cell per column when the table is built, so a short row shows
/// empty cells and extra keys are ignored. Every index below is checked, so ragged data cannot
/// panic.
#[derive(Clone, Debug, Default)]
pub struct TableView {
    column_count: usize,
    rows: Vec<Vec<Value>>,
    query: String,
    sort: Option<Sort>,
    /// The requested page, 0-based. Read it through `current_page`, which clamps it.
    page: usize,
    page_size: usize,
}

impl TableView {
    pub fn new(keys: &[String], rows: &[Value], page_size: usize) -> Self {
        let mut view = Self {
            column_count: 0,
            rows: Vec::new(),
            query: String::new(),
            sort: None,
            page: 0,
            page_size: 1,
        };
        view.update_data(keys, rows, page_size);
        view
    }

    /// Replaces the rows and columns but keeps the search, sort and page, so a surface update
    /// does not reset what the reader is looking at.
    pub fn update_data(&mut self, keys: &[String], rows: &[Value], page_size: usize) {
        self.column_count = keys.len();
        self.rows = rows
            .iter()
            .map(|row| {
                keys.iter()
                    .map(|key| row.get(key.as_str()).cloned().unwrap_or(Value::Null))
                    .collect()
            })
            .collect();
        self.page_size = page_size.max(1);
        self.sort = self.sort.filter(|sort| sort.column < self.column_count);
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// A new search starts again from the first page.
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.page = 0;
    }

    pub fn sort(&self) -> Option<Sort> {
        self.sort
    }

    /// Ascending, then descending, then ascending again for the same column. A new column starts
    /// ascending. An out-of-range column is ignored.
    pub fn toggle_sort(&mut self, column: usize) {
        if column >= self.column_count {
            return;
        }
        self.sort = Some(match self.sort {
            Some(sort) if sort.column == column => Sort {
                column,
                descending: !sort.descending,
            },
            _ => Sort {
                column,
                descending: false,
            },
        });
        self.page = 0;
    }

    /// The indices of the rows that match the search, in display order. The sort is stable, so
    /// rows with equal keys keep their order in both directions.
    pub fn matching_rows(&self) -> Vec<usize> {
        let needle = self.query.trim().to_lowercase();
        let mut indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, cells)| {
                needle.is_empty()
                    || cells
                        .iter()
                        .any(|cell| cell_text(cell).to_lowercase().contains(&needle))
            })
            .map(|(index, _)| index)
            .collect();
        if let Some(sort) = self.sort {
            indices.sort_by(|&left, &right| {
                let ordering = self
                    .sort_key(left, sort.column)
                    .cmp(&self.sort_key(right, sort.column));
                if sort.descending {
                    ordering.reverse()
                } else {
                    ordering
                }
            });
        }
        indices
    }

    fn sort_key(&self, row: usize, column: usize) -> SortKey {
        match self.rows.get(row).and_then(|cells| cells.get(column)) {
            Some(value) => SortKey::of(value),
            None => SortKey::Text(String::new()),
        }
    }

    pub fn row_count(&self) -> usize {
        self.matching_rows().len()
    }

    /// At least one page, even when nothing matches.
    pub fn page_count(&self) -> usize {
        self.row_count().div_ceil(self.page_size).max(1)
    }

    /// The requested page, clamped to the last page.
    pub fn current_page(&self) -> usize {
        self.page.min(self.page_count().saturating_sub(1))
    }

    pub fn next_page(&mut self) {
        let last_page = self.page_count().saturating_sub(1);
        self.page = self.current_page().saturating_add(1).min(last_page);
    }

    pub fn previous_page(&mut self) {
        self.page = self.current_page().saturating_sub(1);
    }

    /// The cells of the rows on the current page, in display order.
    pub fn visible_rows(&self) -> Vec<&[Value]> {
        let matching = self.matching_rows();
        let start = self.current_page() * self.page_size;
        let end = start.saturating_add(self.page_size).min(matching.len());
        matching
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .filter_map(|&index| self.rows.get(index))
            .map(Vec::as_slice)
            .collect()
    }
}

/// The text a cell shows. A value that is not a number shows as written, whatever the format.
/// `Err` only for a value the format cannot read, such as a date that is not ISO 8601.
pub fn display_text(format: ColumnFormat, value: &Value) -> Result<String, ProtocolError> {
    if value.is_null() {
        return Ok(String::new());
    }
    let number_format = match format {
        ColumnFormat::Text | ColumnFormat::Badge => return Ok(cell_text(value)),
        ColumnFormat::Date => return date_text(value),
        ColumnFormat::Number => Format::Number,
        ColumnFormat::Currency => Format::Currency(CURRENCY.to_string()),
        ColumnFormat::Percent => Format::Percent,
        ColumnFormat::Compact => Format::Compact,
    };
    match value.as_f64() {
        Some(number) => format_value(number, &number_format),
        None => Ok(cell_text(value)),
    }
}

fn date_text(value: &Value) -> Result<String, ProtocolError> {
    let mut args = Map::new();
    args.insert("value".to_string(), Value::String(cell_text(value)));
    args.insert("format".to_string(), Value::from(DATE_PATTERN));
    let formatted = format_date(&args)?;
    Ok(formatted
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| cell_text(value)))
}

/// The tone of a badge, read from its text. Words not listed here show the default tone.
pub fn badge_tone(text: &str) -> Tone {
    match text.trim().to_lowercase().as_str() {
        "passed" | "pass" | "ok" | "success" | "done" => Tone::Positive,
        "failed" | "fail" | "error" | "err" => Tone::Negative,
        "flaky" | "warn" | "warning" | "pending" => Tone::Warning,
        _ => Tone::Default,
    }
}

/// `N rows · page X of Y`, with the page counted from 1.
pub fn page_summary(row_count: usize, current_page: usize, page_count: usize) -> String {
    format!(
        "{row_count} rows · page {} of {page_count}",
        current_page.saturating_add(1)
    )
}

/// The search box, and the subscription that copies its text into the table view. The
/// subscription only lives as long as this entity, so it is kept here.
struct SearchBox {
    field: Entity<InputField>,
    _edits: Subscription,
}

impl SearchBox {
    fn new(window: &mut Window, cx: &mut Context<Self>, view: Entity<TableView>) -> Self {
        let field = cx.new(|cx| InputField::new(window, cx, "Search"));
        let editor = field.read(cx).editor().clone();
        let edited_editor = editor.clone();
        let edits = editor.subscribe(
            Box::new(
                move |event: ErasedEditorEvent, _: &mut Window, cx: &mut App| {
                    if !matches!(event, ErasedEditorEvent::BufferEdited) {
                        return;
                    }
                    let query = edited_editor.text(cx);
                    view.update(cx, |table, cx| {
                        table.set_query(&query);
                        cx.notify();
                    });
                },
            ),
            window,
            cx,
        );
        Self {
            field,
            _edits: edits,
        }
    }
}

/// The view state is kept under the same ID as the other stateful components: `a2ui/<surface
/// ID>/<component ID>`. A surface update keeps the search, sort and page for the same ID.
fn table_state(
    window: &mut Window,
    cx: &mut App,
    surface_id: &str,
    component_id: &str,
) -> gpui::Entity<TableView> {
    window.use_keyed_state(
        ElementId::from(format!("a2ui/{surface_id}/{component_id}")),
        cx,
        |_, _| TableView::default(),
    )
}

/// <https://a2ui.open.bot/components/DataTable>
pub fn render_data_table(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_data_table_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        DataTableProps {
            page_size: DEFAULT_PAGE_SIZE,
            ..DataTableProps::default()
        }
    });
    let surface_id = context.surface().id.clone();
    let state = table_state(window, cx, &surface_id, &spec.id);
    let keys: Vec<String> = props
        .columns
        .iter()
        .map(|column| column.key.clone())
        .collect();
    state.update(cx, |view, _| {
        view.update_data(&keys, &props.rows, props.page_size)
    });

    let search_field = props.searchable.then(|| {
        window
            .use_keyed_state(
                ElementId::from(format!("a2ui/{surface_id}/{}/search", spec.id)),
                cx,
                |window, cx| SearchBox::new(window, cx, state.clone()),
            )
            .read(cx)
            .field
            .clone()
    });

    let view = state.read(cx);
    let sort = view.sort();
    let page = view.current_page();
    let page_count = view.page_count();
    let row_count = view.row_count();
    let visible: Vec<Vec<Value>> = view
        .visible_rows()
        .into_iter()
        .map(<[Value]>::to_vec)
        .collect();

    let headers: Vec<AnyElement> = props
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let arrow = match sort {
                Some(sort) if sort.column == index => Some(if sort.descending {
                    IconName::ArrowDown
                } else {
                    IconName::ArrowUp
                }),
                _ => None,
            };
            let sort_state = state.clone();
            let header = div()
                .id(ElementId::from(format!(
                    "a2ui/{surface_id}/{}/sort/{index}",
                    spec.id
                )))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    sort_state.update(cx, |view, cx| {
                        view.toggle_sort(index);
                        cx.notify();
                    });
                })
                .child(
                    Label::new(column.label.clone())
                        .weight(FontWeight::BOLD)
                        .truncate(),
                )
                .when_some(arrow, |this, icon| {
                    this.child(Icon::new(icon).size(IconSize::XSmall))
                });
            place(header, column.align.placement()).into_any_element()
        })
        .collect();

    let mut table = Table::new(props.columns.len())
        .header(headers)
        .empty_table_callback(|_, _| {
            Label::new("No matching rows")
                .color(Color::Muted)
                .into_any_element()
        });
    for cells in visible {
        let row: Vec<AnyElement> = props
            .columns
            .iter()
            .zip(cells.iter())
            .map(|(column, value)| cell_element(context, column, value))
            .collect();
        table = table.row(row);
    }

    let previous_state = state.clone();
    let next_state = state.clone();
    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            Label::new(page_summary(row_count, page, page_count))
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .child(
                    Button::new(
                        ElementId::from(format!("a2ui/{surface_id}/{}/previous", spec.id)),
                        "Previous",
                    )
                    .disabled(page == 0)
                    .on_click(move |_, _, cx| {
                        previous_state.update(cx, |view, cx| {
                            view.previous_page();
                            cx.notify();
                        });
                    }),
                )
                .child(
                    Button::new(
                        ElementId::from(format!("a2ui/{surface_id}/{}/next", spec.id)),
                        "Next",
                    )
                    .disabled(page.saturating_add(1) >= page_count)
                    .on_click(move |_, _, cx| {
                        next_state.update(cx, |view, cx| {
                            view.next_page();
                            cx.notify();
                        });
                    }),
                ),
        );

    let mut element = div().flex().flex_col().gap_2();
    if let Some(title) = props.title {
        element = element.child(Label::new(title).weight(FontWeight::BOLD));
    }
    if let Some(field) = search_field {
        element = element.child(field);
    }
    let columns = div()
        .min_w(px(MIN_COLUMN_WIDTH * props.columns.len() as f32))
        .debug_selector(|| "a2ui-table-columns".to_string())
        .child(table.into_any_element());
    element
        .child(
            div()
                .id(ElementId::from(format!(
                    "a2ui/{surface_id}/{}/scroll",
                    spec.id
                )))
                .overflow_x_scroll()
                .child(columns),
        )
        .child(footer)
        .into_any_element()
}

fn cell_element(context: &mut RenderContext, column: &ColumnProps, value: &Value) -> AnyElement {
    let text = match display_text(column.format, value) {
        Ok(text) => text,
        Err(error) => {
            context.report(error);
            cell_text(value)
        }
    };
    let label = match column.format {
        ColumnFormat::Badge => Label::new(text.clone()).color(badge_tone(&text).color()),
        _ => Label::new(text),
    };
    place(div().w_full().min_w_0().flex(), column.align.placement())
        .child(label.truncate())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_model::DataModel;
    use crate::error::ErrorCode;
    use crate::render_context::test_view::{render_at_width, render_in_view};
    use crate::surface::{ROOT_COMPONENT_ID, Surface};
    use gpui::TestAppContext;
    use serde_json::json;

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
        });
    }

    fn surface_with(component: Value, model: Value) -> Surface {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(model);
        surface.upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        surface
    }

    #[test]
    fn string_columns_and_array_rows_are_read_by_position() {
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "DataTable",
                "columns": ["a", null, "b", "a"],
                "rows": [["1", "hidden", "2", "3", "extra"], ["4"], {"a": "5"}]}),
            parse_data_table_props,
        );
        assert!(errors.is_empty());
        let props = result.expect("table props");
        let keys: Vec<&str> = props
            .columns
            .iter()
            .map(|column| column.key.as_str())
            .collect();
        assert_eq!(keys, ["a", "b", "a#3"]);
        assert_eq!(props.columns[2].label, "a");
        assert_eq!(
            props.rows,
            [
                json!({"a": "1", "b": "2", "a#3": "3"}),
                json!({"a": "4"}),
                json!({"a": "5"}),
            ]
        );
    }

    #[test]
    fn a_label_like_a_suffixed_key_still_gets_its_own_cell() {
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "DataTable",
                "columns": ["a#2", "a", "a"], "rows": [["1", "2", "3"]]}),
            parse_data_table_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result.expect("table props").rows,
            [json!({"a#2": "1", "a": "2", "a#2#2": "3"})]
        );
    }

    #[test]
    fn scenario_cells_show_their_column_format() {
        let shown = |format, value: Value| display_text(format, &value).expect("a valid cell");
        assert_eq!(shown(ColumnFormat::Number, json!(1234.5)), "1,234.5");
        assert_eq!(shown(ColumnFormat::Currency, json!(1234.5)), "$1,234.50");
        assert_eq!(shown(ColumnFormat::Percent, json!(0.25)), "25%");
        assert_eq!(shown(ColumnFormat::Compact, json!(3_400_000)), "3.4M");
        assert_eq!(
            shown(ColumnFormat::Date, json!("2026-11-16T09:12:00")),
            "Nov 16, 2026"
        );
        assert_eq!(shown(ColumnFormat::Badge, json!("passed")), "passed");
        assert_eq!(shown(ColumnFormat::Number, json!("n/a")), "n/a");
        assert_eq!(shown(ColumnFormat::Date, Value::Null), "");
        assert!(display_text(ColumnFormat::Date, &json!("Mon 09:12")).is_err());
    }

    #[test]
    fn scenario_the_footer_shows_the_row_count_and_the_page() {
        assert_eq!(page_summary(10, 1, 3), "10 rows · page 2 of 3");
        assert_eq!(page_summary(0, 0, 1), "0 rows · page 1 of 1");
    }

    #[test]
    fn badge_tone_maps_known_words_and_defaults() {
        assert_eq!(badge_tone("passed"), Tone::Positive);
        assert_eq!(badge_tone(" FAILED "), Tone::Negative);
        assert_eq!(badge_tone("flaky"), Tone::Warning);
        assert_eq!(badge_tone("other"), Tone::Default);
    }

    #[gpui::test]
    fn scenario_typing_in_the_search_box_filters_the_rows(cx: &mut TestAppContext) {
        init(cx);
        let window = cx.add_empty_window();
        let (view, search) = window.update(|window, cx| {
            let view = cx.new(|_| {
                TableView::new(
                    &keys(&["name"]),
                    &[json!({"name": "Alpha"}), json!({"name": "beta"})],
                    10,
                )
            });
            let search = cx.new(|cx| SearchBox::new(window, cx, view.clone()));
            (view, search)
        });
        let editor = window.update(|_, cx| search.read(cx).field.read(cx).editor().clone());
        window.update(|window, cx| editor.set_text("ALP", window, cx));
        window.run_until_parked();
        let (query, row_count) = view.read_with(window, |table, _| {
            (table.query().to_string(), table.row_count())
        });
        assert_eq!(query, "ALP");
        assert_eq!(row_count, 1);
    }

    #[gpui::test]
    fn scenario_a_table_too_wide_for_its_pane_scrolls_sideways(cx: &mut TestAppContext) {
        init(cx);
        let columns_at = |width: f32, cx: &mut TestAppContext| {
            let columns: Vec<Value> = ["day", "sky", "high", "low", "rain", "wind"]
                .iter()
                .map(|key| json!({"key": key}))
                .collect();
            let surface = surface_with(
                json!({
                    "id": ROOT_COMPONENT_ID, "component": "DataTable", "columns": columns,
                    "rows": [{"day": "Mon 16", "sky": "Drizzle", "high": 7.5}]
                }),
                json!({}),
            );
            let cx = render_at_width(
                cx,
                surface,
                Catalog::with_all_components(),
                ROOT_COMPONENT_ID,
                width,
            );
            cx.debug_bounds("a2ui-table-columns")
                .expect("the table was laid out")
                .size
                .width
        };
        assert_eq!(columns_at(300., cx), px(6. * MIN_COLUMN_WIDTH));
        assert_eq!(columns_at(800., cx), px(800.));
    }

    #[gpui::test]
    fn scenario_a_table_renders_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            json!({
                "id": ROOT_COMPONENT_ID,
                "component": "DataTable",
                "title": "Runs",
                "searchable": false,
                "pageSize": 2,
                "columns": [
                    {"key": "run", "label": "Run"},
                    {"key": "minutes", "format": "number", "align": "right"},
                    {"key": "status", "format": "badge"},
                    {"key": "started", "format": "date", "align": "center"}
                ],
                "rows": [
                    {"run": "412", "minutes": 38.2, "status": "passed", "started": "2026-11-16T09:12:00"},
                    {"run": "413", "minutes": 41, "status": "flaky"},
                    {"run": "414"}
                ]
            }),
            json!({}),
        );
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn parse_with<T>(
        component: Value,
        parse: impl FnOnce(&ComponentSpec, &mut RenderContext) -> Result<T, ProtocolError>,
    ) -> (Result<T, ProtocolError>, Vec<ProtocolError>) {
        let surface = Surface::new("test");
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse(&spec, &mut context);
        (result, context.take_errors())
    }

    fn column_cells(view: &TableView, column: usize) -> Vec<String> {
        view.visible_rows()
            .iter()
            .map(|cells| cells.get(column).map(cell_text).unwrap_or_default())
            .collect()
    }

    fn first_cells(view: &TableView) -> Vec<String> {
        column_cells(view, 0)
    }

    fn names_table() -> TableView {
        TableView::new(
            &keys(&["name", "count"]),
            &[
                json!({"name": "beta", "count": 2}),
                json!({"name": "Alpha", "count": 10}),
                json!({"name": "gamma", "count": 1}),
            ],
            10,
        )
    }

    #[test]
    fn scenario_search_matches_any_cell_without_case() {
        let mut view = names_table();
        view.set_query("ALPHA");
        assert_eq!(first_cells(&view), vec!["Alpha"]);
        view.set_query("10");
        assert_eq!(first_cells(&view), vec!["Alpha"]);
        view.set_query("  ");
        assert_eq!(view.row_count(), 3);
    }

    #[test]
    fn scenario_a_new_search_goes_back_to_the_first_page() {
        let mut view = TableView::new(
            &keys(&["name"]),
            &[
                json!({"name": "a"}),
                json!({"name": "b"}),
                json!({"name": "c"}),
            ],
            1,
        );
        view.next_page();
        assert_eq!(view.current_page(), 1);
        view.set_query("c");
        assert_eq!(view.current_page(), 0);
    }

    #[test]
    fn scenario_sorting_toggles_between_ascending_and_descending() {
        let mut view = names_table();
        view.toggle_sort(1);
        assert_eq!(first_cells(&view), vec!["gamma", "beta", "Alpha"]);
        view.toggle_sort(1);
        assert_eq!(first_cells(&view), vec!["Alpha", "beta", "gamma"]);
        view.toggle_sort(0);
        assert_eq!(
            view.sort(),
            Some(Sort {
                column: 0,
                descending: false
            })
        );
        view.toggle_sort(7);
        assert_eq!(
            view.sort(),
            Some(Sort {
                column: 0,
                descending: false
            })
        );
    }

    #[test]
    fn numbers_sort_as_numbers_and_text_as_text() {
        let mut view = TableView::new(
            &keys(&["value"]),
            &[
                json!({"value": 10}),
                json!({"value": 9}),
                json!({"value": "b"}),
                json!({"value": "a"}),
            ],
            10,
        );
        view.toggle_sort(0);
        assert_eq!(first_cells(&view), vec!["9", "10", "a", "b"]);
        view.toggle_sort(0);
        assert_eq!(first_cells(&view), vec!["b", "a", "10", "9"]);
    }

    #[test]
    fn sort_is_stable_in_both_directions() {
        let rows = [
            json!({"group": 1, "id": "first"}),
            json!({"group": 0, "id": "second"}),
            json!({"group": 1, "id": "third"}),
        ];
        let mut view = TableView::new(&keys(&["group", "id"]), &rows, 10);
        view.toggle_sort(0);
        assert_eq!(first_cells(&view), vec!["0", "1", "1"]);
        assert_eq!(column_cells(&view, 1), vec!["second", "first", "third"]);
        view.toggle_sort(0);
        assert_eq!(first_cells(&view), vec!["1", "1", "0"]);
        assert_eq!(column_cells(&view, 1), vec!["first", "third", "second"]);
    }

    #[test]
    fn scenario_mixed_types_in_one_column_sort_numbers_first() {
        let mut view = TableView::new(
            &keys(&["value"]),
            &[
                json!({"value": "n/a"}),
                json!({"value": 10}),
                json!({"value": 2}),
                json!({}),
            ],
            10,
        );
        view.toggle_sort(0);
        assert_eq!(first_cells(&view), vec!["2", "10", "", "n/a"]);
    }

    #[test]
    fn ragged_rows_show_empty_cells_and_ignore_extra_keys() {
        let rows = [
            json!({"name": "short"}),
            json!({"name": "long", "count": 3, "extra": "ignored"}),
            json!("not an object"),
        ];
        let mut view = TableView::new(&keys(&["name", "count"]), &rows, 10);
        view.toggle_sort(1);
        view.toggle_sort(1);
        assert_eq!(view.row_count(), 3);
        view.set_query("ignored");
        assert_eq!(view.row_count(), 0);
        view.set_query("");
        let cells: Vec<Vec<String>> = view
            .visible_rows()
            .iter()
            .map(|row| row.iter().map(|cell| cell_text(cell)).collect())
            .collect();
        assert!(cells.contains(&vec!["short".to_string(), String::new()]));
        assert!(cells.contains(&vec![String::new(), String::new()]));
    }

    #[test]
    fn scenario_paging_stops_at_the_first_and_last_page() {
        let mut view = TableView::new(
            &keys(&["n"]),
            &[json!({"n": 1}), json!({"n": 2}), json!({"n": 3})],
            2,
        );
        assert_eq!(view.page_count(), 2);
        view.previous_page();
        assert_eq!(view.current_page(), 0);
        view.next_page();
        view.next_page();
        assert_eq!(view.current_page(), 1);
        assert_eq!(first_cells(&view), vec!["3"]);
    }

    #[test]
    fn paging_clamps_when_the_data_shrinks() {
        let mut view = TableView::new(
            &keys(&["n"]),
            &[json!({"n": 1}), json!({"n": 2}), json!({"n": 3})],
            1,
        );
        view.next_page();
        view.next_page();
        assert_eq!(view.current_page(), 2);
        view.update_data(&keys(&["n"]), &[json!({"n": 1})], 1);
        assert_eq!(view.current_page(), 0);
        assert_eq!(view.page_count(), 1);
    }

    #[test]
    fn a_zero_page_size_is_treated_as_one() {
        let view = TableView::new(&keys(&["n"]), &[json!({"n": 1}), json!({"n": 2})], 0);
        assert_eq!(view.page_count(), 2);
    }

    #[test]
    fn scenario_an_empty_result_has_one_empty_page() {
        let mut view = names_table();
        view.set_query("no such row");
        assert_eq!(view.row_count(), 0);
        assert_eq!(view.page_count(), 1);
        assert_eq!(view.current_page(), 0);
        assert!(view.visible_rows().is_empty());
    }

    #[test]
    fn update_data_keeps_search_sort_and_page() {
        let mut view = names_table();
        view.toggle_sort(1);
        view.toggle_sort(1);
        view.set_query("a");
        view.update_data(
            &keys(&["name", "count"]),
            &[json!({"name": "a"}), json!({"name": "b"})],
            1,
        );
        assert_eq!(view.query(), "a");
        assert_eq!(
            view.sort(),
            Some(Sort {
                column: 1,
                descending: true
            })
        );
        view.update_data(&keys(&["name"]), &[json!({"name": "a"})], 1);
        assert_eq!(view.sort(), None);
    }

    #[test]
    fn scenario_a_numeric_column_header_is_right_aligned() {
        assert_eq!(Align::Right.placement(), Placement::End);
        assert_eq!(Align::Center.placement(), Placement::Center);
        assert_eq!(Align::Left.placement(), Placement::Start);
        let (result, _) = parse_with(
            json!({
                "id": "t", "component": "DataTable",
                "columns": [{"key": "minutes", "format": "number", "align": "right"}],
                "rows": []
            }),
            parse_data_table_props,
        );
        let props = result.expect("valid table");
        assert_eq!(props.columns[0].align.placement(), Placement::End);
    }

    #[test]
    fn parse_reads_columns_rows_and_defaults() {
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "DataTable", "title": "Runs", "searchable": true,
                "pageSize": 7,
                "columns": [{"key": "run", "label": "Run"}, {"key": "minutes", "format": "number", "align": "right"}, {"key": "status", "format": "badge"}],
                "rows": [{"run": "1", "minutes": 4.5, "status": "ok"}]}),
            parse_data_table_props,
        );
        assert!(errors.is_empty());
        let props = result.expect("valid props");
        assert_eq!(props.title.as_deref(), Some("Runs"));
        assert!(props.searchable);
        assert_eq!(props.page_size, 7);
        assert_eq!(props.rows.len(), 1);
        assert_eq!(props.columns[0].label, "Run");
        assert_eq!(props.columns[1].label, "minutes");
        assert_eq!(props.columns[1].format, ColumnFormat::Number);
        assert_eq!(props.columns[1].align, Align::Right);
        assert_eq!(props.columns[2].format, ColumnFormat::Badge);
        assert_eq!(props.columns[2].align, Align::Left);
    }

    #[test]
    fn parse_uses_defaults_for_optional_props() {
        let (result, _) = parse_with(
            json!({"id": "t", "component": "DataTable", "columns": [{"key": "a"}], "rows": []}),
            parse_data_table_props,
        );
        let props = result.expect("valid props");
        assert_eq!(props.title, None);
        assert!(!props.searchable);
        assert_eq!(props.page_size, DEFAULT_PAGE_SIZE);
    }

    #[test]
    fn parse_reports_missing_columns_and_rows() {
        let (result, _) = parse_with(
            json!({"id": "t", "component": "DataTable", "rows": []}),
            parse_data_table_props,
        );
        assert_eq!(
            result.expect_err("columns are required").code,
            ErrorCode::ParseError
        );
        let (result, _) = parse_with(
            json!({"id": "t", "component": "DataTable", "columns": [{"key": "a"}]}),
            parse_data_table_props,
        );
        assert_eq!(
            result.expect_err("rows are required").code,
            ErrorCode::ParseError
        );
    }

    #[test]
    fn parse_rejects_bad_columns_and_page_sizes() {
        for columns in [
            json!([42]),
            json!([{"label": "no key"}]),
            json!([{"key": "a", "format": "sparkline"}]),
            json!([{"key": "a", "align": "justify"}]),
        ] {
            let (result, _) = parse_with(
                json!({"id": "t", "component": "DataTable", "columns": columns, "rows": []}),
                parse_data_table_props,
            );
            assert_eq!(
                result.expect_err("invalid column").code,
                ErrorCode::ParseError
            );
        }
        let (result, _) = parse_with(
            json!({"id": "t", "component": "DataTable", "columns": [], "rows": [], "pageSize": 0}),
            parse_data_table_props,
        );
        assert!(
            result
                .expect_err("pageSize must be at least 1")
                .message
                .contains("pageSize")
        );
    }
}
