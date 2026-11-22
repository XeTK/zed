//! Report components: `Stat` and `StatGroup`. Each `parse_*_props` reads props through
//! `RenderContext` and has no GPUI dependency; each `render_*` only builds `ui` elements from
//! the parsed props. Bindings inside `StatGroup` items resolve like any other prop, because
//! `RenderContext::list` resolves the whole array.

use gpui::{AnyElement, App, Div, FontWeight, Window, div};
use serde_json::{Map, Value};
use ui::prelude::*;

use super::icon::icon_for_name;
use super::layout::{choice, invalid};
use crate::catalog::Catalog;
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Stat", render_stat);
    catalog.register("StatGroup", render_stat_group);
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

/// Reads a text field of a list item. Numbers and booleans become text.
fn literal_text(object: &Map<String, Value>, key: &str) -> Option<String> {
    match object.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn item_object<'a>(
    spec: &ComponentSpec,
    prop: &str,
    item: &'a Value,
) -> Result<&'a Map<String, Value>, ProtocolError> {
    item.as_object()
        .ok_or_else(|| invalid(spec, prop, "every item must be an object".to_string()))
}

fn item_required(
    spec: &ComponentSpec,
    prop: &str,
    object: &Map<String, Value>,
    key: &str,
) -> Result<String, ProtocolError> {
    literal_text(object, key).ok_or_else(|| invalid(spec, prop, format!("items need `{key}`")))
}

/// <https://a2ui.open.bot/components/StatGroup>. Each item takes `label`, `value`, `delta`
/// and `trend`, as the catalog lists them.
pub fn parse_stat_group_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<Vec<StatProps>, ProtocolError> {
    let items = context
        .list(spec, "items")
        .ok_or_else(|| invalid(spec, "items", "is required".to_string()))?;
    items
        .iter()
        .map(|item| -> Result<StatProps, ProtocolError> {
            let object = item_object(spec, "items", item)?;
            let trend = literal_text(object, "trend");
            Ok(StatProps {
                label: item_required(spec, "items", object, "label")?,
                value: item_required(spec, "items", object, "value")?,
                delta: literal_text(object, "delta"),
                trend: optional_trend(spec, trend)?,
                ..StatProps::default()
            })
        })
        .collect()
}

/// A grid of up to four columns, so a group of one stat is not stretched across the report.
fn stat_columns(count: usize) -> u16 {
    u16::try_from(count.clamp(1, 4)).unwrap_or(1)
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

/// <https://a2ui.open.bot/components/StatGroup>
pub fn render_stat_group(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let stats = parse_stat_group_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        Vec::new()
    });
    div()
        .grid()
        .grid_cols(stat_columns(stats.len()))
        .gap_2()
        .children(stats.into_iter().map(stat_element))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, point, px, size};
    use serde_json::json;

    use crate::data_model::DataModel;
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

    #[test]
    fn scenario_a_stat_group_has_one_entry_per_item() {
        let (result, errors) = parse_with(
            json!({"id": "g", "component": "StatGroup", "items": [
                {"label": "Runs", "value": 14, "delta": "+3", "trend": "down"},
                {"label": "Rate", "value": "43%"}
            ]}),
            parse_stat_group_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(vec![
                StatProps {
                    label: "Runs".to_string(),
                    value: "14".to_string(),
                    delta: Some("+3".to_string()),
                    trend: Some(Trend::Down),
                    ..StatProps::default()
                },
                StatProps {
                    label: "Rate".to_string(),
                    value: "43%".to_string(),
                    ..StatProps::default()
                },
            ])
        );
    }

    #[test]
    fn scenario_a_stat_group_item_reads_its_value_from_the_data_model() {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(json!({"runs": 14}));
        let spec =
            ComponentSpec::from_value(json!({"id": "g", "component": "StatGroup", "items": [
                {"label": "Runs", "value": {"@path": "/runs"}}
            ]}))
            .expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_stat_group_props(&spec, &mut context);
        assert!(context.errors().is_empty());
        assert_eq!(
            result.map(|stats| stats.into_iter().map(|stat| stat.value).collect::<Vec<_>>()),
            Ok(vec!["14".to_string()])
        );
    }

    #[test]
    fn stat_group_needs_a_list_of_objects_with_label_and_value() {
        let (result, _) = parse_with(
            json!({"id": "g", "component": "StatGroup"}),
            parse_stat_group_props,
        );
        assert!(message_of(&result).contains("prop `items`: is required"));

        let (result, _) = parse_with(
            json!({"id": "g", "component": "StatGroup", "items": ["x"]}),
            parse_stat_group_props,
        );
        assert!(message_of(&result).contains("every item must be an object"));

        let (result, _) = parse_with(
            json!({"id": "g", "component": "StatGroup", "items": [{"value": 1}]}),
            parse_stat_group_props,
        );
        assert!(message_of(&result).contains("items need `label`"));

        let (result, _) = parse_with(
            json!({"id": "g", "component": "StatGroup", "items": [{"label": "a"}]}),
            parse_stat_group_props,
        );
        assert!(message_of(&result).contains("items need `value`"));
    }

    #[test]
    fn stat_group_columns_are_between_one_and_four() {
        assert_eq!(stat_columns(0), 1);
        assert_eq!(stat_columns(2), 2);
        assert_eq!(stat_columns(4), 4);
        assert_eq!(stat_columns(9), 4);
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    /// The renderers draw without reporting errors. The stat is rendered at its own ID, so a
    /// failure in either renderer shows up in the errors.
    #[gpui::test]
    fn scenario_stats_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        for component in [
            json!({"id": ROOT_COMPONENT_ID, "component": "StatGroup", "items": [
                {"label": "Runs", "value": 14, "delta": "+3", "trend": "up"},
                {"label": "Flake rate", "value": "43%", "trend": "flat"}
            ]}),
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
