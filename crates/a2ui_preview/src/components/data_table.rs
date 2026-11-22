//! `DataTable` props and the filtering, sorting and paging state behind the table. The state is
//! plain data with no GPUI dependency, so the logic is tested without a window. Props are read
//! through `RenderContext`, like every other component.

use serde_json::{Map, Value};

use super::layout::{choice, invalid};
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub const DEFAULT_PAGE_SIZE: usize = 10;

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

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnProps {
    pub key: String,
    pub label: String,
    pub format: ColumnFormat,
    pub align: Align,
}

#[derive(Clone, Debug, PartialEq)]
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
    let columns = column_values
        .iter()
        .map(|value| parse_column(spec, value))
        .collect::<Result<Vec<_>, _>>()?;
    let Some(rows) = context.list(spec, "rows") else {
        return Err(invalid(spec, "rows", "is required".into()));
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::error::ErrorCode;
    use crate::surface::Surface;
    use serde_json::json;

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
            json!(["not an object"]),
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
