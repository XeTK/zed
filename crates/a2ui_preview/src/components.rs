//! Component registrations. Each component module adds its `register` call here.

pub mod data_table;
pub mod fallback;
pub mod icon;
pub mod inline;
pub mod layout;
pub mod media;
pub mod report;
pub mod text;
pub mod workflow_graph;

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
    crate::form::register(catalog);
    workflow_graph::register(catalog);
    crate::charts::basic::register(catalog);
    crate::charts::heat_gauge::register(catalog);
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use crate::catalog::Catalog;
    use crate::render_context::test_view::{render_at_width, render_in_view};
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

    /// Renders the flake report. Every component in it has a renderer, so it reports nothing.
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
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert_eq!(errors, Vec::new());
    }

    /// A Stack-rooted `.oui` report. Every component in it has a renderer.
    #[gpui::test]
    fn scenario_a_stack_report_renders_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let (surface, errors) =
            crate::openui::parse_report(include_str!("../fixtures/stack-root.oui"));
        assert_eq!(errors, Vec::new());
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert_eq!(errors, Vec::new());
    }

    /// The report has a `Carousel`, which the library lacks: it is listed once, by the
    /// evaluator, and the renderers add nothing.
    #[gpui::test]
    fn scenario_a_report_with_an_unknown_component_renders_everything_around_it(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let (surface, parse_errors) =
            crate::openui::parse_report(include_str!("../fixtures/stack-unknown.oui"));
        assert_eq!(parse_errors.len(), 1, "{parse_errors:?}");
        assert_eq!(
            parse_errors[0].code,
            crate::error::ErrorCode::UnknownComponent
        );
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert_eq!(errors, Vec::new());
    }

    fn weather_surface() -> crate::surface::Surface {
        let mut store = SurfaceStore::default();
        assert!(
            store
                .apply_jsonl(include_str!("../fixtures/weather.a2ui.jsonl"))
                .is_empty()
        );
        store
            .surface("maidenhead-weather")
            .expect("the fixture creates its surface")
            .clone()
    }

    /// The report that showed the layout problems in #183: a stat group, a callout, a row of
    /// a line chart, a bar chart and a gauge, and a table.
    #[gpui::test]
    fn scenario_the_weather_report_fits_a_narrow_pane(cx: &mut TestAppContext) {
        init(cx);
        let errors = render_in_view(
            cx,
            weather_surface(),
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert_eq!(errors, Vec::new());

        let cx = render_at_width(
            cx,
            weather_surface(),
            Catalog::with_all_components(),
            ROOT_COMPONENT_ID,
            300.,
        );
        let stat = |cx: &mut gpui::VisualTestContext, selector| {
            cx.debug_bounds(selector).expect("the stat was laid out")
        };
        let (first, second, third) = (
            stat(cx, "a2ui-stat-0"),
            stat(cx, "a2ui-stat-1"),
            stat(cx, "a2ui-stat-2"),
        );
        assert_eq!(first.size.width, second.size.width);
        assert!(second.left() >= first.right());
        assert!(third.top() >= first.bottom(), "the third stat wraps");
        assert!(cx.debug_bounds("a2ui-chart-too-narrow").is_none());
        let gauge = cx
            .debug_bounds("a2ui-gauge-arc")
            .expect("the gauge was laid out");
        assert!(gauge.right() <= gpui::px(300.));
    }
}
