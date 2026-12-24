//! Layout containers: `Column`, `Row`, `Box`, `Stack`, `Card`, `Spacer`, `Divider`, `Grid` and
//! `GridItem`. Each
//! `parse_*_props` reads props through `RenderContext` and has no GPUI dependency;
//! each `render_*` only builds elements from the parsed props.

use gpui::{AnyElement, App, Div, IntoElement, ParentElement, Styled, Window, div, px};
use serde_json::Value;
use ui::{Divider, prelude::*};

use crate::catalog::Catalog;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;
use crate::surface::ROOT_COMPONENT_ID;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Column", render_column);
    catalog.register("Row", render_row);
    catalog.register("Box", render_box);
    catalog.register("Stack", render_stack);
    catalog.register("Card", render_card);
    catalog.register("Spacer", render_spacer);
    catalog.register("Divider", render_divider);
    catalog.register("Grid", render_grid);
    catalog.register("GridItem", render_grid_item);
}

const DEFAULT_GRID_COLUMNS: u16 = 2;
const ROW_GAP: f32 = 16.0;
const COLUMN_GAP: f32 = 12.0;
/// The surface's top-level column separates report sections, so it leaves more room.
const ROOT_COLUMN_GAP: f32 = 20.0;
const GAP_STEP: f32 = 4.0;
const WRAP_FILL_BASIS: f32 = 240.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    /// Flexbox has no main-axis stretch, so this packs children at the start.
    Stretch,
}

const JUSTIFY: &[(&str, Justify)] = &[
    ("start", Justify::Start),
    ("center", Justify::Center),
    ("end", Justify::End),
    ("spaceBetween", Justify::SpaceBetween),
    ("spaceAround", Justify::SpaceAround),
    ("spaceEvenly", Justify::SpaceEvenly),
    ("stretch", Justify::Stretch),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,
    Baseline,
}

const ALIGN: &[(&str, Align)] = &[
    ("start", Align::Start),
    ("center", Align::Center),
    ("end", Align::End),
    ("stretch", Align::Stretch),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Axis {
    #[default]
    Horizontal,
    Vertical,
}

const AXIS: &[(&str, Axis)] = &[
    ("horizontal", Axis::Horizontal),
    ("vertical", Axis::Vertical),
];

/// Props shared by `Column` and `Row`, which have no props of their own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StackProps {
    pub justify: Justify,
    pub align: Align,
    pub weight: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Direction {
    #[default]
    Column,
    Row,
}

const DIRECTION: &[(&str, Direction)] = &[("col", Direction::Column), ("row", Direction::Row)];

const FLEX_DIRECTION: &[(&str, Direction)] =
    &[("column", Direction::Column), ("row", Direction::Row)];

/// The gap names of `Stack`, in pixels.
const FLEX_GAP: &[(&str, f32)] = &[
    ("none", 0.0),
    ("xs", 6.0),
    ("s", 8.0),
    ("m", FLEX_GAP_DEFAULT),
    ("l", 20.0),
    ("xl", 24.0),
    ("2xl", 36.0),
];
const FLEX_GAP_DEFAULT: f32 = 12.0;

const FLEX_ALIGN: &[(&str, Align)] = &[
    ("start", Align::Start),
    ("center", Align::Center),
    ("end", Align::End),
    ("stretch", Align::Stretch),
    ("baseline", Align::Baseline),
];

const FLEX_JUSTIFY: &[(&str, Justify)] = &[
    ("start", Justify::Start),
    ("center", Justify::Center),
    ("end", Justify::End),
    ("between", Justify::SpaceBetween),
    ("around", Justify::SpaceAround),
    ("evenly", Justify::SpaceEvenly),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxProps {
    pub direction: Direction,
    pub stack: StackProps,
    pub gap: Option<f32>,
    pub padding: Option<f32>,
}

/// The props of `Stack`, the root of the official OpenUI library. Its words differ from
/// `Column` and `Row`: `between` where they say `spaceBetween`, a named `gap` where they
/// count 4 px steps, and `baseline` alignment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexProps {
    pub direction: Direction,
    pub gap: f32,
    pub stack: StackProps,
    pub wrap: bool,
}

impl Default for FlexProps {
    fn default() -> Self {
        Self {
            direction: Direction::Column,
            gap: FLEX_GAP_DEFAULT,
            stack: StackProps::default(),
            wrap: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridProps {
    pub columns: u16,
}

impl Default for GridProps {
    fn default() -> Self {
        Self {
            columns: DEFAULT_GRID_COLUMNS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CardProps {
    pub weight: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpacerProps {
    pub min_size: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DividerProps {
    pub axis: Axis,
}

pub(crate) fn invalid(spec: &ComponentSpec, prop: &str, message: String) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::ParseError,
        format!("{} {:?}, prop `{prop}`: {message}", spec.component, spec.id),
    )
}

/// Maps a text prop to one of `choices`. A missing prop takes `default`; any other
/// text is an error, because silently falling back would hide a typo from the author.
pub(crate) fn choice<T: Copy>(
    spec: &ComponentSpec,
    prop: &str,
    text: Option<String>,
    choices: &[(&str, T)],
    default: T,
) -> Result<T, ProtocolError> {
    let Some(text) = text else {
        return Ok(default);
    };
    match choices.iter().find(|(name, _)| *name == text) {
        Some((_, value)) => Ok(*value),
        None => {
            let allowed: Vec<&str> = choices.iter().map(|(name, _)| *name).collect();
            Err(invalid(
                spec,
                prop,
                format!("{text:?} is not one of {}", allowed.join(", ")),
            ))
        }
    }
}

pub(crate) fn non_negative(
    spec: &ComponentSpec,
    prop: &str,
    value: Option<f64>,
) -> Result<Option<f32>, ProtocolError> {
    match value {
        None => Ok(None),
        Some(value) if value >= 0.0 => Ok(Some(value as f32)),
        Some(value) => Err(invalid(spec, prop, format!("{value} is negative"))),
    }
}

pub fn parse_stack_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<StackProps, ProtocolError> {
    let justify = context.string(spec, "justify");
    let align = context.string(spec, "align");
    Ok(StackProps {
        justify: choice(spec, "justify", justify, JUSTIFY, Justify::Start)?,
        align: choice(spec, "align", align, ALIGN, Align::Stretch)?,
        weight: non_negative(spec, "weight", context.number(spec, "weight"))?,
    })
}

pub fn parse_box_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<BoxProps, ProtocolError> {
    let direction = context.string(spec, "direction");
    Ok(BoxProps {
        direction: choice(spec, "direction", direction, DIRECTION, Direction::Column)?,
        stack: parse_stack_props(spec, context)?,
        gap: non_negative(spec, "gap", context.number(spec, "gap"))?,
        padding: non_negative(spec, "padding", context.number(spec, "padding"))?,
    })
}

/// With `wrap` on, `between` packs at the start, as in the official library.
pub fn parse_flex_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<FlexProps, ProtocolError> {
    let direction = context.string(spec, "direction");
    let gap = context.string(spec, "gap");
    let align = context.string(spec, "align");
    let justify = context.string(spec, "justify");
    let wrap = context.bool(spec, "wrap").unwrap_or(false);
    let mut justify = choice(spec, "justify", justify, FLEX_JUSTIFY, Justify::Start)?;
    if wrap && justify == Justify::SpaceBetween {
        justify = Justify::Start;
    }
    Ok(FlexProps {
        direction: choice(
            spec,
            "direction",
            direction,
            FLEX_DIRECTION,
            Direction::Column,
        )?,
        gap: choice(spec, "gap", gap, FLEX_GAP, FLEX_GAP_DEFAULT)?,
        stack: StackProps {
            justify,
            align: choice(spec, "align", align, FLEX_ALIGN, Align::Stretch)?,
            weight: None,
        },
        wrap,
    })
}

/// `columns` must be a whole number from 1 up to `u16::MAX`. CSS track lists such as
/// `"repeat(3, 1fr)"` are not supported yet.
pub fn parse_grid_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<GridProps, ProtocolError> {
    let columns = match context.number(spec, "columns") {
        None => DEFAULT_GRID_COLUMNS,
        Some(columns)
            if columns.fract() == 0.0 && (1.0..=f64::from(u16::MAX)).contains(&columns) =>
        {
            columns as u16
        }
        Some(columns) => {
            return Err(invalid(
                spec,
                "columns",
                format!("{columns} is not a whole number of columns"),
            ));
        }
    };
    Ok(GridProps { columns })
}

pub fn parse_card_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<CardProps, ProtocolError> {
    Ok(CardProps {
        weight: non_negative(spec, "weight", context.number(spec, "weight"))?,
    })
}

pub fn parse_spacer_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<SpacerProps, ProtocolError> {
    Ok(SpacerProps {
        min_size: non_negative(spec, "minSize", context.number(spec, "minSize"))?,
    })
}

pub fn parse_divider_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<DividerProps, ProtocolError> {
    let axis = context.string(spec, "axis");
    Ok(DividerProps {
        axis: choice(spec, "axis", axis, AXIS, Axis::Horizontal)?,
    })
}

fn apply_stack(element: Div, props: &StackProps) -> Div {
    let element = match props.justify {
        Justify::Start | Justify::Stretch => element.justify_start(),
        Justify::Center => element.justify_center(),
        Justify::End => element.justify_end(),
        Justify::SpaceBetween => element.justify_between(),
        Justify::SpaceAround => element.justify_around(),
        Justify::SpaceEvenly => element.justify_evenly(),
    };
    let element = match props.align {
        Align::Start => element.items_start(),
        Align::Center => element.items_center(),
        Align::End => element.items_end(),
        Align::Stretch => element.items_stretch(),
        Align::Baseline => element.items_baseline(),
    };
    match props.weight {
        Some(weight) => element.flex_grow(weight),
        None => element,
    }
}

/// The gap between a stack's children, in pixels. A `gap` number counts 4 px steps, as on
/// <https://a2ui.open.bot/components/Row>, and `disableAutoSpacing` drops the default. The page
/// also allows text but lists no values, so text such as "small" keeps the default.
pub fn parse_stack_gap(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    default: f32,
) -> Result<f32, ProtocolError> {
    let number = match context.value(spec, "gap") {
        Some(Value::Number(number)) => number.as_f64(),
        None | Some(Value::String(_)) => None,
        Some(_) => return Err(invalid(spec, "gap", "must be a number".to_string())),
    };
    if let Some(gap) = non_negative(spec, "gap", number)? {
        return Ok(gap * GAP_STEP);
    }
    match context.bool(spec, "disableAutoSpacing") {
        Some(true) => Ok(0.0),
        _ => Ok(default),
    }
}

fn stack_gap(spec: &ComponentSpec, context: &mut RenderContext, default: f32) -> f32 {
    parse_stack_gap(spec, context, default).unwrap_or_else(|error| {
        context.report(error);
        default
    })
}

/// <https://a2ui.open.bot/components/Column>
pub fn render_column(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_stack_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        StackProps::default()
    });
    let default_gap = if spec.id == ROOT_COMPONENT_ID {
        ROOT_COLUMN_GAP
    } else {
        COLUMN_GAP
    };
    let gap = stack_gap(spec, context, default_gap);
    let children = context.children(spec, "children", window, cx);
    column_element(&props, gap, children).into_any_element()
}

fn column_element(props: &StackProps, gap: f32, children: Vec<AnyElement>) -> Div {
    apply_stack(div().flex().flex_col(), props)
        .gap(px(gap))
        .children(children)
}

/// Components whose natural width is their content. In a row they keep that width rather than
/// share the row; every other component, including an unknown one, fills its share.
const CONTENT_SIZED: &[&str] = &[
    "Text",
    "Title",
    "Heading",
    "InlineHeader",
    "Caption",
    "Label",
    "Bold",
    "Italic",
    "Underline",
    "Strikethrough",
    "Icon",
    "Badge",
    "TagList",
    "Link",
    "Avatar",
    "Button",
    "ButtonGroup",
    "CheckBox",
    "ChoicePicker",
    "TextField",
    "Slider",
    "DateTimeInput",
    "FollowUp",
];

/// How much of a row's width a child takes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Share {
    /// An equal share of the row, for charts, tables, cards and other containers.
    Fill,
    Weight(f64),
    /// Its content's width, shrinking so long text wraps.
    Content,
    /// Placed as is: a divider, or a spacer that grows by itself.
    Own,
}

/// The share of each child listed in `children`, in the order `RenderContext::children`
/// renders them; both skip entries that are not IDs. A template list has no IDs to look up,
/// so its children fill. A child that has not arrived yet fills too.
fn child_shares(spec: &ComponentSpec, context: &RenderContext) -> Vec<Share> {
    let Some(Value::Array(ids)) = spec.prop("children") else {
        return Vec::new();
    };
    ids.iter()
        .filter_map(Value::as_str)
        .map(|id| {
            let Some(child) = context.surface().component(id) else {
                return Share::Fill;
            };
            let kind = child.component.as_str();
            if matches!(kind, "Divider" | "Spacer") {
                return Share::Own;
            }
            match context.peek_number(child, "weight") {
                Some(weight) if weight > 0.0 => Share::Weight(weight),
                Some(_) => Share::Content,
                None if CONTENT_SIZED.contains(&kind) => Share::Content,
                None => Share::Fill,
            }
        })
        .collect()
}

/// <https://a2ui.open.bot/components/Row>
///
/// Charts, tables and containers have no width of their own, so each sits in a cell that
/// shares the row: equally, or in proportion to its `weight`. Text, icons, buttons and other
/// content-sized children keep their own width unless they have a `weight`.
///
/// A row whose `justify` packs children elsewhere than the start keeps every child at its own
/// width, so `spaceBetween` still pushes a label and a value apart.
pub fn render_row(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_stack_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        StackProps::default()
    });
    let gap = stack_gap(spec, context, ROW_GAP);
    let shares = child_shares(spec, context);
    let children = context.children(spec, "children", window, cx);
    row_element(&props, gap, &shares, children)
}

fn row_element(
    props: &StackProps,
    gap: f32,
    shares: &[Share],
    children: Vec<AnyElement>,
) -> AnyElement {
    let row = apply_stack(div().flex().flex_row(), props).gap(px(gap));
    if !matches!(props.justify, Justify::Start | Justify::Stretch) {
        return row.children(children).into_any_element();
    }
    let cells = children.into_iter().enumerate().map(|(index, child)| {
        let cell = || {
            div()
                .min_w_0()
                .debug_selector(|| format!("a2ui-row-cell-{index}"))
        };
        match shares.get(index).copied().unwrap_or(Share::Fill) {
            Share::Own => child,
            Share::Content => cell().flex_shrink(1.).child(child).into_any_element(),
            Share::Fill => cell()
                .flex()
                .flex_col()
                .flex_1()
                .child(child)
                .into_any_element(),
            Share::Weight(weight) => cell()
                .flex()
                .flex_col()
                .flex_grow(weight as f32)
                .flex_basis(px(0.))
                .child(child)
                .into_any_element(),
        }
    });
    row.children(cells).into_any_element()
}

/// A child that fills has no width of its own, and a chart in one collapses to nothing in a row
/// that wraps. Its cell grows from a minimum width, so the row wraps before the child gets narrow.
fn wrapping_cell(share: Share, index: usize, child: AnyElement) -> AnyElement {
    let grow = match share {
        Share::Fill => 1.0,
        Share::Weight(weight) => weight as f32,
        Share::Content | Share::Own => return child,
    };
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .flex_grow(grow)
        .flex_basis(px(WRAP_FILL_BASIS))
        .debug_selector(|| format!("a2ui-wrap-cell-{index}"))
        .child(child)
        .into_any_element()
}

/// The `Stack` of the official OpenUI library. It lays out as `Column` or `Row` does, with a
/// row sharing its width in the same way. A wrapping stack lets every child keep its own width,
/// because children that fill have no width to wrap at.
pub fn render_stack(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_flex_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        FlexProps::default()
    });
    let shares = child_shares(spec, context);
    let children = context.children(spec, "children", window, cx);
    match (props.direction, props.wrap) {
        (Direction::Column, false) => {
            column_element(&props.stack, props.gap, children).into_any_element()
        }
        (Direction::Row, false) => row_element(&props.stack, props.gap, &shares, children),
        (_, true) => {
            let element = match props.direction {
                Direction::Column => div().flex().flex_col(),
                Direction::Row => div().flex().flex_row(),
            };
            let children: Vec<AnyElement> = match props.direction {
                Direction::Column => children,
                Direction::Row => children
                    .into_iter()
                    .enumerate()
                    .map(|(index, child)| {
                        wrapping_cell(
                            shares.get(index).copied().unwrap_or(Share::Fill),
                            index,
                            child,
                        )
                    })
                    .collect(),
            };
            apply_stack(element.flex_wrap(), &props.stack)
                .gap(px(props.gap))
                .children(children)
                .into_any_element()
        }
    }
}

/// <https://a2ui.open.bot/components/Box>
///
/// Only `direction`, `align`, `justify`, `gap`, `padding` and `weight` are rendered.
/// The other documented props (`background`, `border`, `radius`, sizing, `wrap`, ...)
/// are not implemented yet.
pub fn render_box(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_box_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        BoxProps::default()
    });
    let children = context.children(spec, "children", window, cx);
    let element = match props.direction {
        Direction::Column => div().flex().flex_col(),
        Direction::Row => div().flex().flex_row(),
    };
    let element = apply_stack(element, &props.stack);
    let element = match props.gap {
        Some(gap) => element.gap(px(gap)),
        None => element,
    };
    let element = match props.padding {
        Some(padding) => element.p(px(padding)),
        None => element,
    };
    element.children(children).into_any_element()
}

/// <https://a2ui.open.bot/components/Grid>
pub fn render_grid(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_grid_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        GridProps::default()
    });
    let children = context.children(spec, "children", window, cx);
    div()
        .grid()
        .grid_cols(props.columns)
        .children(children)
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Grid>. The page documents no props for GridItem, so
/// it renders its `child` in a grid cell and has no parser.
pub fn render_grid_item(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let child = context.child(spec, "child", window, cx);
    div().children(child).into_any_element()
}

/// <https://a2ui.open.bot/components/Card>. The basic catalog's `Card` takes one `child`
/// (<https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>).
pub fn render_card(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let props = parse_card_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        CardProps::default()
    });
    let child = context.child(spec, "child", window, cx);
    let border = cx.theme().colors().border;
    let background = cx.theme().colors().elevated_surface_background;
    let element = div()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(background);
    let element = match props.weight {
        Some(weight) => element.flex_grow(weight),
        None => element,
    };
    element.children(child).into_any_element()
}

/// <https://a2ui.open.bot/components/Spacer>
pub fn render_spacer(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_spacer_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        SpacerProps::default()
    });
    let element = div().flex_grow(1.0);
    let element = match props.min_size {
        Some(min_size) => element.min_w(px(min_size)).min_h(px(min_size)),
        None => element,
    };
    element.into_any_element()
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>
pub fn render_divider(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_divider_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        DividerProps::default()
    });
    match props.axis {
        Axis::Horizontal => Divider::horizontal().into_any_element(),
        Axis::Vertical => Divider::vertical().into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, point, size};
    use serde_json::json;

    use crate::data_model::DataModel;
    use crate::render_context::test_view::{render_at_width, render_in_view};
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

    fn codes(errors: &[ProtocolError]) -> Vec<ErrorCode> {
        errors.iter().map(|error| error.code).collect()
    }

    #[test]
    fn stack_props_defaults_bindings_and_invalid_values() {
        let (defaults, errors) = parse_with(
            json!({"id": "c", "component": "Column"}),
            json!({}),
            parse_stack_props,
        );
        assert_eq!(defaults, Ok(StackProps::default()));
        assert!(errors.is_empty());

        let bound = json!({
            "id": "c", "component": "Row",
            "justify": {"@path": "/justify"}, "align": "end", "weight": {"@path": "/weight"}
        });
        let (result, errors) = parse_with(
            bound,
            json!({"justify": "spaceEvenly", "weight": 2}),
            parse_stack_props,
        );
        assert_eq!(
            result,
            Ok(StackProps {
                justify: Justify::SpaceEvenly,
                align: Align::End,
                weight: Some(2.0),
            })
        );
        assert!(errors.is_empty());

        let (result, _) = parse_with(
            json!({"id": "c", "component": "Column", "justify": "sideways"}),
            json!({}),
            parse_stack_props,
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );

        let (result, _) = parse_with(
            json!({"id": "c", "component": "Column", "weight": -1}),
            json!({}),
            parse_stack_props,
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );

        let (result, errors) = parse_with(
            json!({"id": "c", "component": "Column", "weight": "heavy"}),
            json!({}),
            parse_stack_props,
        );
        assert_eq!(result, Ok(StackProps::default()));
        assert_eq!(codes(&errors), vec![ErrorCode::ExpressionError]);
    }

    #[test]
    fn every_justify_and_align_maps_to_a_flex_style() {
        for justify in [
            Justify::Start,
            Justify::Center,
            Justify::End,
            Justify::SpaceBetween,
            Justify::SpaceAround,
            Justify::SpaceEvenly,
            Justify::Stretch,
        ] {
            for align in [Align::Start, Align::Center, Align::End, Align::Stretch] {
                let props = StackProps {
                    justify,
                    align,
                    weight: Some(1.0),
                };
                apply_stack(div(), &props);
            }
        }
    }

    #[test]
    fn box_props_default_to_a_column_and_read_gap_and_padding() {
        let (defaults, _) = parse_with(
            json!({"id": "b", "component": "Box"}),
            json!({}),
            parse_box_props,
        );
        assert_eq!(defaults, Ok(BoxProps::default()));

        let (result, _) = parse_with(
            json!({"id": "b", "component": "Box", "direction": "row", "gap": 8, "padding": {"@path": "/pad"}}),
            json!({"pad": 4}),
            parse_box_props,
        );
        assert_eq!(
            result,
            Ok(BoxProps {
                direction: Direction::Row,
                stack: StackProps::default(),
                gap: Some(8.0),
                padding: Some(4.0),
            })
        );

        let (result, _) = parse_with(
            json!({"id": "b", "component": "Box", "direction": "diagonal"}),
            json!({}),
            parse_box_props,
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );

        let (result, _) = parse_with(
            json!({"id": "b", "component": "Box", "padding": -4}),
            json!({}),
            parse_box_props,
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
    }

    #[test]
    fn grid_props_need_a_whole_number_of_columns() {
        let parse = |columns: Value| {
            parse_with(
                json!({"id": "g", "component": "Grid", "columns": columns}),
                json!({"n": 3}),
                parse_grid_props,
            )
            .0
        };
        let (defaults, _) = parse_with(
            json!({"id": "g", "component": "Grid"}),
            json!({}),
            parse_grid_props,
        );
        assert_eq!(defaults, Ok(GridProps { columns: 2 }));
        assert_eq!(parse(json!(3)), Ok(GridProps { columns: 3 }));
        assert_eq!(parse(json!({"@path": "/n"})), Ok(GridProps { columns: 3 }));
        assert_eq!(
            parse(json!(0)).err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(
            parse(json!(2.5)).err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(
            parse(json!(70000)).err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
    }

    #[test]
    fn scenario_a_grid_has_two_columns_unless_it_says_otherwise() {
        let (result, _) = parse_with(
            json!({"id": "g", "component": "Grid"}),
            json!({}),
            parse_grid_props,
        );
        assert_eq!(result, Ok(GridProps { columns: 2 }));
        let (result, _) = parse_with(
            json!({"id": "g", "component": "Grid", "columns": 4}),
            json!({}),
            parse_grid_props,
        );
        assert_eq!(result, Ok(GridProps { columns: 4 }));
    }

    #[test]
    fn card_spacer_and_divider_props() {
        let (result, _) = parse_with(
            json!({"id": "k", "component": "Card", "weight": 1}),
            json!({}),
            parse_card_props,
        );
        assert_eq!(result, Ok(CardProps { weight: Some(1.0) }));

        let (result, _) = parse_with(
            json!({"id": "s", "component": "Spacer"}),
            json!({}),
            parse_spacer_props,
        );
        assert_eq!(result, Ok(SpacerProps { min_size: None }));
        let (result, _) = parse_with(
            json!({"id": "s", "component": "Spacer", "minSize": -2}),
            json!({}),
            parse_spacer_props,
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );

        let (result, _) = parse_with(
            json!({"id": "d", "component": "Divider"}),
            json!({}),
            parse_divider_props,
        );
        assert_eq!(result, Ok(DividerProps::default()));
        let (result, _) = parse_with(
            json!({"id": "d", "component": "Divider", "axis": {"@path": "/axis"}}),
            json!({"axis": "vertical"}),
            parse_divider_props,
        );
        assert_eq!(
            result,
            Ok(DividerProps {
                axis: Axis::Vertical
            })
        );
        let (result, _) = parse_with(
            json!({"id": "d", "component": "Divider", "axis": "diagonal"}),
            json!({}),
            parse_divider_props,
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
    }

    #[test]
    fn scenario_a_divider_is_vertical_when_its_axis_is_vertical() {
        let (result, _) = parse_with(
            json!({"id": "d", "component": "Divider", "axis": "vertical"}),
            json!({}),
            parse_divider_props,
        );
        assert_eq!(
            result,
            Ok(DividerProps {
                axis: Axis::Vertical
            })
        );
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    fn echo_text(
        spec: &ComponentSpec,
        context: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let text = context.string(spec, "text").unwrap_or_default();
        context.report(ProtocolError::new(ErrorCode::ExpressionError, text));
        div().into_any_element()
    }

    /// Renders `components` from the root and returns what was reported. `echo_text`
    /// reports each text, so the messages show what rendered and in what order.
    fn render_components(components: Vec<Value>, cx: &mut TestAppContext) -> Vec<ProtocolError> {
        let mut surface = Surface::new("test");
        for component in components {
            let spec = ComponentSpec::from_value(component).expect("valid component");
            surface.upsert_component(spec);
        }
        let mut catalog = Catalog::new();
        register(&mut catalog);
        catalog.register("Text", echo_text);
        let window = cx.add_empty_window();
        let mut errors = Vec::new();
        window.draw(
            point(px(0.), px(0.)),
            size(px(800.), px(600.)),
            |window, cx| {
                let mut context = RenderContext::new(&surface, &catalog);
                let element = context.render_root(window, cx);
                errors = context.take_errors();
                element
            },
        );
        errors
    }

    #[gpui::test]
    fn scenario_a_column_renders_its_children_in_order(cx: &mut TestAppContext) {
        init(cx);
        let errors = render_components(
            vec![
                json!({"id": "root", "component": "Column", "children": ["a", "b", "c"]}),
                json!({"id": "a", "component": "Text", "text": "first"}),
                json!({"id": "b", "component": "Text", "text": "second"}),
                json!({"id": "c", "component": "Text", "text": "third"}),
            ],
            cx,
        );
        let messages: Vec<&str> = errors.iter().map(|error| error.message.as_str()).collect();
        assert_eq!(messages, vec!["first", "second", "third"]);
    }

    #[gpui::test]
    fn scenario_an_invalid_justify_value_is_reported_and_the_children_still_render(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let errors = render_components(
            vec![
                json!({"id": "root", "component": "Row", "justify": "sideways", "children": ["a"]}),
                json!({"id": "a", "component": "Text", "text": "kept"}),
            ],
            cx,
        );
        assert_eq!(
            codes(&errors),
            vec![ErrorCode::ParseError, ErrorCode::ExpressionError]
        );
        assert_eq!(errors[1].message, "kept");
    }

    fn probe(
        spec: &ComponentSpec,
        _: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        div()
            .h(px(10.))
            .debug_selector(|| format!("probe-{}", spec.id))
            .into_any_element()
    }

    /// Lays out `components` from the root in a view `width` pixels wide. `Probe` children
    /// record their bounds under `probe-<id>`.
    fn lay_out(
        components: Vec<Value>,
        width: f32,
        cx: &mut TestAppContext,
    ) -> &mut VisualTestContext {
        let mut surface = Surface::new("test");
        for component in components {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let mut catalog = Catalog::new();
        register(&mut catalog);
        catalog.register("Probe", probe);
        render_at_width(cx, surface, catalog, ROOT_COMPONENT_ID, width)
    }

    fn probes(ids: &[&str]) -> Vec<Value> {
        ids.iter()
            .map(|id| json!({"id": id, "component": "Probe"}))
            .collect()
    }

    fn bounds_of(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} was not laid out"))
    }

    #[gpui::test]
    fn scenario_children_of_a_row_share_its_width_equally(cx: &mut TestAppContext) {
        init(cx);
        let mut components =
            vec![json!({"id": "root", "component": "Row", "children": ["a", "b", "c"]})];
        components.extend(probes(&["a", "b", "c"]));
        let cx = lay_out(components, 632., cx);
        let (a, b, c) = (
            bounds_of(cx, "probe-a"),
            bounds_of(cx, "probe-b"),
            bounds_of(cx, "probe-c"),
        );
        assert_eq!(a.size.width, b.size.width);
        assert_eq!(b.size.width, c.size.width);
        assert_eq!(b.left() - a.right(), px(ROW_GAP));
        assert_eq!(c.right() - a.left(), px(632.));
    }

    #[gpui::test]
    fn scenario_a_weighted_row_child_takes_its_share_of_the_width(cx: &mut TestAppContext) {
        init(cx);
        let mut components = vec![
            json!({"id": "root", "component": "Row", "children": ["a", "b"], "gap": 0}),
            json!({"id": "a", "component": "Probe", "weight": 2}),
        ];
        components.extend(probes(&["b"]));
        let cx = lay_out(components, 300., cx);
        assert_eq!(bounds_of(cx, "probe-a").size.width, px(200.));
        assert_eq!(bounds_of(cx, "probe-b").size.width, px(100.));
    }

    #[gpui::test]
    fn scenario_a_row_that_sets_justify_keeps_its_children_at_their_own_width(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let mut components = vec![json!({
            "id": "root", "component": "Row", "children": ["a", "b"], "justify": "spaceBetween"
        })];
        components.extend(probes(&["a", "b"]));
        let cx = lay_out(components, 300., cx);
        assert_eq!(bounds_of(cx, "probe-a").size.width, px(0.));
        assert_eq!(bounds_of(cx, "probe-b").right(), px(300.));
    }

    #[test]
    fn each_row_child_takes_the_share_its_kind_and_weight_give() {
        let mut surface = Surface::new("test");
        for component in [
            json!({"id": "row", "component": "Row", "children": ["d", "s", "z", "w", "e", "later", "h"]}),
            json!({"id": "d", "component": "Divider", "axis": "vertical"}),
            json!({"id": "s", "component": "Spacer"}),
            json!({"id": "z", "component": "Text", "weight": 0}),
            json!({"id": "w", "component": "Text", "weight": {"@path": "/weight"}}),
            json!({"id": "e", "component": "Text", "weight": "heavy"}),
            json!({"id": "h", "component": "InlineHeader", "heading": "Runs"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        surface.data_model = DataModel::new(json!({"weight": 3}));
        let catalog = Catalog::new();
        let context = RenderContext::new(&surface, &catalog);
        let row = surface.component("row").expect("the row exists");
        // "e" has an invalid weight, which the Text reports itself, so it keeps its content
        // width; "later" has not arrived yet, so its placeholder fills.
        assert_eq!(
            child_shares(row, &context),
            vec![
                Share::Own,
                Share::Own,
                Share::Content,
                Share::Weight(3.0),
                Share::Content,
                Share::Fill,
                Share::Content
            ]
        );
    }

    /// Lays out a row of real components `width` pixels wide and returns the bounds of its first two cells.
    fn row_cells(
        children: Vec<Value>,
        width: f32,
        cx: &mut TestAppContext,
    ) -> (Bounds<Pixels>, Bounds<Pixels>) {
        let mut surface = Surface::new("test");
        surface.upsert_component(
            ComponentSpec::from_value(
                json!({"id": "root", "component": "Row", "children": ["a", "b"]}),
            )
            .expect("valid component"),
        );
        for child in children {
            surface.upsert_component(ComponentSpec::from_value(child).expect("valid component"));
        }
        let cx = render_at_width(
            cx,
            surface,
            Catalog::with_all_components(),
            ROOT_COMPONENT_ID,
            width,
        );
        (
            bounds_of(cx, "a2ui-row-cell-0"),
            bounds_of(cx, "a2ui-row-cell-1"),
        )
    }

    #[gpui::test]
    fn scenario_an_icon_beside_text_keeps_its_own_width(cx: &mut TestAppContext) {
        init(cx);
        let (icon, text) = row_cells(
            vec![
                json!({"id": "a", "component": "Icon", "name": "info"}),
                json!({"id": "b", "component": "Text", "text": "Two runs failed"}),
            ],
            400.,
            cx,
        );
        assert!(icon.size.width < px(40.), "{icon:?}");
        assert_eq!(text.left() - icon.right(), px(ROW_GAP));
        assert!(text.size.width < px(200.), "{text:?}");
    }

    #[gpui::test]
    fn scenario_buttons_in_a_row_keep_their_own_width(cx: &mut TestAppContext) {
        init(cx);
        let (first, second) = row_cells(
            vec![
                json!({"id": "a", "component": "Button", "label": "Retry"}),
                json!({"id": "b", "component": "Button", "label": "Skip"}),
            ],
            1200.,
            cx,
        );
        // Each button is a preview chip with a long note, so the pane is wide enough for both.
        assert!(first.size.width < px(592.), "{first:?}");
        assert_eq!(second.left() - first.right(), px(ROW_GAP));
        assert!(second.right() < px(1200.), "{second:?}");
    }

    #[gpui::test]
    fn scenario_a_column_puts_a_gap_between_its_children(cx: &mut TestAppContext) {
        init(cx);
        let mut components = vec![
            json!({"id": "root", "component": "Column", "children": ["a", "inner"]}),
            json!({"id": "inner", "component": "Column", "children": ["b", "c"]}),
        ];
        components.extend(probes(&["a", "b", "c"]));
        let cx = lay_out(components, 300., cx);
        let (a, b, c) = (
            bounds_of(cx, "probe-a"),
            bounds_of(cx, "probe-b"),
            bounds_of(cx, "probe-c"),
        );
        assert_eq!(b.top() - a.bottom(), px(ROOT_COLUMN_GAP));
        assert_eq!(c.top() - b.bottom(), px(COLUMN_GAP));
    }

    #[gpui::test]
    fn scenario_an_explicit_gap_replaces_the_default_gap(cx: &mut TestAppContext) {
        init(cx);
        let mut components = vec![
            json!({"id": "root", "component": "Column", "children": ["a", "inner"], "gap": 2}),
            json!({
                "id": "inner", "component": "Column", "children": ["b", "c"],
                "disableAutoSpacing": true
            }),
        ];
        components.extend(probes(&["a", "b", "c"]));
        let cx = lay_out(components, 300., cx);
        let (a, b, c) = (
            bounds_of(cx, "probe-a"),
            bounds_of(cx, "probe-b"),
            bounds_of(cx, "probe-c"),
        );
        assert_eq!(b.top() - a.bottom(), px(8.));
        assert_eq!(c.top(), b.bottom());
    }

    #[test]
    fn a_text_gap_keeps_the_default_and_a_negative_gap_is_reported() {
        let parse = |gap: Value| {
            parse_with(
                json!({"id": "c", "component": "Column", "gap": gap}),
                json!({}),
                |spec, context| parse_stack_gap(spec, context, COLUMN_GAP),
            )
        };
        assert_eq!(
            parse(json!(-1)).0.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(
            parse(json!([1])).0.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(parse(json!("small")), (Ok(COLUMN_GAP), Vec::new()));
    }

    fn parse_stack(props: Value) -> Result<FlexProps, ProtocolError> {
        let mut component = json!({"id": "s", "component": "Stack", "children": []});
        if let (Some(target), Value::Object(extra)) = (component.as_object_mut(), props) {
            target.extend(extra);
        }
        parse_with(component, json!({}), parse_flex_props).0
    }

    fn stack_with(props: Value) -> FlexProps {
        parse_stack(props).expect("valid stack props")
    }

    fn stack_error(props: Value) -> Option<ErrorCode> {
        parse_stack(props).err().map(|error| error.code)
    }

    #[test]
    fn scenario_a_stack_is_a_column_with_a_medium_gap_unless_it_says_otherwise() {
        let defaults = stack_with(json!({}));
        assert_eq!(defaults, FlexProps::default());
        assert_eq!(defaults.direction, Direction::Column);
        assert_eq!(defaults.gap, COLUMN_GAP);
        assert_eq!(defaults.stack.justify, Justify::Start);
        assert_eq!(defaults.stack.align, Align::Stretch);
        assert!(!defaults.wrap);
    }

    #[test]
    fn scenario_a_stack_reads_direction_gap_align_justify_and_wrap() {
        assert_eq!(
            stack_with(json!({"direction": "row"})).direction,
            Direction::Row
        );
        assert_eq!(
            stack_with(json!({"direction": "column"})).direction,
            Direction::Column
        );
        for (name, pixels) in [
            ("none", 0.0),
            ("xs", 6.0),
            ("s", 8.0),
            ("m", 12.0),
            ("l", 20.0),
            ("xl", 24.0),
            ("2xl", 36.0),
        ] {
            assert_eq!(stack_with(json!({"gap": name})).gap, pixels, "{name}");
        }
        for (name, align) in [
            ("start", Align::Start),
            ("center", Align::Center),
            ("end", Align::End),
            ("stretch", Align::Stretch),
            ("baseline", Align::Baseline),
        ] {
            assert_eq!(stack_with(json!({"align": name})).stack.align, align);
        }
        for (name, justify) in [
            ("start", Justify::Start),
            ("center", Justify::Center),
            ("end", Justify::End),
            ("between", Justify::SpaceBetween),
            ("around", Justify::SpaceAround),
            ("evenly", Justify::SpaceEvenly),
        ] {
            assert_eq!(stack_with(json!({"justify": name})).stack.justify, justify);
        }
        assert!(stack_with(json!({"wrap": true})).wrap);
    }

    #[test]
    fn scenario_a_wrapping_stack_treats_between_as_start() {
        let wrapping = stack_with(json!({"wrap": true, "justify": "between"}));
        assert_eq!(wrapping.stack.justify, Justify::Start);
        let wrapping_evenly = stack_with(json!({"wrap": true, "justify": "evenly"}));
        assert_eq!(wrapping_evenly.stack.justify, Justify::SpaceEvenly);
        let single_line = stack_with(json!({"wrap": false, "justify": "between"}));
        assert_eq!(single_line.stack.justify, Justify::SpaceBetween);
    }

    #[test]
    fn scenario_a_stack_rejects_the_words_of_column_and_row() {
        assert_eq!(
            stack_error(json!({"direction": "col"})),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(
            stack_error(json!({"gap": "huge"})),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(stack_error(json!({"gap": 3})), Some(ErrorCode::ParseError));
        assert_eq!(
            stack_error(json!({"align": "spaceBetween"})),
            Some(ErrorCode::ParseError)
        );
        assert_eq!(
            stack_error(json!({"justify": "spaceBetween"})),
            Some(ErrorCode::ParseError)
        );
        let (result, errors) = parse_with(
            json!({"id": "s", "component": "Stack", "wrap": "yes"}),
            json!({}),
            parse_flex_props,
        );
        assert_eq!(result, Ok(FlexProps::default()));
        assert_eq!(codes(&errors), vec![ErrorCode::ExpressionError]);
    }

    fn wide(
        spec: &ComponentSpec,
        _: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        div()
            .w(px(60.))
            .h(px(10.))
            .debug_selector(|| format!("probe-{}", spec.id))
            .into_any_element()
    }

    fn lay_out_wide(
        components: Vec<Value>,
        width: f32,
        cx: &mut TestAppContext,
    ) -> &mut VisualTestContext {
        let mut surface = Surface::new("test");
        for component in components {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let mut catalog = Catalog::new();
        register(&mut catalog);
        catalog.register("Badge", wide);
        render_at_width(cx, surface, catalog, ROOT_COMPONENT_ID, width)
    }

    fn wide_probes(ids: &[&str]) -> Vec<Value> {
        ids.iter()
            .map(|id| json!({"id": id, "component": "Badge"}))
            .collect()
    }

    #[gpui::test]
    fn scenario_a_column_stack_puts_its_gap_between_its_children(cx: &mut TestAppContext) {
        init(cx);
        let mut components =
            vec![json!({"id": "root", "component": "Stack", "children": ["a", "b", "c"]})];
        components.extend(probes(&["a", "b", "c"]));
        let cx = lay_out(components, 300., cx);
        let (a, b, c) = (
            bounds_of(cx, "probe-a"),
            bounds_of(cx, "probe-b"),
            bounds_of(cx, "probe-c"),
        );
        assert_eq!(b.top() - a.bottom(), px(12.));
        assert_eq!(c.top() - b.bottom(), px(12.));

        let mut components =
            vec![json!({"id": "root", "component": "Stack", "children": ["a", "b"], "gap": "2xl"})];
        components.extend(probes(&["a", "b"]));
        let cx = lay_out(components, 300., cx);
        assert_eq!(
            bounds_of(cx, "probe-b").top() - bounds_of(cx, "probe-a").bottom(),
            px(36.)
        );
    }

    #[gpui::test]
    fn scenario_a_row_stack_shares_its_width_like_a_row(cx: &mut TestAppContext) {
        init(cx);
        let mut components = vec![json!({
            "id": "root", "component": "Stack", "direction": "row", "gap": "none",
            "children": ["a", "b", "c"]
        })];
        components.extend(probes(&["a", "b", "c"]));
        let cx = lay_out(components, 300., cx);
        for id in ["probe-a", "probe-b", "probe-c"] {
            assert_eq!(bounds_of(cx, id).size.width, px(100.), "{id}");
        }

        let mut components = vec![json!({
            "id": "root", "component": "Stack", "direction": "row", "children": ["a", "b"]
        })];
        components.extend(probes(&["a", "b"]));
        let cx = lay_out(components, 300., cx);
        assert_eq!(
            bounds_of(cx, "probe-b").left() - bounds_of(cx, "probe-a").right(),
            px(12.)
        );
    }

    #[gpui::test]
    fn scenario_a_row_stack_keeps_text_at_its_own_width_beside_a_card(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        for component in [
            json!({"id": "root", "component": "Stack", "direction": "row", "children": ["a", "b"]}),
            json!({"id": "a", "component": "Icon", "name": "info"}),
            json!({"id": "b", "component": "Card", "child": "c"}),
            json!({"id": "c", "component": "Text", "text": "Two runs failed"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let cx = render_at_width(
            cx,
            surface,
            Catalog::with_all_components(),
            ROOT_COMPONENT_ID,
            400.,
        );
        let icon = bounds_of(cx, "a2ui-row-cell-0");
        let card = bounds_of(cx, "a2ui-row-cell-1");
        assert!(icon.size.width < px(40.), "{icon:?}");
        assert_eq!(card.left() - icon.right(), px(12.));
        assert_eq!(card.right(), px(400.));
    }

    #[gpui::test]
    fn scenario_a_wrapping_row_stack_wraps_children_at_their_own_width(cx: &mut TestAppContext) {
        init(cx);
        let mut components = vec![json!({
            "id": "root", "component": "Stack", "direction": "row", "wrap": true,
            "gap": "none", "children": ["a", "b", "c"]
        })];
        components.extend(wide_probes(&["a", "b", "c"]));
        let cx = lay_out_wide(components, 150., cx);
        let (a, b, c) = (
            bounds_of(cx, "probe-a"),
            bounds_of(cx, "probe-b"),
            bounds_of(cx, "probe-c"),
        );
        assert_eq!(a.size.width, px(60.));
        assert_eq!(b.left(), a.right());
        assert_eq!(c.left(), a.left());
        assert!(c.top() >= a.bottom(), "the third child wraps");
    }

    #[gpui::test]
    fn scenario_a_row_stack_that_sets_justify_keeps_its_children_at_their_own_width(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let mut components = vec![json!({
            "id": "root", "component": "Stack", "direction": "row", "justify": "between",
            "children": ["a", "b"]
        })];
        components.extend(wide_probes(&["a", "b"]));
        let cx = lay_out_wide(components, 300., cx);
        assert_eq!(bounds_of(cx, "probe-a").left(), px(0.));
        assert_eq!(bounds_of(cx, "probe-b").right(), px(300.));
    }

    #[gpui::test]
    fn scenario_an_invalid_stack_value_is_reported_and_the_children_still_render(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let mut surface = Surface::new("test");
        for component in [
            json!({"id": "root", "component": "Stack", "gap": "huge", "children": ["a", "b"]}),
            json!({"id": "a", "component": "Text", "text": "first"}),
            json!({"id": "b", "component": "Text", "text": "second"}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let catalog = || {
            let mut catalog = Catalog::new();
            register(&mut catalog);
            catalog.register("Text", wide);
            catalog
        };
        let errors = render_in_view(cx, surface.clone(), catalog(), &[ROOT_COMPONENT_ID]);
        assert_eq!(codes(&errors), vec![ErrorCode::ParseError]);
        let cx = render_at_width(cx, surface, catalog(), ROOT_COMPONENT_ID, 300.);
        assert!(cx.debug_bounds("probe-a").is_some());
        assert!(cx.debug_bounds("probe-b").is_some());
    }

    #[gpui::test]
    fn scenario_a_wrapping_row_stack_gives_a_chart_a_width_to_draw_in(cx: &mut TestAppContext) {
        init(cx);
        let mut surface = Surface::new("test");
        for component in [
            json!({"id": "root", "component": "Stack", "direction": "row", "wrap": true,
                   "gap": "none", "children": ["a", "b"]}),
            json!({"id": "a", "component": "Card", "child": "chart-a"}),
            json!({"id": "b", "component": "Card", "child": "chart-b"}),
            json!({"id": "chart-a", "component": "BarChart",
                   "data": [{"x": "Mon", "y": 3}, {"x": "Tue", "y": 1}]}),
            json!({"id": "chart-b", "component": "BarChart",
                   "data": [{"x": "Mon", "y": 2}, {"x": "Tue", "y": 4}]}),
        ] {
            surface
                .upsert_component(ComponentSpec::from_value(component).expect("valid component"));
        }
        let cx = render_at_width(
            cx,
            surface,
            Catalog::with_all_components(),
            ROOT_COMPONENT_ID,
            600.,
        );
        let (first, second) = (
            bounds_of(cx, "a2ui-wrap-cell-0"),
            bounds_of(cx, "a2ui-wrap-cell-1"),
        );
        assert_eq!(first.size.width, px(300.));
        assert_eq!(second.size.width, px(300.));
        assert_eq!(second.left(), first.right(), "both fit on one line");
        assert!(cx.debug_bounds("a2ui-chart-too-narrow").is_none());
    }
}
