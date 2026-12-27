//! Report components: `Stat`, `StatGroup`, `KeyValueList`, `Callout`, `Alert`, `EmptyState`,
//! `Skeleton`, `CodeBlock`, `Timeline`, `Progress`, `RadialProgress`, `Accordion` and `Section`. Each `parse_*_props` reads props through
//! `RenderContext` and has no GPUI dependency; each `render_*` only builds `ui` elements from
//! the parsed props. Bindings inside `StatGroup` items resolve like any other prop, because
//! `RenderContext::list` resolves the whole array.

use std::collections::BTreeSet;

use gpui::{AnyElement, App, Div, ElementId, Entity, FontWeight, Hsla, Window, div, px};
use serde_json::{Map, Value};
use ui::{Callout, CircularProgress, CopyButton, Disclosure, ProgressBar, Tooltip, prelude::*};

use super::data_table::badge_tone;
use super::icon::icon_for_name;
use super::layout::{choice, invalid};
use crate::catalog::Catalog;
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Stat", render_stat);
    catalog.register("StatGroup", render_stat_group);
    catalog.register("KeyValueList", render_key_value_list);
    catalog.register("EmptyState", render_empty_state);
    catalog.register("Skeleton", render_skeleton);
    catalog.register("CodeBlock", render_code_block);
    catalog.register("Timeline", render_timeline);
    catalog.register("Progress", render_progress);
    catalog.register("RadialProgress", render_radial_progress);
    catalog.register("Callout", render_callout);
    catalog.register("Alert", render_alert);
    catalog.register("Accordion", render_accordion);
    catalog.register("Section", render_section);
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
    pub(crate) fn color(self) -> Color {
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyValue {
    pub label: String,
    pub value: String,
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyValueListProps {
    pub title: Option<String>,
    pub items: Vec<KeyValue>,
    pub columns: u16,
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

/// A whole number of at least one, such as a column count. An absent prop takes `default`.
fn whole_count(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    prop: &str,
    default: u16,
) -> Result<u16, ProtocolError> {
    let Some(text) = context.string(spec, prop) else {
        return Ok(default);
    };
    match text.parse::<u16>() {
        Ok(count) if count >= 1 => Ok(count),
        _ => Err(invalid(
            spec,
            prop,
            format!("{text:?} must be a whole number of at least 1"),
        )),
    }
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

/// <https://a2ui.open.bot/components/Stat>. The page lists no `sparkline` prop, so none is read.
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
pub(crate) fn literal_text(object: &Map<String, Value>, key: &str) -> Option<String> {
    match object.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

pub(crate) fn item_object<'a>(
    spec: &ComponentSpec,
    prop: &str,
    item: &'a Value,
) -> Result<&'a Map<String, Value>, ProtocolError> {
    item.as_object()
        .ok_or_else(|| invalid(spec, prop, "every item must be an object".to_string()))
}

pub(crate) fn item_required(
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

/// <https://a2ui.open.bot/components/KeyValueList>. `columns` counts the key-value pairs per
/// row, and each pair takes two grid cells.
pub fn parse_key_value_list_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<KeyValueListProps, ProtocolError> {
    let title = context.string(spec, "title");
    let columns = whole_count(spec, context, "columns", 1)?;
    let items = context
        .list(spec, "items")
        .ok_or_else(|| invalid(spec, "items", "is required".to_string()))?
        .iter()
        .map(|item| -> Result<KeyValue, ProtocolError> {
            let object = item_object(spec, "items", item)?;
            Ok(KeyValue {
                label: item_required(spec, "items", object, "label")?,
                value: item_required(spec, "items", object, "value")?,
                hint: literal_text(object, "hint"),
            })
        })
        .collect::<Result<Vec<_>, ProtocolError>>()?;
    Ok(KeyValueListProps {
        title,
        items,
        columns,
    })
}

/// Stats share a row equally, and wrap onto another row rather than shrink below this.
const STAT_MIN_WIDTH: f32 = 120.0;
const CALLOUT_BACKGROUND_OPACITY: f32 = 0.08;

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
        .child(label.truncate());
    let element = div().flex().flex_col().gap_0p5().child(label_row).child(
        Label::new(props.value)
            .size(LabelSize::Large)
            .weight(FontWeight::BOLD)
            .color(tone)
            .truncate(),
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
                    row.child(
                        Label::new(delta)
                            .size(LabelSize::Small)
                            .color(tone)
                            .truncate(),
                    )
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
        .flex()
        .flex_wrap()
        .gap_x_4()
        .gap_y_3()
        .children(stats.into_iter().enumerate().map(|(index, stat)| {
            stat_element(stat)
                .flex_1()
                .flex_basis(px(STAT_MIN_WIDTH))
                .min_w_0()
                .debug_selector(|| format!("a2ui-stat-{index}"))
        }))
        .into_any_element()
}

/// <https://a2ui.open.bot/components/KeyValueList>
pub fn render_key_value_list(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_key_value_list_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        KeyValueListProps {
            columns: 1,
            ..KeyValueListProps::default()
        }
    });
    let cells = div()
        .grid()
        .grid_cols(props.columns.saturating_mul(2))
        .gap_x_4()
        .gap_y_1()
        .children(props.items.into_iter().flat_map(|item| {
            let label = Label::new(item.label)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element();
            let value = div()
                .flex()
                .flex_col()
                .child(Label::new(item.value))
                .when_some(item.hint, |cell, hint| {
                    cell.child(Label::new(hint).size(LabelSize::XSmall).color(Color::Muted))
                })
                .into_any_element();
            [label, value]
        }));
    let element = div().flex().flex_col().gap_1();
    element
        .when_some(props.title, |element, title| {
            element.child(Label::new(title).weight(FontWeight::BOLD))
        })
        .child(cells)
        .into_any_element()
}

const SEVERITIES: &[(&str, Severity)] = &[
    ("info", Severity::Info),
    ("success", Severity::Success),
    ("warning", Severity::Warning),
    ("error", Severity::Error),
];

#[derive(Clone, Debug, PartialEq)]
pub struct CalloutProps {
    pub title: Option<String>,
    pub text: String,
    pub icon: Option<IconName>,
    pub severity: Severity,
}

impl Default for CalloutProps {
    fn default() -> Self {
        Self {
            title: None,
            text: String::new(),
            icon: None,
            severity: Severity::Info,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertProps {
    pub title: String,
    pub message: Option<String>,
    pub severity: Severity,
}

impl Default for AlertProps {
    fn default() -> Self {
        Self {
            title: String::new(),
            message: None,
            severity: Severity::Info,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmptyStateProps {
    pub title: String,
    pub description: Option<String>,
    pub icon: Option<IconName>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SkeletonVariant {
    #[default]
    Text,
    Card,
    Chart,
}

const SKELETON_VARIANTS: &[(&str, SkeletonVariant)] = &[
    ("text", SkeletonVariant::Text),
    ("card", SkeletonVariant::Card),
    ("chart", SkeletonVariant::Chart),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkeletonProps {
    pub lines: u16,
    pub variant: SkeletonVariant,
}

/// <https://a2ui.open.bot/components/Callout>. The page lists no `tone`, so `tone` is read
/// with the same values as `Alert`. `actionLabel` and `onAction` are not rendered yet.
pub fn parse_callout_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<CalloutProps, ProtocolError> {
    let title = context.string(spec, "title");
    let text = required_text(spec, context, "text")?;
    let icon = optional_icon(spec, context)?;
    let tone = context.string(spec, "tone");
    Ok(CalloutProps {
        title,
        text,
        icon,
        severity: choice(spec, "tone", tone, SEVERITIES, Severity::Info)?,
    })
}

/// <https://a2ui.open.bot/components/Alert>. The page gives no default `tone`, so it is `info`.
pub fn parse_alert_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<AlertProps, ProtocolError> {
    let title = required_text(spec, context, "title")?;
    let message = context.string(spec, "message");
    let tone = context.string(spec, "tone");
    Ok(AlertProps {
        title,
        message,
        severity: choice(spec, "tone", tone, SEVERITIES, Severity::Info)?,
    })
}

/// <https://a2ui.open.bot/components/EmptyState>. `actionLabel` and `onAction` are not
/// rendered yet.
pub fn parse_empty_state_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<EmptyStateProps, ProtocolError> {
    Ok(EmptyStateProps {
        title: required_text(spec, context, "title")?,
        description: context.string(spec, "description"),
        icon: optional_icon(spec, context)?,
    })
}

/// <https://a2ui.open.bot/components/Skeleton>. The page gives no defaults, so there are three
/// text lines. `lines` only applies to the `text` variant.
pub fn parse_skeleton_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<SkeletonProps, ProtocolError> {
    let lines = whole_count(spec, context, "lines", 3)?;
    let variant = context.string(spec, "variant");
    Ok(SkeletonProps {
        lines,
        variant: choice(
            spec,
            "variant",
            variant,
            SKELETON_VARIANTS,
            SkeletonVariant::Text,
        )?,
    })
}

fn severity_color(severity: Severity, cx: &App) -> Hsla {
    let status = cx.theme().status();
    match severity {
        Severity::Info => status.info,
        Severity::Success => status.success,
        Severity::Warning => status.warning,
        Severity::Error => status.error,
    }
}

/// <https://a2ui.open.bot/components/Callout>
pub fn render_callout(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_callout_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        CalloutProps::default()
    });
    let tone = severity_color(props.severity, cx);
    div()
        .flex()
        .items_start()
        .gap_2()
        .p_3()
        .rounded_sm()
        .border_l_3()
        .border_color(tone)
        .bg(tone.opacity(CALLOUT_BACKGROUND_OPACITY))
        .when_some(props.icon, |callout, icon| {
            callout.child(
                Icon::new(icon)
                    .size(IconSize::Small)
                    .color(Color::Custom(tone)),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap_1()
                .when_some(props.title, |column, title| {
                    column.child(Label::new(title).weight(FontWeight::SEMIBOLD))
                })
                .child(Label::new(props.text).size(LabelSize::Small)),
        )
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Alert>
pub fn render_alert(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_alert_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        AlertProps::default()
    });
    Callout::new()
        .severity(props.severity)
        .title(props.title)
        .when_some(props.message, |callout, message| {
            callout.description(message)
        })
        .into_any_element()
}

/// <https://a2ui.open.bot/components/EmptyState>
pub fn render_empty_state(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_empty_state_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        EmptyStateProps::default()
    });
    empty_state(props)
}

/// The empty state shown where a component has nothing to show. Charts use it too.
pub fn empty_state(props: EmptyStateProps) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .p_4()
        .when_some(props.icon, |element, icon| {
            element.child(Icon::new(icon).size(IconSize::Medium).color(Color::Muted))
        })
        .child(Label::new(props.title).weight(FontWeight::BOLD))
        .when_some(props.description, |element, description| {
            element.child(
                Label::new(description)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        })
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Skeleton>
pub fn render_skeleton(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_skeleton_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        SkeletonProps {
            lines: 3,
            variant: SkeletonVariant::Text,
        }
    });
    let color = cx.theme().colors().element_background;
    match props.variant {
        SkeletonVariant::Text => div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .children((0..props.lines).map(|_| div().h(px(12.)).w_full().rounded_sm().bg(color)))
            .into_any_element(),
        SkeletonVariant::Card => div()
            .h(px(96.))
            .w_full()
            .rounded_sm()
            .bg(color)
            .into_any_element(),
        SkeletonVariant::Chart => div()
            .h(px(160.))
            .w_full()
            .rounded_sm()
            .bg(color)
            .into_any_element(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeBlockProps {
    pub filename: Option<String>,
    pub code: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineEntry {
    pub title: String,
    pub time: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub icon: Option<IconName>,
}

/// <https://a2ui.open.bot/components/CodeBlock>. `language` is not shown, because syntax
/// highlighting is out of scope.
pub fn parse_code_block_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<CodeBlockProps, ProtocolError> {
    Ok(CodeBlockProps {
        filename: context.string(spec, "filename"),
        code: required_text(spec, context, "code")?,
    })
}

fn item_icon(
    spec: &ComponentSpec,
    object: &Map<String, Value>,
) -> Result<Option<IconName>, ProtocolError> {
    let Some(name) = literal_text(object, "icon") else {
        return Ok(None);
    };
    icon_for_name(&name)
        .map(Some)
        .ok_or_else(|| invalid(spec, "items", format!("{name:?} is not a known icon name")))
}

/// <https://a2ui.open.bot/components/Timeline>. `status` is shown as written, because the page
/// gives no values for it.
pub fn parse_timeline_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<Vec<TimelineEntry>, ProtocolError> {
    let items = context
        .list(spec, "items")
        .ok_or_else(|| invalid(spec, "items", "is required".to_string()))?;
    items
        .iter()
        .map(|item| -> Result<TimelineEntry, ProtocolError> {
            let object = item_object(spec, "items", item)?;
            Ok(TimelineEntry {
                title: item_required(spec, "items", object, "title")?,
                time: literal_text(object, "time"),
                description: literal_text(object, "description"),
                status: literal_text(object, "status"),
                icon: item_icon(spec, object)?,
            })
        })
        .collect()
}

/// <https://a2ui.open.bot/components/CodeBlock>
pub fn render_code_block(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_code_block_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        CodeBlockProps::default()
    });
    let color = cx.theme().colors().element_background;
    // A template repeats one component id, so the scope tells its buttons apart.
    let copy_id = ElementId::from(format!(
        "a2ui/{}/{}/copy",
        context.scope().base_path.unwrap_or_default(),
        spec.id
    ));
    let header = h_flex()
        .justify_between()
        .gap_2()
        .child(
            div()
                .min_w_0()
                .when_some(props.filename, |element, filename| {
                    element.child(
                        Label::new(filename)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                }),
        )
        .child(
            div().debug_selector(|| "a2ui-code-copy".into()).child(
                CopyButton::new(copy_id, props.code.clone())
                    .tooltip_label("Copy Code")
                    .tab_index(0),
            ),
        );
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(header)
        .child(
            div()
                .font_buffer(cx)
                .p_2()
                .rounded_sm()
                .bg(color)
                .child(SharedString::from(props.code)),
        )
        .into_any_element()
}

/// The status is a dot in the tone that `badge_tone` gives its word. The word is the tooltip, so
/// it is not lost, and a word that is not listed shows the default tone.
fn timeline_entry_element(id: &str, index: usize, entry: TimelineEntry, cx: &App) -> Div {
    let status_dot = entry.status.map(|status| {
        let color = badge_tone(&status).color().color(cx);
        div()
            .id(ElementId::from(format!("{id}/{index}/status")))
            .w(px(8.))
            .h(px(8.))
            .rounded_full()
            .bg(color)
            .tooltip(Tooltip::text(status))
    });
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .when_some(entry.icon, |row, icon| {
                    row.child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                })
                .when_some(status_dot, |row, dot| row.child(dot))
                .when_some(entry.time, |row, time| {
                    row.child(Label::new(time).size(LabelSize::XSmall).color(Color::Muted))
                })
                .child(Label::new(entry.title).weight(FontWeight::BOLD)),
        )
        .when_some(entry.description, |element, description| {
            element.child(
                Label::new(description)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        })
}

/// <https://a2ui.open.bot/components/Timeline>
pub fn render_timeline(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let entries = parse_timeline_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        Vec::new()
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(
            entries
                .into_iter()
                .enumerate()
                .map(|(index, entry)| timeline_entry_element(&spec.id, index, entry, cx)),
        )
        .into_any_element()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgressProps {
    pub label: Option<String>,
    pub value: f32,
    pub caption: Option<String>,
    pub tone: Tone,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RadialProgressProps {
    pub label: Option<String>,
    pub value: f32,
    pub tone: Tone,
}

/// The catalog gives `value` on a scale from 0 to 100.
fn percentage(spec: &ComponentSpec, context: &mut RenderContext) -> Result<f32, ProtocolError> {
    let value = context
        .number(spec, "value")
        .ok_or_else(|| invalid(spec, "value", "is required".to_string()))?;
    if (0.0..=100.0).contains(&value) {
        Ok(value as f32)
    } else {
        Err(invalid(
            spec,
            "value",
            format!("{value} must be between 0 and 100"),
        ))
    }
}

/// <https://a2ui.open.bot/components/Progress>
pub fn parse_progress_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<ProgressProps, ProtocolError> {
    let label = context.string(spec, "label");
    let value = percentage(spec, context)?;
    let caption = context.string(spec, "caption");
    let tone = context.string(spec, "tone");
    Ok(ProgressProps {
        label,
        value,
        caption,
        tone: choice(spec, "tone", tone, TONES, Tone::Default)?,
    })
}

/// <https://a2ui.open.bot/components/RadialProgress>. The page gives `display` without a
/// description, so it is not read.
pub fn parse_radial_progress_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<RadialProgressProps, ProtocolError> {
    let label = context.string(spec, "label");
    let value = percentage(spec, context)?;
    let tone = context.string(spec, "tone");
    Ok(RadialProgressProps {
        label,
        value,
        tone: choice(spec, "tone", tone, TONES, Tone::Default)?,
    })
}

/// A bar narrower than this stops being readable next to other content, so it does not shrink
/// further. Wider containers still give it their full width.
const PROGRESS_MIN_WIDTH: f32 = 160.;

/// <https://a2ui.open.bot/components/Progress>
pub fn render_progress(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_progress_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        ProgressProps::default()
    });
    let color = props.tone.color().color(cx);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .min_w(px(PROGRESS_MIN_WIDTH))
        .when_some(props.label, |element, label| {
            element.child(Label::new(label).size(LabelSize::Small))
        })
        .child(ProgressBar::new(spec.id.clone(), props.value, 100., cx).fg_color(color))
        .when_some(props.caption, |element, caption| {
            element.child(
                Label::new(caption)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .into_any_element()
}

/// <https://a2ui.open.bot/components/RadialProgress>
pub fn render_radial_progress(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_radial_progress_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        RadialProgressProps::default()
    });
    let color = props.tone.color().color(cx);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(CircularProgress::new(props.value, 100., px(48.), cx).progress_color(color))
        .when_some(props.label, |element, label| {
            element.child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
        })
        .into_any_element()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccordionItem {
    pub title: String,
    pub text: Option<String>,
    pub child: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccordionProps {
    pub items: Vec<AccordionItem>,
    pub multiple: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SectionProps {
    pub eyebrow: Option<String>,
    pub title: String,
    pub description: Option<String>,
}

/// <https://a2ui.open.bot/components/Accordion>. Items start closed, because the page gives no
/// default state.
pub fn parse_accordion_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<AccordionProps, ProtocolError> {
    let multiple = context.bool(spec, "multiple").unwrap_or(false);
    let items = context
        .list(spec, "items")
        .ok_or_else(|| invalid(spec, "items", "is required".to_string()))?
        .iter()
        .map(|item| -> Result<AccordionItem, ProtocolError> {
            let object = item_object(spec, "items", item)?;
            Ok(AccordionItem {
                title: item_required(spec, "items", object, "title")?,
                text: literal_text(object, "text"),
                child: literal_text(object, "child"),
            })
        })
        .collect::<Result<Vec<_>, ProtocolError>>()?;
    Ok(AccordionProps { items, multiple })
}

/// <https://a2ui.open.bot/components/Section>. The page gives no default state, so a section
/// starts open.
pub fn parse_section_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<SectionProps, ProtocolError> {
    Ok(SectionProps {
        eyebrow: context.string(spec, "eyebrow"),
        title: required_text(spec, context, "title")?,
        description: context.string(spec, "description"),
    })
}

/// Opens or closes one item. Without `multiple`, opening an item closes the others.
fn toggle_open(open: &mut BTreeSet<usize>, index: usize, multiple: bool) {
    if !open.remove(&index) {
        if !multiple {
            open.clear();
        }
        open.insert(index);
    }
}

/// The open items of an accordion. The key is the surface and component IDs, so the state
/// survives a re-parse that keeps the ID and starts fresh for a new one.
fn accordion_open_state(
    window: &mut Window,
    cx: &mut App,
    surface_id: &str,
    component_id: &str,
) -> Entity<BTreeSet<usize>> {
    window.use_keyed_state(
        ElementId::from(format!("a2ui/{surface_id}/{component_id}")),
        cx,
        |_, _| BTreeSet::new(),
    )
}

/// The open state of a section, keyed like the accordion's.
fn section_open_state(
    window: &mut Window,
    cx: &mut App,
    surface_id: &str,
    component_id: &str,
) -> Entity<bool> {
    window.use_keyed_state(
        ElementId::from(format!("a2ui/{surface_id}/{component_id}")),
        cx,
        |_, _| true,
    )
}

/// <https://a2ui.open.bot/components/Accordion>
pub fn render_accordion(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_accordion_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        AccordionProps::default()
    });
    let open_state = accordion_open_state(window, cx, &context.surface().id, &spec.id);
    let open = open_state.read(cx).clone();
    let mut element = div().flex().flex_col().gap_1();
    for (index, item) in props.items.into_iter().enumerate() {
        let is_open = open.contains(&index);
        let state = open_state.clone();
        let multiple = props.multiple;
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Disclosure::new(format!("accordion-{}-{index}", spec.id), is_open).on_click(
                    move |_, _, cx| {
                        state.update(cx, |open, cx| {
                            toggle_open(open, index, multiple);
                            cx.notify();
                        });
                    },
                ),
            )
            .child(Label::new(item.title).weight(FontWeight::BOLD));
        let mut content = div().flex().flex_col().gap_1().pl_4();
        if is_open {
            if let Some(text) = item.text {
                content =
                    content.child(Label::new(text).size(LabelSize::Small).color(Color::Muted));
            }
            if let Some(child) = item.child {
                content = content.child(context.render_component(&child, window, cx));
            }
        }
        element = element.child(div().flex().flex_col().child(header).child(content));
    }
    element.into_any_element()
}

/// <https://a2ui.open.bot/components/Section>
pub fn render_section(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_section_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        SectionProps::default()
    });
    let open_state = section_open_state(window, cx, &context.surface().id, &spec.id);
    let is_open = *open_state.read(cx);
    let state = open_state;
    let header = div()
        .flex()
        .flex_col()
        .when_some(props.eyebrow, |header, eyebrow| {
            header.child(
                Label::new(eyebrow)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    Disclosure::new(format!("section-{}", spec.id), is_open).on_click(
                        move |_, _, cx| {
                            state.update(cx, |open, cx| {
                                *open = !*open;
                                cx.notify();
                            });
                        },
                    ),
                )
                .child(Label::new(props.title).weight(FontWeight::BOLD)),
        )
        .when_some(props.description, |header, description| {
            header.child(
                Label::new(description)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        });
    let mut section = div().flex().flex_col().gap_2().child(header);
    if is_open {
        let children = context.children(spec, "children", window, cx);
        section = section.child(div().flex().flex_col().gap_2().pl_4().children(children));
    }
    section.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use serde_json::json;

    use crate::data_model::DataModel;
    use gpui::{Context, IntoElement, Render};

    use crate::render_context::test_view::{render_at_width, render_in_view};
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

    #[gpui::test]
    fn scenario_a_callout_is_padded_and_edged_in_its_tone_colour(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| {
            let status = cx.theme().status().clone();
            assert_eq!(severity_color(Severity::Info, cx), status.info);
            assert_eq!(severity_color(Severity::Success, cx), status.success);
            assert_eq!(severity_color(Severity::Warning, cx), status.warning);
            assert_eq!(severity_color(Severity::Error, cx), status.error);
        });
    }

    #[test]
    fn scenario_a_key_value_list_reads_its_column_count_and_hints() {
        let (result, errors) = parse_with(
            json!({"id": "k", "component": "KeyValueList", "title": "Environment", "columns": 2, "items": [
                {"label": "Runner", "value": "mac-mini-01", "hint": "arm64"},
                {"label": "Rust", "value": "1.91.0"}
            ]}),
            parse_key_value_list_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(KeyValueListProps {
                title: Some("Environment".to_string()),
                columns: 2,
                items: vec![
                    KeyValue {
                        label: "Runner".to_string(),
                        value: "mac-mini-01".to_string(),
                        hint: Some("arm64".to_string()),
                    },
                    KeyValue {
                        label: "Rust".to_string(),
                        value: "1.91.0".to_string(),
                        hint: None,
                    },
                ],
            })
        );
    }

    #[test]
    fn key_value_list_columns_default_to_one_and_must_be_whole() {
        let (result, _) = parse_with(
            json!({"id": "k", "component": "KeyValueList", "items": []}),
            parse_key_value_list_props,
        );
        assert_eq!(result.map(|props| props.columns), Ok(1));

        for columns in [json!(0), json!(1.5), json!("many")] {
            let (result, _) = parse_with(
                json!({"id": "k", "component": "KeyValueList", "items": [], "columns": columns}),
                parse_key_value_list_props,
            );
            assert!(message_of(&result).contains("prop `columns`"));
        }
    }

    #[test]
    fn key_value_list_needs_items_with_a_label_and_value() {
        let (result, _) = parse_with(
            json!({"id": "k", "component": "KeyValueList"}),
            parse_key_value_list_props,
        );
        assert!(message_of(&result).contains("prop `items`: is required"));

        let (result, _) = parse_with(
            json!({"id": "k", "component": "KeyValueList", "items": [{"label": "a"}]}),
            parse_key_value_list_props,
        );
        assert!(message_of(&result).contains("items need `value`"));
    }

    #[test]
    fn scenario_a_callout_takes_its_severity_from_its_tone() {
        let (result, errors) = parse_with(
            json!({"id": "c", "component": "Callout", "title": "Failures", "text": "Two runs failed", "tone": "warning", "icon": "info"}),
            parse_callout_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(CalloutProps {
                title: Some("Failures".to_string()),
                text: "Two runs failed".to_string(),
                icon: icon_for_name("info"),
                severity: Severity::Warning,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "c", "component": "Callout", "text": "Plain"}),
            parse_callout_props,
        );
        assert_eq!(result.map(|props| props.severity), Ok(Severity::Info));
    }

    #[test]
    fn scenario_an_alert_needs_a_title_and_a_known_tone() {
        let (result, _) = parse_with(
            json!({"id": "a", "component": "Alert", "message": "Body"}),
            parse_alert_props,
        );
        assert!(message_of(&result).contains("prop `title`: is required"));

        let (result, _) = parse_with(
            json!({"id": "a", "component": "Alert", "title": "Stop", "tone": "bad"}),
            parse_alert_props,
        );
        assert!(message_of(&result).contains("prop `tone`"));

        let (result, _) = parse_with(
            json!({"id": "a", "component": "Alert", "title": "Done", "tone": "success", "message": "All green"}),
            parse_alert_props,
        );
        assert_eq!(
            result,
            Ok(AlertProps {
                title: "Done".to_string(),
                message: Some("All green".to_string()),
                severity: Severity::Success,
            })
        );
    }

    #[test]
    fn scenario_an_empty_state_needs_a_title() {
        let (result, _) = parse_with(
            json!({"id": "e", "component": "EmptyState", "description": "Nothing yet"}),
            parse_empty_state_props,
        );
        assert!(message_of(&result).contains("prop `title`: is required"));

        let (result, _) = parse_with(
            json!({"id": "e", "component": "EmptyState", "title": "No runs", "icon": "info"}),
            parse_empty_state_props,
        );
        assert_eq!(
            result,
            Ok(EmptyStateProps {
                title: "No runs".to_string(),
                description: None,
                icon: icon_for_name("info"),
            })
        );
    }

    #[test]
    fn scenario_a_skeleton_has_as_many_lines_as_asked() {
        let (result, _) = parse_with(
            json!({"id": "s", "component": "Skeleton"}),
            parse_skeleton_props,
        );
        assert_eq!(
            result,
            Ok(SkeletonProps {
                lines: 3,
                variant: SkeletonVariant::Text,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Skeleton", "lines": 2, "variant": "card"}),
            parse_skeleton_props,
        );
        assert_eq!(
            result,
            Ok(SkeletonProps {
                lines: 2,
                variant: SkeletonVariant::Card,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Skeleton", "lines": 0}),
            parse_skeleton_props,
        );
        assert!(message_of(&result).contains("prop `lines`"));

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Skeleton", "variant": "table"}),
            parse_skeleton_props,
        );
        assert!(message_of(&result).contains("prop `variant`"));
    }

    #[test]
    fn scenario_a_code_block_shows_its_code_under_an_optional_filename() {
        let (result, errors) = parse_with(
            json!({"id": "c", "component": "CodeBlock", "filename": "trace.txt", "language": "text", "code": "panicked"}),
            parse_code_block_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(CodeBlockProps {
                filename: Some("trace.txt".to_string()),
                code: "panicked".to_string(),
            })
        );

        let (result, _) = parse_with(
            json!({"id": "c", "component": "CodeBlock", "language": "text"}),
            parse_code_block_props,
        );
        assert!(message_of(&result).contains("prop `code`: is required"));
    }

    #[test]
    fn scenario_a_timeline_status_is_shown_as_a_dot() {
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "Timeline", "items": [{"title": "Failed run", "status": "err"}]}),
            parse_timeline_props,
        );
        assert!(errors.is_empty());
        let entries = result.expect("a valid timeline");
        let status = entries[0].status.as_deref().expect("a status");
        assert_eq!(badge_tone(status), Tone::Negative);
    }

    #[test]
    fn scenario_a_timeline_entry_needs_a_title() {
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "Timeline", "items": [
                {"title": "First failure", "time": "Mon 14:40", "description": "scroll", "status": "warn", "icon": "info"},
                {"title": "Clean run"}
            ]}),
            parse_timeline_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(vec![
                TimelineEntry {
                    title: "First failure".to_string(),
                    time: Some("Mon 14:40".to_string()),
                    description: Some("scroll".to_string()),
                    status: Some("warn".to_string()),
                    icon: icon_for_name("info"),
                },
                TimelineEntry {
                    title: "Clean run".to_string(),
                    ..TimelineEntry::default()
                },
            ])
        );

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Timeline", "items": [{"time": "Mon"}]}),
            parse_timeline_props,
        );
        assert!(message_of(&result).contains("items need `title`"));

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Timeline", "items": ["x"]}),
            parse_timeline_props,
        );
        assert!(message_of(&result).contains("every item must be an object"));

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Timeline"}),
            parse_timeline_props,
        );
        assert!(message_of(&result).contains("prop `items`: is required"));

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Timeline", "items": [{"title": "a", "icon": "no-such-icon"}]}),
            parse_timeline_props,
        );
        assert!(message_of(&result).contains("not a known icon name"));
    }

    #[test]
    fn scenario_a_progress_bar_takes_a_value_from_0_to_100() {
        let (result, errors) = parse_with(
            json!({"id": "p", "component": "Progress", "label": "Tests passing", "value": 98.6, "caption": "of 412", "tone": "positive"}),
            parse_progress_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(ProgressProps {
                label: Some("Tests passing".to_string()),
                value: 98.6,
                caption: Some("of 412".to_string()),
                tone: Tone::Positive,
            })
        );

        for value in [json!(101), json!(-1)] {
            let (result, _) = parse_with(
                json!({"id": "p", "component": "Progress", "value": value}),
                parse_progress_props,
            );
            assert!(message_of(&result).contains("must be between 0 and 100"));
        }

        let (result, _) = parse_with(
            json!({"id": "p", "component": "Progress"}),
            parse_progress_props,
        );
        assert!(message_of(&result).contains("prop `value`: is required"));
    }

    #[test]
    fn scenario_a_radial_progress_takes_a_tone() {
        let (result, errors) = parse_with(
            json!({"id": "r", "component": "RadialProgress", "label": "Disk", "value": 71, "display": "71%", "tone": "warning"}),
            parse_radial_progress_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(RadialProgressProps {
                label: Some("Disk".to_string()),
                value: 71.0,
                tone: Tone::Warning,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "r", "component": "RadialProgress", "value": 35, "tone": "loud"}),
            parse_radial_progress_props,
        );
        assert!(message_of(&result).contains("prop `tone`"));
    }

    #[test]
    fn scenario_an_accordion_needs_items_with_titles() {
        let (result, errors) = parse_with(
            json!({"id": "acc", "component": "Accordion", "multiple": true, "items": [
                {"title": "Failures", "text": "Two runs", "child": "stat"},
                {"title": "Timing"}
            ]}),
            parse_accordion_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(AccordionProps {
                items: vec![
                    AccordionItem {
                        title: "Failures".to_string(),
                        text: Some("Two runs".to_string()),
                        child: Some("stat".to_string()),
                    },
                    AccordionItem {
                        title: "Timing".to_string(),
                        ..AccordionItem::default()
                    },
                ],
                multiple: true,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "acc", "component": "Accordion", "items": [{"text": "no title"}]}),
            parse_accordion_props,
        );
        assert!(message_of(&result).contains("items need `title`"));

        let (result, _) = parse_with(
            json!({"id": "acc", "component": "Accordion"}),
            parse_accordion_props,
        );
        assert!(message_of(&result).contains("prop `items`: is required"));
    }

    #[test]
    fn scenario_an_accordion_opens_one_item_unless_it_allows_several() {
        let mut open = BTreeSet::new();
        toggle_open(&mut open, 0, false);
        assert_eq!(open, BTreeSet::from([0]));
        toggle_open(&mut open, 1, false);
        assert_eq!(open, BTreeSet::from([1]));
        toggle_open(&mut open, 1, false);
        assert_eq!(open, BTreeSet::new());

        toggle_open(&mut open, 0, true);
        toggle_open(&mut open, 2, true);
        assert_eq!(open, BTreeSet::from([0, 2]));
        toggle_open(&mut open, 0, true);
        assert_eq!(open, BTreeSet::from([2]));
    }

    #[test]
    fn scenario_a_section_needs_a_title() {
        let (result, _) = parse_with(
            json!({"id": "sec", "component": "Section", "eyebrow": "Runs", "description": "Last week"}),
            parse_section_props,
        );
        assert!(message_of(&result).contains("prop `title`: is required"));

        let (result, errors) = parse_with(
            json!({"id": "sec", "component": "Section", "eyebrow": "Runs", "title": "Details"}),
            parse_section_props,
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(SectionProps {
                eyebrow: Some("Runs".to_string()),
                title: "Details".to_string(),
                description: None,
            })
        );
    }

    /// A view that keeps the open state of `watch`, as the preview pane does, so the tests can
    /// toggle an accordion and read its state back.
    struct AccordionView {
        surface: Surface,
        catalog: Catalog,
        roots: Vec<String>,
        watch: String,
        watched: Option<Entity<BTreeSet<usize>>>,
        errors: Vec<ProtocolError>,
    }

    impl Render for AccordionView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mut context = RenderContext::new(&self.surface, &self.catalog);
            let mut children = Vec::new();
            for root in &self.roots {
                children.push(context.render_component(root, window, cx));
            }
            self.errors = context.take_errors();
            self.watched = Some(accordion_open_state(
                window,
                cx,
                &self.surface.id,
                &self.watch,
            ));
            div().children(children)
        }
    }

    fn accordion_surface(component_id: &str, first_title: &str) -> Surface {
        let mut surface = Surface::new("report");
        surface.upsert_component(
            ComponentSpec::from_value(
                json!({"id": component_id, "component": "Accordion", "items": [
                    {"title": first_title, "text": "First body"},
                    {"title": "Timing", "text": "Second body"}
                ]}),
            )
            .expect("valid component"),
        );
        surface
    }

    fn accordion_view<'a>(
        cx: &'a mut TestAppContext,
        surface: Surface,
        component_id: &str,
    ) -> (Entity<AccordionView>, &'a mut gpui::VisualTestContext) {
        cx.add_window_view(|_, _| AccordionView {
            surface,
            catalog: report_catalog(),
            roots: vec![component_id.to_string()],
            watch: component_id.to_string(),
            watched: None,
            errors: Vec::new(),
        })
    }

    fn report_catalog() -> Catalog {
        let mut catalog = Catalog::new();
        register(&mut catalog);
        catalog
    }

    #[gpui::test]
    fn scenario_accordion_state_survives_a_re_parse_with_the_same_id(cx: &mut TestAppContext) {
        init(cx);
        let (view, cx) = accordion_view(cx, accordion_surface("acc", "Failures"), "acc");
        cx.run_until_parked();
        let state = view
            .read_with(cx, |view, _| view.watched.clone())
            .expect("the accordion rendered");
        state.update(cx, |open, _| toggle_open(open, 1, false));

        view.update(cx, |view, cx| {
            view.surface = accordion_surface("acc", "Failures, renamed");
            cx.notify();
        });
        cx.run_until_parked();

        let after = view
            .read_with(cx, |view, _| view.watched.clone())
            .expect("the accordion rendered again");
        assert_eq!(after, state, "the same ID keeps the same state");
        assert_eq!(
            after.read_with(cx, |open, _| open.clone()),
            BTreeSet::from([1])
        );
        let errors = view.update(cx, |view, _| std::mem::take(&mut view.errors));
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_accordion_state_resets_for_a_new_id(cx: &mut TestAppContext) {
        init(cx);
        let (view, cx) = accordion_view(cx, accordion_surface("acc", "Failures"), "acc");
        cx.run_until_parked();
        let state = view
            .read_with(cx, |view, _| view.watched.clone())
            .expect("the accordion rendered");
        state.update(cx, |open, _| toggle_open(open, 0, false));

        view.update(cx, |view, cx| {
            view.surface = accordion_surface("acc-2", "Failures");
            view.roots = vec!["acc-2".to_string()];
            view.watch = "acc-2".to_string();
            cx.notify();
        });
        cx.run_until_parked();

        let fresh = view
            .read_with(cx, |view, _| view.watched.clone())
            .expect("the new accordion rendered");
        assert_ne!(fresh, state, "a new ID gets a new state");
        assert_eq!(fresh.read_with(cx, |open, _| open.clone()), BTreeSet::new());
    }

    #[gpui::test]
    fn scenario_accordions_and_sections_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = accordion_surface("acc", "Failures");
        for component in [
            json!({"id": "stat", "component": "Stat", "label": "Runs", "value": "14"}),
            json!({"id": "sec", "component": "Section", "title": "Details", "description": "Last week", "children": ["stat"]}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let errors = render_in_view(cx, surface, report_catalog(), &["acc", "sec"]);
        assert!(errors.is_empty(), "{errors:?}");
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
        let errors = render_in_view(cx, surface, catalog, &[ROOT_COMPONENT_ID, "stat"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The renderer draws without reporting errors.
    #[gpui::test]
    fn scenario_key_value_rows_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        surface.upsert_component(
            ComponentSpec::from_value(json!({"id": ROOT_COMPONENT_ID, "component": "KeyValueList", "title": "Environment", "columns": 2, "items": [
                {"label": "Runner", "value": "mac-mini-01", "hint": "arm64"}
            ]}))
            .expect("valid component"),
        );
        let catalog = {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog
        };
        let errors = render_in_view(cx, surface, catalog, &[ROOT_COMPONENT_ID]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The renderers draw without reporting errors.
    #[gpui::test]
    fn scenario_empty_states_and_skeletons_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        for component in [
            json!({"id": "empty", "component": "EmptyState", "title": "No runs", "description": "Nothing yet", "icon": "info"}),
            json!({"id": "skeleton", "component": "Skeleton", "lines": 2}),
            json!({"id": "card", "component": "Skeleton", "variant": "card"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let catalog = {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog
        };
        let errors = render_in_view(cx, surface, catalog, &["empty", "skeleton", "card"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The renderers draw without reporting errors.
    #[gpui::test]
    fn scenario_code_blocks_and_timelines_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        for component in [
            json!({"id": "code", "component": "CodeBlock", "filename": "trace.txt", "language": "text", "code": "thread 'x' panicked"}),
            json!({"id": "timeline", "component": "Timeline", "items": [
                {"title": "First failure", "time": "Mon 14:40", "description": "scroll", "status": "warn", "icon": "info"}
            ]}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let catalog = {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog
        };
        let errors = render_in_view(cx, surface, catalog, &["code", "timeline"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui::test]
    fn scenario_a_code_blocks_copy_button_copies_the_exact_code(cx: &mut TestAppContext) {
        init(cx);
        let code = "  cargo test \\\n\t--workspace   \n\n# a line long enough that the block has to wrap it onto a second row\n";
        let mut surface = Surface::new("report");
        surface.upsert_component(
            ComponentSpec::from_value(
                json!({"id": "code", "component": "CodeBlock", "code": code}),
            )
            .expect("valid component"),
        );
        let mut catalog = Catalog::new();
        register(&mut catalog);
        let cx = render_at_width(cx, surface, catalog, "code", 200.);
        let copied = |cx: &mut gpui::VisualTestContext| {
            cx.read_from_clipboard().and_then(|item| item.text())
        };

        let button = cx
            .debug_bounds("a2ui-code-copy")
            .expect("the copy button was laid out");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        assert_eq!(copied(cx).as_deref(), Some(code));

        cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        cx.update(|window, cx| {
            window.blur(cx);
            window.focus_next(cx);
        });
        cx.run_until_parked();
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(copied(cx).as_deref(), Some(code));
    }

    /// The renderers draw without reporting errors.
    #[gpui::test]
    fn scenario_progress_bars_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        for component in [
            json!({"id": "bar", "component": "Progress", "label": "Tests passing", "value": 98.6, "caption": "of 412"}),
            json!({"id": "radial", "component": "RadialProgress", "label": "Disk", "value": 71, "tone": "warning"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let catalog = {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog
        };
        let errors = render_in_view(cx, surface, catalog, &["bar", "radial"]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The renderers draw without reporting errors.
    #[gpui::test]
    fn scenario_callouts_and_alerts_render_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("report");
        for component in [
            json!({"id": "callout", "component": "Callout", "title": "Failures", "text": "Two runs failed", "tone": "warning", "icon": "info"}),
            json!({"id": "alert", "component": "Alert", "title": "Stop", "message": "Body", "tone": "error"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let catalog = {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog
        };
        let errors = render_in_view(cx, surface, catalog, &["callout", "alert"]);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
