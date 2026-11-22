//! Component registrations. Each component module adds its `register` call here.

pub mod data_table;
pub mod fallback;
pub mod icon;
pub mod inline;
pub mod layout;
pub mod media;
pub mod report;
pub mod text;

use crate::catalog::Catalog;

pub fn register_all(catalog: &mut Catalog) {
    layout::register(catalog);
    text::register(catalog);
    inline::register(catalog);
    media::register(catalog);
    icon::register(catalog);
    report::register(catalog);
    data_table::register(catalog);
    fallback::register(catalog);
    crate::charts::basic::register(catalog);
    crate::charts::heat_gauge::register(catalog);
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use crate::catalog::Catalog;
    use crate::error::ErrorCode;
    use crate::render_context::test_view::render_in_view;
    use crate::surface::{ROOT_COMPONENT_ID, SurfaceStore};

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            // The DataTable search box needs the editor factory, which is process-global and
            // otherwise only set by whichever test happens to run `editor::init` first.
            editor::init(cx);
        });
    }

    /// Renders the flake report. Components from other work packages are expected to be
    /// unknown here, so only errors for this package's components are a failure.
    #[gpui::test]
    fn scenario_the_flake_report_renders_its_layout_and_text_components(cx: &mut TestAppContext) {
        init(cx);
        let mut store = SurfaceStore::default();
        assert!(
            store
                .apply_jsonl(include_str!("../fixtures/flake-report.a2ui.jsonl"))
                .is_empty()
        );
        let surface = store
            .surface("ci-flake-report")
            .expect("the fixture creates its surface")
            .clone();
        let catalog = Catalog::with_all_components();
        let ours = catalog.names();
        let errors = render_in_view(cx, surface, catalog, &[ROOT_COMPONENT_ID]);
        let reported_for_ours: Vec<_> = errors
            .iter()
            .filter(|error| {
                ours.iter()
                    .any(|name| error.message.starts_with(&format!("{name} ")))
            })
            .collect();
        assert!(reported_for_ours.is_empty(), "{reported_for_ours:?}");
        assert!(
            errors
                .iter()
                .all(|error| error.code == ErrorCode::UnknownComponent),
            "{errors:?}"
        );
        // The card holds one child, a Column. Its children reach the errors only if the
        // card rendered its child and the Column rendered its children, so these three
        // names prove the card's content rendered.
        for name in ["ButtonGroup", "TextField", "CheckBox"] {
            assert!(
                errors
                    .iter()
                    .any(|error| error.message.starts_with(&format!("{name} "))),
                "the card's content should reach {name}"
            );
        }
    }
}
