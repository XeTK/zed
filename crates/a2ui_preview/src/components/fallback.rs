//! Fallbacks for components the preview does not render yet. `Video`, `HtmlView` and `Map`
//! show a card with what they would show and a way out. The interactive components show a
//! chip. `Tabs` and `Modal` still render their children, so that content is not lost. The
//! chips are placeholders until #157.

use gpui::{AnyElement, App, FontWeight, Window, div};
use serde_json::Value;
use ui::{Chip, prelude::*};

use super::inline::is_allowed_href;
use crate::catalog::Catalog;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

/// `HtmlView` code past this many lines is cut off, with a note of how many were left out.
const CODE_LINES: usize = 40;

/// Interactive components. Each one has a catalog entry, but the preview cannot act on it yet.
const INTERACTIVE: &[&str] = &[
    "Button",
    "ButtonGroup",
    "TextField",
    "CheckBox",
    "ChoicePicker",
    "Slider",
    "DateTimeInput",
    "Tabs",
    "Modal",
    "FollowUp",
];

pub fn register(catalog: &mut Catalog) {
    catalog.register("Video", render_video);
    catalog.register("HtmlView", render_html_view);
    catalog.register("Map", render_map);
    for &name in INTERACTIVE {
        catalog.register(name, render_interactive);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoProps {
    pub title: Option<String>,
    pub url: Option<String>,
    /// The URL, only when `Link` would accept it.
    pub link: Option<String>,
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>, which lists
/// `url` and `posterUrl`. `title` is not in the catalog, so it is read only when present.
pub fn parse_video_props(spec: &ComponentSpec, context: &mut RenderContext) -> VideoProps {
    let url = context.string(spec, "url");
    let link = url.clone().filter(|url| is_allowed_href(url));
    VideoProps {
        title: context.string(spec, "title"),
        url,
        link,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HtmlViewProps {
    pub title: Option<String>,
    pub html: Option<String>,
    /// The page does not list `url`. It is read when present so a link card is possible, as the
    /// fallback spec asks.
    pub link: Option<String>,
}

/// <https://a2ui.open.bot/components/HtmlView>. The page lists `html`, `title`, `height` and
/// `width`. `height` and `width` do not apply to a fallback.
pub fn parse_html_view_props(spec: &ComponentSpec, context: &mut RenderContext) -> HtmlViewProps {
    let url = context.string(spec, "url");
    HtmlViewProps {
        title: context.string(spec, "title"),
        html: context.string(spec, "html"),
        link: url.filter(|url| is_allowed_href(url)),
    }
}

/// The first `max_lines` lines of `text`, and how many lines were left out.
pub fn truncate_lines(text: &str, max_lines: usize) -> (String, usize) {
    let total = text.lines().count();
    let shown: Vec<&str> = text.lines().take(max_lines).collect();
    (shown.join("\n"), total.saturating_sub(max_lines))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapProps {
    pub label: Option<String>,
    /// Latitude and longitude, both inside their valid ranges.
    pub point: Option<(f64, f64)>,
}

/// Reads `lat` and `lng` from an object, and refuses values outside the valid ranges.
fn coordinates(object: &Value) -> Option<(f64, f64)> {
    let lat = object.get("lat")?.as_f64()?;
    let lng = object.get("lng")?.as_f64()?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lng)).then_some((lat, lng))
}

/// <https://a2ui.open.bot/components/Map>. The page gives no top-level `lat` and `lng`: the
/// point is the `center`, or else the first marker with coordinates. `selected` names the
/// label, and a marker's `label` is used when `selected` is absent.
pub fn parse_map_props(spec: &ComponentSpec, context: &mut RenderContext) -> MapProps {
    let selected = context.string(spec, "selected");
    let center = context.value(spec, "center");
    let center_point = center.as_ref().and_then(coordinates);
    let markers = context.list(spec, "markers").unwrap_or_default();
    let marker = markers.iter().find(|marker| coordinates(marker).is_some());
    let marker_point = marker.and_then(coordinates);
    let marker_label = marker
        .and_then(|marker| marker.get("label"))
        .and_then(Value::as_str)
        .map(str::to_string);
    MapProps {
        label: selected.or(marker_label),
        point: center_point.or(marker_point),
    }
}

pub fn openstreetmap_url((lat, lng): (f64, f64)) -> String {
    format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lng}")
}

/// The ID of the first tab's child, which `Tabs` renders in place of the whole component.
fn first_tab_child(spec: &ComponentSpec) -> Option<String> {
    match spec.prop("tabs") {
        Some(Value::Array(tabs)) => tabs.first()?.get("child")?.as_str().map(str::to_string),
        _ => None,
    }
}

fn fallback_card(
    id: &str,
    name: &'static str,
    lines: Vec<String>,
    link: Option<(String, &'static str)>,
    cx: &App,
) -> AnyElement {
    let border = cx.theme().colors().border;
    div()
        .p_2()
        .rounded_sm()
        .border_1()
        .border_color(border)
        .flex()
        .flex_col()
        .gap_1()
        .child(Label::new(name).weight(FontWeight::BOLD))
        .children(lines.into_iter().map(|line| {
            Label::new(line)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        }))
        .when_some(link, |card, (href, text)| {
            card.child(
                div()
                    .id(format!("{id}/link"))
                    .on_click(move |_, _, cx| cx.open_url(&href))
                    .child(Label::new(text).color(Color::Accent).underline()),
            )
        })
        .into_any_element()
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>
pub fn render_video(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_video_props(spec, context);
    let shows = props
        .title
        .or(props.url)
        .unwrap_or_else(|| "No title or URL".to_string());
    fallback_card(
        &spec.id,
        "Video",
        vec![shows],
        props.link.map(|href| (href, "Open in browser")),
        cx,
    )
}

/// <https://a2ui.open.bot/components/HtmlView>
pub fn render_html_view(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_html_view_props(spec, context);
    if let Some(href) = props.link {
        let lines = props.title.into_iter().collect();
        return fallback_card(
            &spec.id,
            "HtmlView",
            lines,
            Some((href, "Open in browser")),
            cx,
        );
    }
    let Some(html) = props.html else {
        return fallback_card(
            &spec.id,
            "HtmlView",
            vec!["No HTML or URL".to_string()],
            None,
            cx,
        );
    };
    let (code, hidden_lines) = truncate_lines(&html, CODE_LINES);
    let color = cx.theme().colors().element_background;
    let header = props.title.unwrap_or_else(|| "HtmlView".to_string());
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            Label::new(header)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .child(
            div()
                .font_buffer(cx)
                .p_2()
                .rounded_sm()
                .bg(color)
                .child(SharedString::from(code)),
        )
        .when(hidden_lines > 0, |column| {
            column.child(
                Label::new(format!("{hidden_lines} more lines not shown"))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Map>
pub fn render_map(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_map_props(spec, context);
    let Some((lat, lng)) = props.point else {
        let lines = vec![props.label.unwrap_or_else(|| "No location".to_string())];
        return fallback_card(&spec.id, "Map", lines, None, cx);
    };
    let place = props.label.unwrap_or_else(|| "Location".to_string());
    fallback_card(
        &spec.id,
        "Map",
        vec![format!("{place} ({lat:.4}, {lng:.4})")],
        Some((openstreetmap_url((lat, lng)), "Open in OpenStreetMap")),
        cx,
    )
}

/// The muted chip for an interactive component. `Tabs` shows its first tab and `Modal` its
/// content, so their children still reach the screen.
pub fn render_interactive(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let name = spec.component.clone();
    let hint = if name == "TextField" {
        context.string(spec, "placeholder")
    } else {
        context.string(spec, "label")
    };
    let mut element = v_flex().gap_1().child(
        Chip::new(format!("{name}: interactive, not available in the preview"))
            .label_color(Color::Muted),
    );
    if let Some(hint) = hint {
        element = element.child(Label::new(hint).size(LabelSize::XSmall).color(Color::Muted));
    }
    if name == "Tabs" {
        if let Some(child) = first_tab_child(spec) {
            element = element.child(context.render_component(&child, window, cx));
        }
    }
    if name == "Modal" {
        element = element.children(context.child(spec, "content", window, cx));
    }
    element.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use serde_json::json;

    use crate::data_model::DataModel;
    use crate::error::{ErrorCode, ProtocolError};
    use crate::render_context::test_view::render_in_view;
    use crate::surface::{ROOT_COMPONENT_ID, Surface, SurfaceStore};

    fn parse_with<T>(
        component: Value,
        model: Value,
        parse: impl FnOnce(&ComponentSpec, &mut RenderContext) -> T,
    ) -> (T, Vec<ProtocolError>) {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(model);
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse(&spec, &mut context);
        (result, context.take_errors())
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
        });
    }

    #[test]
    fn video_reads_its_title_and_links_only_a_safe_url() {
        let (props, errors) = parse_with(
            json!({"id": "v", "component": "Video", "url": "https://a.test/v.mp4", "title": "Demo"}),
            json!({}),
            parse_video_props,
        );
        assert_eq!(
            props,
            VideoProps {
                title: Some("Demo".to_string()),
                url: Some("https://a.test/v.mp4".to_string()),
                link: Some("https://a.test/v.mp4".to_string()),
            }
        );
        assert!(errors.is_empty());

        let (props, _) = parse_with(
            json!({"id": "v", "component": "Video", "url": "file:///etc/passwd"}),
            json!({}),
            parse_video_props,
        );
        assert_eq!(props.url.as_deref(), Some("file:///etc/passwd"));
        assert_eq!(props.link, None);

        let (props, _) = parse_with(
            json!({"id": "v", "component": "Video"}),
            json!({}),
            parse_video_props,
        );
        assert_eq!(props, VideoProps::default());
    }

    #[test]
    fn html_view_links_a_url_and_otherwise_keeps_the_html() {
        let (props, _) = parse_with(
            json!({"id": "h", "component": "HtmlView", "html": "<h1>x</h1>", "title": "Cov"}),
            json!({}),
            parse_html_view_props,
        );
        assert_eq!(props.html.as_deref(), Some("<h1>x</h1>"));
        assert_eq!(props.title.as_deref(), Some("Cov"));
        assert_eq!(props.link, None);

        let (props, _) = parse_with(
            json!({"id": "h", "component": "HtmlView", "url": "https://a.test/r"}),
            json!({}),
            parse_html_view_props,
        );
        assert_eq!(props.link.as_deref(), Some("https://a.test/r"));

        let (props, _) = parse_with(
            json!({"id": "h", "component": "HtmlView", "url": "javascript:alert(1)"}),
            json!({}),
            parse_html_view_props,
        );
        assert_eq!(props.link, None);
    }

    #[test]
    fn truncate_lines_keeps_at_most_the_given_lines_and_counts_the_rest() {
        assert_eq!(truncate_lines("", 40), (String::new(), 0));
        assert_eq!(truncate_lines("a\nb", 40), ("a\nb".to_string(), 0));
        let text: String = (0..41).map(|n| format!("{n}\n")).collect();
        let (shown, hidden) = truncate_lines(&text, 40);
        assert_eq!(shown.lines().count(), 40);
        assert_eq!(hidden, 1);
        let (shown, hidden) = truncate_lines("one\ntwo\nthree", 2);
        assert_eq!((shown.as_str(), hidden), ("one\ntwo", 1));
    }

    #[test]
    fn map_reads_the_center_then_the_first_marker_with_coordinates() {
        let (props, _) = parse_with(
            json!({
                "id": "m", "component": "Map", "selected": "Runner",
                "center": {"lat": 51.5, "lng": -0.12},
                "markers": [{"label": "Other", "lat": 1.0, "lng": 2.0}]
            }),
            json!({}),
            parse_map_props,
        );
        assert_eq!(props.point, Some((51.5, -0.12)));
        assert_eq!(props.label.as_deref(), Some("Runner"));

        let (props, _) = parse_with(
            json!({
                "id": "m", "component": "Map",
                "markers": [{"lat": 91.0, "lng": 0.0}, {"label": "Lab", "lat": 10.0, "lng": 20.0}]
            }),
            json!({}),
            parse_map_props,
        );
        assert_eq!(props.point, Some((10.0, 20.0)));
        assert_eq!(props.label.as_deref(), Some("Lab"));

        let (props, _) = parse_with(
            json!({"id": "m", "component": "Map", "center": {"lat": 0.0, "lng": 200.0}}),
            json!({}),
            parse_map_props,
        );
        assert_eq!(props.point, None);
    }

    #[test]
    fn openstreetmap_link_carries_the_coordinates() {
        assert_eq!(
            openstreetmap_url((51.5, -0.12)),
            "https://www.openstreetmap.org/?mlat=51.5&mlon=-0.12"
        );
    }

    #[test]
    fn a_tabs_first_child_is_the_first_tab_of_the_list() {
        let tabs = |value: Value| ComponentSpec::from_value(value).expect("valid component");
        let first = tabs(json!({
            "id": "t", "component": "Tabs",
            "tabs": [{"title": "Log", "child": "log"}, {"title": "Trace", "child": "trace"}]
        }));
        assert_eq!(first_tab_child(&first).as_deref(), Some("log"));
        let empty = tabs(json!({"id": "t", "component": "Tabs", "tabs": []}));
        assert_eq!(first_tab_child(&empty), None);
        let not_a_list = tabs(json!({"id": "t", "component": "Tabs", "tabs": "log"}));
        assert_eq!(first_tab_child(&not_a_list), None);
        let no_child = tabs(json!({"id": "t", "component": "Tabs", "tabs": [{"title": "x"}]}));
        assert_eq!(first_tab_child(&no_child), None);
    }

    #[gpui::test]
    fn scenario_an_unsafe_video_url_renders_a_card_without_a_link(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("video");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": ROOT_COMPONENT_ID, "component": "Video", "url": "file:///etc/passwd"
            }))
            .expect("valid component"),
        );
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert_eq!(errors, Vec::new());
    }

    #[gpui::test]
    fn scenario_unsupported_components_render_fallbacks_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut store = SurfaceStore::default();
        assert!(
            store
                .apply_jsonl(include_str!("../../fixtures/gaps.a2ui.jsonl"))
                .is_empty()
        );
        let surface = store
            .surface("gaps")
            .expect("the fixture creates its surface")
            .clone();
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert!(
            errors
                .iter()
                .all(|error| error.code != ErrorCode::UnknownComponent),
            "{errors:?}"
        );
        assert_eq!(errors, Vec::new());
    }

    #[gpui::test]
    fn scenario_tabs_and_modals_render_their_children(cx: &mut TestAppContext) {
        init(cx);
        let mut store = SurfaceStore::default();
        assert!(
            store
                .apply_jsonl(include_str!("../../fixtures/gaps.a2ui.jsonl"))
                .is_empty()
        );
        let surface = store
            .surface("gaps")
            .expect("the fixture creates its surface")
            .clone();
        assert!(surface.component("tab-log").is_some());
        assert!(surface.component("modal-body").is_some());
        let errors = render_in_view(
            cx,
            surface,
            Catalog::with_all_components(),
            &["tabs", "modal"],
        );
        assert_eq!(errors, Vec::new());
    }
}
