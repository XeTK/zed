//! Inline elements: `Badge`, `TagList` and `Link`. Each `parse_*_props` reads props
//! through `RenderContext` and has no GPUI dependency; each `render_*` only builds
//! `ui::Chip`, `ui::Label` and `div` elements from the parsed props.

use gpui::{AnyElement, App, Window, div, px};
use serde_json::Value;
use ui::{Chip, prelude::*};

use super::layout::{choice, invalid};
use crate::catalog::Catalog;
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Badge", render_badge);
    catalog.register("TagList", render_tag_list);
    catalog.register("Link", render_link);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BadgeColor {
    #[default]
    Secondary,
    Success,
    Danger,
    Warning,
    Info,
    Discovery,
}

const BADGE_COLORS: &[(&str, BadgeColor)] = &[
    ("secondary", BadgeColor::Secondary),
    ("success", BadgeColor::Success),
    ("danger", BadgeColor::Danger),
    ("warning", BadgeColor::Warning),
    ("info", BadgeColor::Info),
    ("discovery", BadgeColor::Discovery),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BadgeSize {
    Sm,
    #[default]
    Md,
    Lg,
}

const BADGE_SIZES: &[(&str, BadgeSize)] = &[
    ("sm", BadgeSize::Sm),
    ("md", BadgeSize::Md),
    ("lg", BadgeSize::Lg),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BadgeProps {
    pub label: String,
    pub color: BadgeColor,
    pub size: BadgeSize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagListProps {
    pub items: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkProps {
    pub text: String,
    pub href: String,
}

/// <https://a2ui.open.bot/components/Badge>. `variant`, `pill`, `fontWeight`, `maxWidth`
/// and `padding` are not rendered yet.
pub fn parse_badge_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<BadgeProps, ProtocolError> {
    let label = context
        .string(spec, "label")
        .ok_or_else(|| invalid(spec, "label", "is required".to_string()))?;
    let color = context.string(spec, "color");
    let size = context.string(spec, "size");
    Ok(BadgeProps {
        label,
        color: choice(spec, "color", color, BADGE_COLORS, BadgeColor::Secondary)?,
        size: choice(spec, "size", size, BADGE_SIZES, BadgeSize::Md)?,
    })
}

/// `TagList` is not documented on the CopilotKit page, so this reads a list named `items`.
/// Entries that are not strings are shown as their JSON text.
pub fn parse_tag_list_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<TagListProps, ProtocolError> {
    let items = context
        .list(spec, "items")
        .unwrap_or_default()
        .into_iter()
        .map(|item| match item {
            Value::String(text) => text,
            other => other.to_string(),
        })
        .collect();
    Ok(TagListProps { items })
}

/// <https://a2ui.open.bot/components/Link>. Only `http`, `https` and `mailto` links are
/// accepted, the schemes the page says work.
pub fn parse_link_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<LinkProps, ProtocolError> {
    let text = context
        .string(spec, "text")
        .ok_or_else(|| invalid(spec, "text", "is required".to_string()))?;
    let href = context
        .string(spec, "href")
        .ok_or_else(|| invalid(spec, "href", "is required".to_string()))?;
    if !is_allowed_href(&href) {
        return Err(invalid(
            spec,
            "href",
            format!("{href:?} is not an http, https or mailto link"),
        ));
    }
    Ok(LinkProps { text, href })
}

/// The URL check `Link` uses, shared with the fallback cards that link out.
pub(crate) fn is_allowed_href(href: &str) -> bool {
    let lower = href.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

fn badge_color(color: BadgeColor) -> Color {
    match color {
        BadgeColor::Secondary => Color::Muted,
        BadgeColor::Success => Color::Success,
        BadgeColor::Danger => Color::Error,
        BadgeColor::Warning => Color::Warning,
        BadgeColor::Info => Color::Info,
        BadgeColor::Discovery => Color::Created,
    }
}

fn badge_label_size(size: BadgeSize) -> LabelSize {
    match size {
        BadgeSize::Sm => LabelSize::XSmall,
        BadgeSize::Md => LabelSize::Small,
        BadgeSize::Lg => LabelSize::Default,
    }
}

/// <https://a2ui.open.bot/components/Badge>
pub fn render_badge(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_badge_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        BadgeProps::default()
    });
    Chip::new(props.label)
        .label_color(badge_color(props.color))
        .label_size(badge_label_size(props.size))
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Badge>. The page has no `TagList` entry, so this
/// shows one chip per item in a wrapping row.
pub fn render_tag_list(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_tag_list_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        TagListProps::default()
    });
    let chips = props
        .items
        .into_iter()
        .map(|item| Chip::new(item).into_any_element());
    div()
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .children(chips)
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Link>. A link with a disallowed `href` is shown as
/// a placeholder rather than a link.
pub fn render_link(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    match parse_link_props(spec, context) {
        Ok(props) => {
            let href = props.href;
            div()
                .id(spec.id.clone())
                .on_click(move |_, _, cx| cx.open_url(&href))
                .child(Label::new(props.text).color(Color::Accent).underline())
                .into_any_element()
        }
        Err(error) => {
            context.report(error);
            crate::render_context::placeholder("Link (not an allowed link)", cx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::data_model::DataModel;
    use crate::error::ErrorCode;
    use crate::surface::Surface;

    fn parse_with<T>(
        component: Value,
        model: Value,
        parse: impl FnOnce(&ComponentSpec, &mut RenderContext) -> Result<T, ProtocolError>,
    ) -> (Result<T, ProtocolError>, Vec<ProtocolError>) {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(model);
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse(&spec, &mut context);
        (result, context.take_errors())
    }

    fn code_of<T>(result: Result<T, ProtocolError>) -> Option<ErrorCode> {
        result.err().map(|error| error.code)
    }

    #[test]
    fn badge_props_default_to_secondary_medium() {
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Badge", "label": "new"}),
            json!({}),
            parse_badge_props,
        );
        assert_eq!(
            result,
            Ok(BadgeProps {
                label: "new".to_string(),
                color: BadgeColor::Secondary,
                size: BadgeSize::Md,
            })
        );
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Badge", "label": {"@path": "/n"}, "color": "danger", "size": "lg"}),
            json!({"n": "fail"}),
            parse_badge_props,
        );
        assert_eq!(
            result,
            Ok(BadgeProps {
                label: "fail".to_string(),
                color: BadgeColor::Danger,
                size: BadgeSize::Lg,
            })
        );
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Badge"}),
            json!({}),
            parse_badge_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Badge", "label": "x", "color": "pink"}),
            json!({}),
            parse_badge_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn every_badge_color_and_size_maps_to_a_chip_style() {
        for color in [
            BadgeColor::Secondary,
            BadgeColor::Success,
            BadgeColor::Danger,
            BadgeColor::Warning,
            BadgeColor::Info,
            BadgeColor::Discovery,
        ] {
            badge_color(color);
        }
        for size in [BadgeSize::Sm, BadgeSize::Md, BadgeSize::Lg] {
            badge_label_size(size);
        }
        assert!(matches!(badge_color(BadgeColor::Danger), Color::Error));
        assert!(matches!(badge_label_size(BadgeSize::Sm), LabelSize::XSmall));
    }

    #[test]
    fn tag_list_props_read_items_and_show_non_strings_as_json() {
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "TagList", "items": {"@path": "/tags"}}),
            json!({"tags": ["rust", 3, true]}),
            parse_tag_list_props,
        );
        assert_eq!(
            result,
            Ok(TagListProps {
                items: vec!["rust".to_string(), "3".to_string(), "true".to_string()],
            })
        );
        assert!(errors.is_empty());

        let (result, errors) = parse_with(
            json!({"id": "t", "component": "TagList", "items": "nope"}),
            json!({}),
            parse_tag_list_props,
        );
        assert_eq!(result, Ok(TagListProps::default()));
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn link_props_accept_http_https_and_mailto_only() {
        for href in ["https://example.com", "HTTP://example.com", " mailto:a@b.c"] {
            let (result, _) = parse_with(
                json!({"id": "k", "component": "Link", "text": "t", "href": href}),
                json!({}),
                parse_link_props,
            );
            assert!(result.is_ok(), "{href} should be allowed");
        }
        for href in ["javascript:alert(1)", "file:///etc/passwd", "/relative"] {
            let (result, _) = parse_with(
                json!({"id": "k", "component": "Link", "text": "t", "href": href}),
                json!({}),
                parse_link_props,
            );
            assert_eq!(code_of(result), Some(ErrorCode::ParseError), "{href}");
        }
    }

    #[test]
    fn link_props_need_text_and_href() {
        let (result, _) = parse_with(
            json!({"id": "k", "component": "Link", "href": "https://example.com"}),
            json!({}),
            parse_link_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
        let (result, _) = parse_with(
            json!({"id": "k", "component": "Link", "text": "t"}),
            json!({}),
            parse_link_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }
}
