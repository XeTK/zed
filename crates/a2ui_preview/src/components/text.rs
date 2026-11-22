//! Text components: `Text` and `Title`. Each `parse_*_props` reads props through
//! `RenderContext` and has no GPUI dependency; each `render_*` only builds `ui::Label`
//! elements from the parsed props.

use gpui::{AnyElement, App, FontWeight, Window};
use ui::prelude::*;

use super::layout::choice;
use crate::catalog::Catalog;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Text", render_text);
    catalog.register("Title", render_title);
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
    Sm,
    #[default]
    Md,
    Lg,
    Xl,
    TwoXl,
    ThreeXl,
}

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
    pub weight: Weight,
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
    let weight = context.string(spec, "weight");
    Ok(TextProps {
        text,
        variant: choice(spec, "variant", variant, VARIANT, Variant::Body)?,
        weight: choice(spec, "weight", weight, WEIGHT, Weight::Normal)?,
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
    let label = Label::new(props.text).weight(props.weight.font_weight());
    let label = match props.variant {
        Variant::Body => label,
        Variant::Caption => label.size(LabelSize::Small).color(Color::Muted),
    };
    label.into_any_element()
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
                weight: Weight::Normal,
            })
        );

        let (result, errors) = parse_with(
            json!({"id": "t", "component": "Text", "text": {"@path": "/name"}, "variant": "caption", "weight": "bold"}),
            json!({"name": "Ada"}),
            parse_text_props,
        );
        assert_eq!(
            result,
            Ok(TextProps {
                text: "Ada".to_string(),
                variant: Variant::Caption,
                weight: Weight::Bold,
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
        let (result, _) = parse_with(
            json!({"id": "t", "component": "Text", "text": "x", "weight": "heavy"}),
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
