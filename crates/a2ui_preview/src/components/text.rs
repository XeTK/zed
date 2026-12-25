//! Text components: `Text` and `Title`. Each `parse_*_props` reads props through
//! `RenderContext` and has no GPUI dependency; each `render_*` only builds `ui::Label`
//! elements from the parsed props.

use gpui::{AnyElement, App, FontWeight, Window, div};
use ui::prelude::*;

use super::layout::{choice, non_negative};
use crate::catalog::Catalog;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Text", render_text);
    catalog.register("Title", render_title);
    catalog.register("Heading", render_heading);
    catalog.register("InlineHeader", render_inline_header);
    catalog.register("Caption", render_caption);
    catalog.register("Label", render_label);
    catalog.register("Bold", render_bold);
    catalog.register("Italic", render_italic);
    catalog.register("Underline", render_underline);
    catalog.register("Strikethrough", render_strikethrough);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Weight {
    #[default]
    Normal,
    Medium,
    Semibold,
    Bold,
}

const WEIGHT: &[(&str, Weight)] = &[
    ("normal", Weight::Normal),
    ("medium", Weight::Medium),
    ("semibold", Weight::Semibold),
    ("bold", Weight::Bold),
];

impl Weight {
    fn font_weight(self) -> FontWeight {
        match self {
            Weight::Normal => FontWeight::NORMAL,
            Weight::Medium => FontWeight::MEDIUM,
            Weight::Semibold => FontWeight::SEMIBOLD,
            Weight::Bold => FontWeight::BOLD,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Variant {
    #[default]
    Body,
    Caption,
}

const VARIANT: &[(&str, Variant)] = &[("body", Variant::Body), ("caption", Variant::Caption)];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    ThreeXs,
    TwoXs,
    Xs,
    Sm,
    #[default]
    Md,
    Lg,
    Xl,
    TwoXl,
    ThreeXl,
}

const LABEL_SIZES: &[(&str, Size)] = &[
    ("3xs", Size::ThreeXs),
    ("2xs", Size::TwoXs),
    ("xs", Size::Xs),
    ("sm", Size::Sm),
    ("md", Size::Md),
    ("lg", Size::Lg),
];

const CAPTION_SIZES: &[(&str, Size)] = &[("sm", Size::Sm), ("md", Size::Md), ("lg", Size::Lg)];

const TITLE_SIZES: &[(&str, Size)] = &[
    ("sm", Size::Sm),
    ("md", Size::Md),
    ("lg", Size::Lg),
    ("xl", Size::Xl),
    ("2xl", Size::TwoXl),
    ("3xl", Size::ThreeXl),
];

/// `ui::LabelSize` stops at `Large`, so the sizes above `lg` all render as `Large`.
fn label_size(size: Size) -> LabelSize {
    match size {
        Size::ThreeXs | Size::TwoXs | Size::Xs => LabelSize::XSmall,
        Size::Sm => LabelSize::Small,
        Size::Md => LabelSize::Default,
        Size::Lg | Size::Xl | Size::TwoXl | Size::ThreeXl => LabelSize::Large,
    }
}

fn required_text(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<String, ProtocolError> {
    context.string(spec, "text").ok_or_else(|| {
        ProtocolError::new(
            ErrorCode::ParseError,
            format!("{} {:?}, prop `text` is required", spec.component, spec.id),
        )
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextProps {
    pub text: String,
    pub variant: Variant,
    /// The catalog's flex weight (`ComponentCommon.weight`), not a font weight.
    pub weight: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TitleProps {
    pub text: String,
    pub size: Size,
    pub strong: bool,
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>. Markdown is
/// not rendered yet; the text is shown as written.
pub fn parse_text_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<TextProps, ProtocolError> {
    let text = required_text(spec, context)?;
    let variant = context.string(spec, "variant");
    Ok(TextProps {
        text,
        variant: choice(spec, "variant", variant, VARIANT, Variant::Body)?,
        weight: non_negative(spec, "weight", context.number(spec, "weight"))?,
    })
}

/// <https://a2ui.open.bot/components/Title>
pub fn parse_title_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<TitleProps, ProtocolError> {
    let text = required_text(spec, context)?;
    let size = context.string(spec, "size");
    Ok(TitleProps {
        text,
        size: choice(spec, "size", size, TITLE_SIZES, Size::Md)?,
        strong: context.bool(spec, "strong").unwrap_or(true),
    })
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>
pub fn render_text(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_text_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        TextProps::default()
    });
    let label = Label::new(props.text);
    let label = match props.variant {
        Variant::Body => label,
        Variant::Caption => label.size(LabelSize::Small).color(Color::Muted),
    };
    match props.weight {
        Some(weight) => div().flex_grow(weight).child(label).into_any_element(),
        None => label.into_any_element(),
    }
}

/// <https://a2ui.open.bot/components/Title>. `Title` is bold unless `strong` is false.
pub fn render_title(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_title_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        TitleProps::default()
    });
    let weight = if props.strong {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    Label::new(props.text)
        .size(label_size(props.size))
        .weight(weight)
        .into_any_element()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeadingProps {
    pub text: String,
    pub subtitle: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptionProps {
    pub text: String,
    pub size: Size,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LabelProps {
    pub text: String,
    pub size: Size,
    pub weight: Weight,
}

/// <https://a2ui.open.bot/components/Heading>. `eyebrow` and `level` are not rendered.
pub fn parse_heading_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<HeadingProps, ProtocolError> {
    Ok(HeadingProps {
        text: required_text(spec, context)?,
        subtitle: context.string(spec, "subtitle"),
    })
}

/// <https://a2ui.open.bot/components/Caption>
pub fn parse_caption_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<CaptionProps, ProtocolError> {
    let text = required_text(spec, context)?;
    let size = context.string(spec, "size");
    Ok(CaptionProps {
        text,
        size: choice(spec, "size", size, CAPTION_SIZES, Size::Lg)?,
    })
}

/// <https://a2ui.open.bot/components/Label>
pub fn parse_label_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<LabelProps, ProtocolError> {
    let text = required_text(spec, context)?;
    let size = context.string(spec, "size");
    let weight = context.string(spec, "fontWeight");
    Ok(LabelProps {
        text,
        size: choice(spec, "size", size, LABEL_SIZES, Size::Sm)?,
        weight: choice(spec, "fontWeight", weight, WEIGHT, Weight::Medium)?,
    })
}

/// <https://a2ui.open.bot/components/Heading>
pub fn render_heading(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_heading_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        HeadingProps::default()
    });
    let title = Label::new(props.text)
        .size(LabelSize::Large)
        .weight(FontWeight::BOLD);
    let element = div().flex().flex_col().child(title);
    let element = match props.subtitle {
        Some(subtitle) => element.child(Label::new(subtitle).color(Color::Muted)),
        None => element,
    };
    element.into_any_element()
}

/// `Heading` under the argument names of the official OpenUI library's `InlineHeader`:
/// `heading` for `text` and `description` for `subtitle`.
fn heading_of_inline_header(spec: &ComponentSpec) -> ComponentSpec {
    let mut heading = spec.clone();
    heading.component = "Heading".to_string();
    for (official, own) in [("heading", "text"), ("description", "subtitle")] {
        if let Some(value) = heading.props.remove(official) {
            heading.props.insert(own.to_string(), value);
        }
    }
    heading
}

pub fn render_inline_header(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    render_heading(&heading_of_inline_header(spec), context, window, cx)
}

/// <https://a2ui.open.bot/components/Caption>
pub fn render_caption(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_caption_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        CaptionProps::default()
    });
    Label::new(props.text)
        .size(label_size(props.size))
        .color(Color::Muted)
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Label>
pub fn render_label(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_label_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        LabelProps::default()
    });
    Label::new(props.text)
        .size(label_size(props.size))
        .weight(props.weight.font_weight())
        .into_any_element()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoldProps {
    pub text: String,
    pub weight: Weight,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyledTextProps {
    pub text: String,
}

/// <https://a2ui.open.bot/components/Bold>. `fontWeight` overrides the default bold.
pub fn parse_bold_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<BoldProps, ProtocolError> {
    let text = required_text(spec, context)?;
    let weight = context.string(spec, "fontWeight");
    Ok(BoldProps {
        text,
        weight: choice(spec, "fontWeight", weight, WEIGHT, Weight::Bold)?,
    })
}

/// Shared by `Italic`, `Underline` and `Strikethrough`, which take only `text`.
pub fn parse_styled_text_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<StyledTextProps, ProtocolError> {
    Ok(StyledTextProps {
        text: required_text(spec, context)?,
    })
}

/// <https://a2ui.open.bot/components/Bold>
pub fn render_bold(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_bold_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        BoldProps::default()
    });
    Label::new(props.text)
        .weight(props.weight.font_weight())
        .into_any_element()
}

/// <https://a2ui.open.bot/components/Italic>
pub fn render_italic(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_styled_text_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        StyledTextProps::default()
    });
    Label::new(props.text).italic().into_any_element()
}

/// <https://a2ui.open.bot/components/Underline>
pub fn render_underline(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_styled_text_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        StyledTextProps::default()
    });
    Label::new(props.text).underline().into_any_element()
}

/// <https://a2ui.open.bot/components/Strikethrough>
pub fn render_strikethrough(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_styled_text_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        StyledTextProps::default()
    });
    Label::new(props.text).strikethrough().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn code_of<T>(result: Result<T, ProtocolError>) -> Option<ErrorCode> {
        result.err().map(|error| error.code)
    }

    #[test]
    fn text_props_read_variant_and_weight() {
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Text", "text": "hi"}),
            json!({}),
            parse_text_props,
        );
        assert_eq!(
            result,
            Ok(TextProps {
                text: "hi".to_string(),
                variant: Variant::Body,
                weight: None,
            })
        );

        let (result, errors) = parse_with(
            json!({"id": "t", "component": "Text", "text": {"@path": "/name"}, "variant": "caption", "weight": {"@path": "/w"}}),
            json!({"name": "Ada", "w": 2}),
            parse_text_props,
        );
        assert_eq!(
            result,
            Ok(TextProps {
                text: "Ada".to_string(),
                variant: Variant::Caption,
                weight: Some(2.0),
            })
        );
        assert!(errors.is_empty());

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Text", "text": null}),
            json!({}),
            parse_text_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Text", "text": "x", "variant": "shout"}),
            json!({}),
            parse_text_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
        let (result, errors) = parse_with(
            json!({"id": "t", "component": "Text", "text": "x", "weight": "heavy"}),
            json!({}),
            parse_text_props,
        );
        assert_eq!(result.map(|props| props.weight), Ok(None));
        assert_eq!(codes(&errors), vec![ErrorCode::ExpressionError]);
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Text", "text": "x", "weight": -1}),
            json!({}),
            parse_text_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn title_props_default_to_medium_and_strong() {
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Title", "text": "T"}),
            json!({}),
            parse_title_props,
        );
        assert_eq!(
            result,
            Ok(TitleProps {
                text: "T".to_string(),
                size: Size::Md,
                strong: true,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Title", "text": "T", "size": "2xl", "strong": false}),
            json!({}),
            parse_title_props,
        );
        assert_eq!(
            result,
            Ok(TitleProps {
                text: "T".to_string(),
                size: Size::TwoXl,
                strong: false,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "t", "component": "Title", "text": "T", "size": "4xl"}),
            json!({}),
            parse_title_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));

        let (result, errors) = parse_with(
            json!({"id": "t", "component": "Title", "text": "T", "strong": "yes"}),
            json!({}),
            parse_title_props,
        );
        assert_eq!(result.map(|props| props.strong), Ok(true));
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn every_size_and_weight_maps_to_a_label_style() {
        for size in [
            Size::ThreeXs,
            Size::TwoXs,
            Size::Xs,
            Size::Sm,
            Size::Md,
            Size::Lg,
            Size::Xl,
            Size::TwoXl,
            Size::ThreeXl,
        ] {
            label_size(size);
        }
        assert!(matches!(label_size(Size::Sm), LabelSize::Small));
        assert!(matches!(label_size(Size::Md), LabelSize::Default));
        assert!(matches!(label_size(Size::ThreeXl), LabelSize::Large));
        assert_eq!(Weight::Normal.font_weight(), FontWeight::NORMAL);
        assert_eq!(Weight::Medium.font_weight(), FontWeight::MEDIUM);
        assert_eq!(Weight::Semibold.font_weight(), FontWeight::SEMIBOLD);
        assert_eq!(Weight::Bold.font_weight(), FontWeight::BOLD);
    }

    #[test]
    fn heading_props_read_an_optional_subtitle() {
        let (result, _) = parse_with(
            json!({"id": "h", "component": "Heading", "text": "H", "subtitle": "sub"}),
            json!({}),
            parse_heading_props,
        );
        assert_eq!(
            result,
            Ok(HeadingProps {
                text: "H".to_string(),
                subtitle: Some("sub".to_string()),
            })
        );
        let (result, _) = parse_with(
            json!({"id": "h", "component": "Heading", "text": "H"}),
            json!({}),
            parse_heading_props,
        );
        assert_eq!(result.map(|props| props.subtitle), Ok(None));
        let (result, _) = parse_with(
            json!({"id": "h", "component": "Heading"}),
            json!({}),
            parse_heading_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn scenario_an_inline_header_is_a_heading_with_the_official_argument_names() {
        let inline_header = ComponentSpec::from_value(json!({
            "id": "h", "component": "InlineHeader", "heading": "Runs", "description": "Last week"
        }))
        .expect("valid component");
        let heading = heading_of_inline_header(&inline_header);
        assert_eq!(heading.component, "Heading");
        let surface = Surface::new("test");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_heading_props(&heading, &mut context);
        let errors = context.take_errors();
        assert_eq!(
            result,
            Ok(HeadingProps {
                text: "Runs".to_string(),
                subtitle: Some("Last week".to_string()),
            })
        );
        assert!(errors.is_empty());
    }

    #[test]
    fn caption_props_default_to_large_and_accept_numbers() {
        let (result, _) = parse_with(
            json!({"id": "c", "component": "Caption", "text": 42}),
            json!({}),
            parse_caption_props,
        );
        assert_eq!(
            result,
            Ok(CaptionProps {
                text: "42".to_string(),
                size: Size::Lg,
            })
        );
        let (result, _) = parse_with(
            json!({"id": "c", "component": "Caption", "text": "c", "size": "3xl"}),
            json!({}),
            parse_caption_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn label_props_default_to_small_and_medium_weight() {
        let (result, _) = parse_with(
            json!({"id": "l", "component": "Label", "text": "L"}),
            json!({}),
            parse_label_props,
        );
        assert_eq!(
            result,
            Ok(LabelProps {
                text: "L".to_string(),
                size: Size::Sm,
                weight: Weight::Medium,
            })
        );
        let (result, _) = parse_with(
            json!({"id": "l", "component": "Label", "text": "L", "size": "3xs", "fontWeight": "bold"}),
            json!({}),
            parse_label_props,
        );
        assert_eq!(
            result,
            Ok(LabelProps {
                text: "L".to_string(),
                size: Size::ThreeXs,
                weight: Weight::Bold,
            })
        );
        let (result, _) = parse_with(
            json!({"id": "l", "component": "Label", "text": "L", "size": "xxl"}),
            json!({}),
            parse_label_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn bold_props_default_to_bold_and_read_font_weight() {
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Bold", "text": "b"}),
            json!({}),
            parse_bold_props,
        );
        assert_eq!(
            result,
            Ok(BoldProps {
                text: "b".to_string(),
                weight: Weight::Bold,
            })
        );
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Bold", "text": "b", "fontWeight": "medium"}),
            json!({}),
            parse_bold_props,
        );
        assert_eq!(result.map(|props| props.weight), Ok(Weight::Medium));
        let (result, _) = parse_with(
            json!({"id": "b", "component": "Bold", "text": "b", "fontWeight": "light"}),
            json!({}),
            parse_bold_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn styled_text_props_need_text() {
        let (result, _) = parse_with(
            json!({"id": "i", "component": "Italic", "text": {"@path": "/word"}}),
            json!({"word": "emphasis"}),
            parse_styled_text_props,
        );
        assert_eq!(
            result,
            Ok(StyledTextProps {
                text: "emphasis".to_string(),
            })
        );
        let (result, _) = parse_with(
            json!({"id": "u", "component": "Underline"}),
            json!({}),
            parse_styled_text_props,
        );
        assert_eq!(code_of(result), Some(ErrorCode::ParseError));
    }

    #[test]
    fn scenario_a_caption_text_is_smaller_and_muted() {
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Text", "text": "small", "variant": "caption"}),
            json!({}),
            parse_text_props,
        );
        assert_eq!(result.map(|props| props.variant), Ok(Variant::Caption));
    }

    #[test]
    fn scenario_a_title_is_bold_unless_strong_is_false() {
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Title", "text": "T"}),
            json!({}),
            parse_title_props,
        );
        assert_eq!(result.map(|props| props.strong), Ok(true));
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Title", "text": "T", "strong": false}),
            json!({}),
            parse_title_props,
        );
        assert_eq!(result.map(|props| props.strong), Ok(false));
    }
}
