//! Report components: `Stat`. `parse_stat_props` reads props through `RenderContext` and has no
//! GPUI dependency; `render_stat` only builds `ui` elements from the parsed props.

use gpui::{AnyElement, App, Div, FontWeight, Window, div};
use ui::prelude::*;

use super::icon::icon_for_name;
use super::layout::{choice, invalid};
use crate::catalog::Catalog;
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Stat", render_stat);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tone {
    #[default]
    Default,
    Positive,
    Negative,
    Warning,
    Info,
    Accent,
}

const TONES: &[(&str, Tone)] = &[
    ("default", Tone::Default),
    ("positive", Tone::Positive),
    ("negative", Tone::Negative),
    ("warning", Tone::Warning),
    ("info", Tone::Info),
    ("accent", Tone::Accent),
];

impl Tone {
    fn color(self) -> Color {
        match self {
            Tone::Default => Color::Default,
            Tone::Positive => Color::Success,
            Tone::Negative => Color::Error,
            Tone::Warning => Color::Warning,
            Tone::Info => Color::Info,
            Tone::Accent => Color::Accent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trend {
    Up,
    Down,
    Flat,
}

const TRENDS: &[(&str, Trend)] = &[
    ("up", Trend::Up),
    ("down", Trend::Down),
    ("flat", Trend::Flat),
];

impl Trend {
    fn icon(self) -> IconName {
        match self {
            Trend::Up => IconName::ArrowUp,
            Trend::Down => IconName::ArrowDown,
            Trend::Flat => IconName::ArrowRight,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatProps {
    pub label: String,
    pub value: String,
    pub delta: Option<String>,
    pub trend: Option<Trend>,
    pub caption: Option<String>,
    pub tone: Tone,
    pub icon: Option<IconName>,
}

fn required_text(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    prop: &str,
) -> Result<String, ProtocolError> {
    context
        .string(spec, prop)
        .ok_or_else(|| invalid(spec, prop, "is required".to_string()))
}

fn optional_trend(
    spec: &ComponentSpec,
    text: Option<String>,
) -> Result<Option<Trend>, ProtocolError> {
    text.map(|text| choice(spec, "trend", Some(text), TRENDS, Trend::Flat))
        .transpose()
}

fn optional_icon(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<Option<IconName>, ProtocolError> {
    let Some(name) = context.string(spec, "icon") else {
        return Ok(None);
    };
    icon_for_name(&name)
        .map(Some)
        .ok_or_else(|| invalid(spec, "icon", format!("{name:?} is not a known icon name")))
}

/// <https://a2ui.open.bot/components/Stat>. `sparkline` is not rendered until the chart
/// components land.
pub fn parse_stat_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<StatProps, ProtocolError> {
    let label = required_text(spec, context, "label")?;
    let value = required_text(spec, context, "value")?;
    let trend = context.string(spec, "trend");
    let tone = context.string(spec, "tone");
    Ok(StatProps {
        label,
        value,
        delta: context.string(spec, "delta"),
        trend: optional_trend(spec, trend)?,
        caption: context.string(spec, "caption"),
        tone: choice(spec, "tone", tone, TONES, Tone::Default)?,
        icon: optional_icon(spec, context)?,
    })
}

fn stat_element(props: StatProps) -> Div {
    let tone = props.tone.color();
    let label = Label::new(props.label)
        .size(LabelSize::Small)
        .color(Color::Muted);
    let label_row = div()
        .flex()
        .items_center()
        .gap_1()
        .when_some(props.icon, |row, icon| {
            row.child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
        })
        .child(label);
    let element = div().flex().flex_col().gap_0p5().child(label_row).child(
        Label::new(props.value)
            .size(LabelSize::Large)
            .weight(FontWeight::BOLD)
            .color(tone),
    );
    let element = if props.trend.is_some() || props.delta.is_some() {
        element.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .when_some(props.trend, |row, trend| {
                    row.child(Icon::new(trend.icon()).size(IconSize::XSmall).color(tone))
                })
                .when_some(props.delta, |row, delta| {
                    row.child(Label::new(delta).size(LabelSize::Small).color(tone))
                }),
        )
    } else {
        element
    };
    element.when_some(props.caption, |element, caption| {
        element.child(
            Label::new(caption)
                .size(LabelSize::XSmall)
                .color(Color::Muted),
        )
    })
}

/// <https://a2ui.open.bot/components/Stat>
pub fn render_stat(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_stat_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        StatProps::default()
    });
    stat_element(props).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, point, px, size};
    use serde_json::{Value, json};

    use crate::surface::{ROOT_COMPONENT_ID, Surface};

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

    fn message_of<T>(result: &Result<T, ProtocolError>) -> String {
        result
            .as_ref()
            .err()
            .map(|error| error.message.clone())
            .unwrap_or_default()
    }

    #[test]
    fn scenario_a_stat_reads_its_label_value_delta_and_trend() {
        let (result, errors) = parse_with(
            json!({"id": "s", "component": "Stat", "label": "Runs", "value": 14, "delta": "+3", "trend": "up", "caption": "this week", "tone": "positive", "icon": "info"}),
            parse_stat_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(StatProps {
                label: "Runs".to_string(),
                value: "14".to_string(),
                delta: Some("+3".to_string()),
                trend: Some(Trend::Up),
                caption: Some("this week".to_string()),
                tone: Tone::Positive,
                icon: icon_for_name("info"),
            })
        );

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Stat", "label": "Runs", "value": "14"}),
            parse_stat_props,
        );
        assert_eq!(
            result,
            Ok(StatProps {
                label: "Runs".to_string(),
                value: "14".to_string(),
                ..StatProps::default()
            })
        );
    }

    #[test]
    fn stat_props_need_a_label_and_a_value() {
        let (result, _) = parse_with(
            json!({"id": "s", "component": "Stat", "value": "14"}),
            parse_stat_props,
        );
        assert!(message_of(&result).contains("prop `label`: is required"));

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Stat", "label": "Runs"}),
            parse_stat_props,
        );
        assert!(message_of(&result).contains("prop `value`: is required"));
    }

    #[test]
    fn scenario_a_stat_with_a_tone_outside_the_catalog_is_reported() {
        let (result, _) = parse_with(
            json!({"id": "s", "component": "Stat", "label": "a", "value": "b", "tone": "bad"}),
            parse_stat_props,
        );
        assert!(message_of(&result).contains("prop `tone`"));

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Stat", "label": "a", "value": "b", "trend": "sideways"}),
            parse_stat_props,
        );
        assert!(message_of(&result).contains("prop `trend`"));

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Stat", "label": "a", "value": "b", "icon": "no-such-icon"}),
            parse_stat_props,
        );
        assert!(message_of(&result).contains("not a known icon name"));
    }

    #[test]
    fn trend_and_tone_map_to_icons_and_colours() {
        assert_eq!(Trend::Up.icon(), IconName::ArrowUp);
        assert_eq!(Trend::Down.icon(), IconName::ArrowDown);
        assert_eq!(Trend::Flat.icon(), IconName::ArrowRight);
        assert_eq!(Tone::Negative.color(), Color::Error);
        assert_eq!(Tone::Positive.color(), Color::Success);
        assert_eq!(Tone::Accent.color(), Color::Accent);
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    /// The renderer draws without reporting errors.
    #[gpui::test]
    fn scenario_stats_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        for component in [
            json!({"id": ROOT_COMPONENT_ID, "component": "Stat", "label": "Runs", "value": 14, "delta": "+3", "trend": "up"}),
            json!({"id": "stat", "component": "Stat", "label": "Failures", "value": "7", "tone": "negative", "icon": "info", "caption": "this week"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let catalog = {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog
        };
        let window = cx.add_empty_window();
        let mut errors = Vec::new();
        window.draw(
            point(px(0.), px(0.)),
            size(px(800.), px(600.)),
            |window, cx| {
                let mut context = RenderContext::new(&surface, &catalog);
                let element = context.render_root(window, cx);
                let stat = context.render_component("stat", window, cx);
                errors = context.take_errors();
                div().children([element, stat]).into_any_element()
            },
        );
        assert!(errors.is_empty(), "{errors:?}");
    }
}
