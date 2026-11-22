//! Every component the catalog registers must have a row in the user guide's component
//! table. See `features/docs.feature`.

use std::fs;
use std::io;
use std::path::Path;

use a2ui_preview::catalog::Catalog;

/// Names with no row in the table, in the order given. A row starts with the name in
/// backticks, as in ``| `Column` | ...``.
fn undocumented_components<'a>(guide: &str, names: &[&'a str]) -> Vec<&'a str> {
    names
        .iter()
        .copied()
        .filter(|name| {
            let row_start = format!("| `{name}` |");
            !guide.lines().any(|line| line.starts_with(&row_start))
        })
        .collect()
}

#[test]
fn undocumented_components_lists_only_the_names_without_a_row() {
    let guide = "| `Text` | `text` | https://example.invalid |\n";
    assert_eq!(
        undocumented_components(guide, &["Text", "Column"]),
        vec!["Column"]
    );
    assert!(undocumented_components(guide, &["Text"]).is_empty());
}

#[test]
fn undocumented_components_ignores_a_name_only_mentioned_in_prose() {
    let guide = "The `Column` component stacks children.\n";
    assert_eq!(undocumented_components(guide, &["Column"]), vec!["Column"]);
}

#[test]
fn scenario_the_user_guide_documents_every_registered_component() -> io::Result<()> {
    let guide_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/fork/a2ui-preview.md");
    let guide = fs::read_to_string(guide_path)?;
    let names = Catalog::with_all_components().names();
    assert!(!names.is_empty(), "the catalog registers no components");
    let missing = undocumented_components(&guide, &names);
    assert!(
        missing.is_empty(),
        "components registered but missing from the user guide's table: {missing:?}"
    );
    Ok(())
}
