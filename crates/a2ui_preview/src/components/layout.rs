//! Layout containers: `Column`, `Row`, `Card`, `Spacer` and `Divider`. Each
//! `parse_*_props` reads props through `RenderContext` and has no GPUI dependency;
//! each `render_*` only builds elements from the parsed props.

use gpui::{AnyElement, App, Div, IntoElement, ParentElement, Styled, Window, div, px};
use ui::{Divider, prelude::*};

use crate::catalog::Catalog;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Column", render_column);
    catalog.register("Row", render_row);
    catalog.register("Card", render_card);
    catalog.register("Spacer", render_spacer);
    catalog.register("Divider", render_divider);
}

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

fn invalid(spec: &ComponentSpec, prop: &str, message: String) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::ParseError,
        format!("{} {:?}, prop `{prop}`: {message}", spec.component, spec.id),
    )
}

/// Maps a text prop to one of `choices`. A missing prop takes `default`; any other
/// text is an error, because silently falling back would hide a typo from the author.
fn choice<T: Copy>(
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

fn non_negative(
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
    };
    match props.weight {
        Some(weight) => element.flex_grow(weight),
        None => element,
    }
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>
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
    let children = context.children(spec, "children", window, cx);
    apply_stack(div().flex().flex_col(), &props)
        .children(children)
        .into_any_element()
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>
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
    let children = context.children(spec, "children", window, cx);
    apply_stack(div().flex().flex_row(), &props)
        .children(children)
        .into_any_element()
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
    use gpui::{TestAppContext, point, size};
    use serde_json::{Value, json};

    use crate::data_model::DataModel;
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
}
