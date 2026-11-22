//! Media: `Image`. Its URL is checked against the A2UI guide's scheme rules before
//! anything is loaded, and a URL that fails the check renders a placeholder.

use gpui::{AnyElement, App, Img, ObjectFit, Window, img, px};
use ui::prelude::*;

use super::layout::{choice, invalid};
use crate::catalog::Catalog;
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::{RenderContext, placeholder};

pub fn register(catalog: &mut Catalog) {
    catalog.register("Image", render_image);
}

/// How many characters of a URL the scheme check inspects. A `data:` URL can be
/// megabytes long, and only its prefix decides whether it is allowed.
const SCHEME_CHECK_LENGTH: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fit {
    Contain,
    Cover,
    #[default]
    Fill,
    None,
    ScaleDown,
}

const FIT: &[(&str, Fit)] = &[
    ("contain", Fit::Contain),
    ("cover", Fit::Cover),
    ("fill", Fit::Fill),
    ("none", Fit::None),
    ("scaleDown", Fit::ScaleDown),
];

impl Fit {
    fn object_fit(self) -> ObjectFit {
        match self {
            Fit::Contain => ObjectFit::Contain,
            Fit::Cover => ObjectFit::Cover,
            Fit::Fill => ObjectFit::Fill,
            Fit::None => ObjectFit::None,
            Fit::ScaleDown => ObjectFit::ScaleDown,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Variant {
    Icon,
    Avatar,
    SmallFeature,
    #[default]
    MediumFeature,
    LargeFeature,
    Header,
}

const VARIANT: &[(&str, Variant)] = &[
    ("icon", Variant::Icon),
    ("avatar", Variant::Avatar),
    ("smallFeature", Variant::SmallFeature),
    ("mediumFeature", Variant::MediumFeature),
    ("largeFeature", Variant::LargeFeature),
    ("header", Variant::Header),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageProps {
    pub url: String,
    pub fit: Fit,
    pub variant: Variant,
}

/// The guide's media URL rules: trim, allow only `http`, `https` and `data`, require a
/// host after `//`, and drop tabs and line breaks before the scheme check. Plain paths
/// are refused. There is no base URL to resolve them against, so they would read local
/// files, which the guide forbids.
pub fn check_image_url(url: &str) -> Result<String, String> {
    let trimmed =
        url.trim_matches(|character: char| character.is_whitespace() || character.is_control());
    if trimmed.is_empty() {
        return Err("is empty".to_string());
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|character| !matches!(character, '\t' | '\n' | '\r'))
        .collect();
    let head: String = cleaned.chars().take(SCHEME_CHECK_LENGTH).collect();
    let lower = head.to_ascii_lowercase();
    if lower.starts_with("data:") {
        return Ok(cleaned);
    }
    for scheme in ["https://", "http://"] {
        if let Some(rest) = lower.strip_prefix(scheme) {
            return match rest.chars().next() {
                Some(first) if first != '/' && first != '?' && first != '#' => Ok(cleaned),
                _ => Err(format!("{trimmed:?} has no host")),
            };
        }
    }
    Err(format!("{trimmed:?} is not an http, https or data URL"))
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>, with the
/// media URL rules from the guide (section 1, "Media URLs").
pub fn parse_image_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<ImageProps, ProtocolError> {
    let url = context
        .string(spec, "url")
        .ok_or_else(|| invalid(spec, "url", "is required".to_string()))?;
    let url = check_image_url(&url).map_err(|reason| invalid(spec, "url", reason))?;
    let fit = context.string(spec, "fit");
    let variant = context.string(spec, "variant");
    Ok(ImageProps {
        url,
        fit: choice(spec, "fit", fit, FIT, Fit::Fill)?,
        variant: choice(spec, "variant", variant, VARIANT, Variant::MediumFeature)?,
    })
}

/// The size each variant gets, from the guide's list of image variants.
fn sized(image: Img, variant: Variant) -> Img {
    match variant {
        Variant::Icon => image.w(px(24.)).h(px(24.)),
        Variant::Avatar => image.w(px(40.)).h(px(40.)).rounded_full(),
        Variant::SmallFeature => image.w(px(100.)).h(px(100.)),
        Variant::MediumFeature => image.w_full().max_w(px(300.)).h(px(200.)),
        Variant::LargeFeature => image.w_full().max_h(px(400.)),
        Variant::Header => image.w_full().h(px(200.)),
    }
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>. The
/// `description` (accessibility text) is not rendered, because `gpui::img` has no alt text.
pub fn render_image(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    match parse_image_props(spec, context) {
        Ok(props) => {
            let image = img(props.url).object_fit(props.fit.object_fit());
            sized(image, props.variant).into_any_element()
        }
        Err(error) => {
            context.report(error);
            placeholder("Image (not an allowed URL)", cx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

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

    #[test]
    fn image_urls_allow_http_https_and_data_only() {
        for url in [
            "https://a.test/x.png",
            "HTTP://a.test/x.png",
            "  https://a.test/x  ",
            "ht\ttps://a.test/x",
            "data:image/png;base64,AAAA",
        ] {
            assert!(check_image_url(url).is_ok(), "{url:?} should be allowed");
        }
        for url in [
            "",
            "   ",
            "https:a.test",
            "https://",
            "https:///x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "//a.test/x.png",
            "images/a.png",
            "/a.png",
        ] {
            assert!(check_image_url(url).is_err(), "{url:?} should be refused");
        }
    }

    #[test]
    fn image_props_need_an_allowed_url_and_read_fit_and_variant() {
        let (result, _) = parse_with(
            json!({"id": "i", "component": "Image", "url": "https://a.test/x.png"}),
            json!({}),
            parse_image_props,
        );
        assert_eq!(
            result,
            Ok(ImageProps {
                url: "https://a.test/x.png".to_string(),
                fit: Fit::Fill,
                variant: Variant::MediumFeature,
            })
        );

        let (result, _) = parse_with(
            json!({"id": "i", "component": "Image", "url": {"@path": "/u"}, "fit": "cover", "variant": "header"}),
            json!({"u": "https://a.test/h.png"}),
            parse_image_props,
        );
        assert_eq!(
            result,
            Ok(ImageProps {
                url: "https://a.test/h.png".to_string(),
                fit: Fit::Cover,
                variant: Variant::Header,
            })
        );

        for component in [
            json!({"id": "i", "component": "Image"}),
            json!({"id": "i", "component": "Image", "url": "file:///etc/passwd"}),
            json!({"id": "i", "component": "Image", "url": "https://a.test", "fit": "stretch"}),
            json!({"id": "i", "component": "Image", "url": "https://a.test", "variant": "huge"}),
        ] {
            let (result, _) = parse_with(component, json!({}), parse_image_props);
            assert_eq!(
                result.err().map(|error| error.code),
                Some(ErrorCode::ParseError)
            );
        }
    }

    #[test]
    fn every_fit_and_variant_maps_to_a_style() {
        assert!(matches!(Fit::Contain.object_fit(), ObjectFit::Contain));
        assert!(matches!(Fit::Cover.object_fit(), ObjectFit::Cover));
        assert!(matches!(Fit::Fill.object_fit(), ObjectFit::Fill));
        assert!(matches!(Fit::None.object_fit(), ObjectFit::None));
        assert!(matches!(Fit::ScaleDown.object_fit(), ObjectFit::ScaleDown));
        for variant in [
            Variant::Icon,
            Variant::Avatar,
            Variant::SmallFeature,
            Variant::MediumFeature,
            Variant::LargeFeature,
            Variant::Header,
        ] {
            sized(img("https://a.test/x.png"), variant);
        }
    }
}
