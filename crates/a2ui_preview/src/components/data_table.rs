//! The filtering, sorting and paging state behind `DataTable`. It is plain data with no GPUI
//! dependency, so the logic is tested without a window.

use serde_json::Value;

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
    use serde_json::json;

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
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
}
