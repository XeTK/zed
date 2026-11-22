//! `Icon`. The name is looked up in a table of Lucide names. A name that is not in the
//! table shows a circle, so an agent that uses an icon this preview does not know still
//! gets something visible.

use gpui::{AnyElement, App, IntoElement, Window};
use ui::{Icon, IconName};

use super::layout::invalid;
use crate::catalog::Catalog;
use crate::error::ProtocolError;
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

pub fn register(catalog: &mut Catalog) {
    catalog.register("Icon", render_icon);
}

/// The 40 most common Lucide names, sorted by name so that `lucide_icon` can binary search.
const LUCIDE_ICONS: &[(&str, IconName)] = &[
    ("alert-triangle", IconName::Warning),
    ("archive", IconName::Archive),
    ("arrow-down", IconName::ArrowDown),
    ("arrow-left", IconName::ArrowLeft),
    ("arrow-right", IconName::ArrowRight),
    ("arrow-up", IconName::ArrowUp),
    ("at-sign", IconName::AtSign),
    ("bell", IconName::Bell),
    ("bookmark", IconName::Bookmark),
    ("bug", IconName::Debug),
    ("check", IconName::Check),
    ("chevron-down", IconName::ChevronDown),
    ("chevron-left", IconName::ChevronLeft),
    ("chevron-right", IconName::ChevronRight),
    ("chevron-up", IconName::ChevronUp),
    ("circle", IconName::Circle),
    ("circle-help", IconName::CircleHelp),
    ("clock", IconName::Clock),
    ("code", IconName::Code),
    ("copy", IconName::Copy),
    ("download", IconName::Download),
    ("ellipsis", IconName::Ellipsis),
    ("eye", IconName::Eye),
    ("eye-off", IconName::EyeOff),
    ("file", IconName::File),
    ("file-code", IconName::FileCode),
    ("filter", IconName::Filter),
    ("folder", IconName::Folder),
    ("folder-open", IconName::FolderOpen),
    ("git-branch", IconName::GitBranch),
    ("github", IconName::Github),
    ("image", IconName::Image),
    ("info", IconName::Info),
    ("link", IconName::Link),
    ("lock", IconName::Lock),
    ("mail", IconName::Envelope),
    ("menu", IconName::Menu),
    ("pencil", IconName::Pencil),
    ("plus", IconName::Plus),
    ("search", IconName::MagnifyingGlass),
];

pub fn lucide_icon(name: &str) -> Option<IconName> {
    LUCIDE_ICONS
        .binary_search_by_key(&name, |(entry, _)| *entry)
        .ok()
        .and_then(|index| LUCIDE_ICONS.get(index))
        .map(|(_, icon)| *icon)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconProps {
    pub icon: IconName,
}

impl Default for IconProps {
    fn default() -> Self {
        Self {
            icon: IconName::Circle,
        }
    }
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>. The catalog's
/// own `name` values are camelCase (`accountCircle`), which are not in the table, so they
/// show a circle until the table covers them.
pub fn parse_icon_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<IconProps, ProtocolError> {
    let name = context
        .string(spec, "name")
        .ok_or_else(|| invalid(spec, "name", "is required".to_string()))?;
    let icon = lucide_icon(&name).unwrap_or_else(|| {
        log::debug!("a2ui: no icon for {name:?}, showing a circle");
        IconName::Circle
    });
    Ok(IconProps { icon })
}

/// <https://github.com/google/A2UI/blob/main/catalogs/basic/v1/catalog.json>
pub fn render_icon(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    _: &mut App,
) -> AnyElement {
    let props = parse_icon_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        IconProps::default()
    });
    Icon::new(props.icon).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    use crate::data_model::DataModel;
    use crate::error::ErrorCode;
    use crate::surface::Surface;

    fn parse_with(component: Value, model: Value) -> (Result<IconProps, ProtocolError>, usize) {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(model);
        let spec = ComponentSpec::from_value(component).expect("valid component");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_icon_props(&spec, &mut context);
        (result, context.take_errors().len())
    }

    #[test]
    fn lucide_table_is_sorted_unique_and_has_forty_names() {
        assert_eq!(LUCIDE_ICONS.len(), 40);
        assert!(
            LUCIDE_ICONS
                .windows(2)
                .all(|pair| matches!(pair, [first, second] if first.0 < second.0)),
            "LUCIDE_ICONS must be sorted by name with no duplicates"
        );
    }

    #[test]
    fn every_table_name_maps_to_its_icon() {
        for (name, icon) in LUCIDE_ICONS {
            assert_eq!(lucide_icon(name), Some(*icon), "{name}");
        }
        assert_eq!(lucide_icon("not-an-icon"), None);
        assert_eq!(lucide_icon("accountCircle"), None);
    }

    #[test]
    fn icon_props_read_a_lucide_name_or_fall_back_to_a_circle() {
        let (result, errors) = parse_with(
            json!({"id": "i", "component": "Icon", "name": "search"}),
            json!({}),
        );
        assert_eq!(
            result.map(|props| props.icon),
            Ok(IconName::MagnifyingGlass)
        );
        assert_eq!(errors, 0);

        let (result, _) = parse_with(
            json!({"id": "i", "component": "Icon", "name": {"@path": "/n"}}),
            json!({"n": "bell"}),
        );
        assert_eq!(result.map(|props| props.icon), Ok(IconName::Bell));

        let (result, _) = parse_with(
            json!({"id": "i", "component": "Icon", "name": "accountCircle"}),
            json!({}),
        );
        assert_eq!(result.map(|props| props.icon), Ok(IconName::Circle));

        let (result, _) = parse_with(json!({"id": "i", "component": "Icon"}), json!({}));
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::ParseError)
        );
    }

    #[test]
    fn scenario_an_unknown_icon_name_renders_the_circle_icon() {
        let (result, _) = parse_with(
            json!({"id": "i", "component": "Icon", "name": "unicorn"}),
            json!({}),
        );
        assert_eq!(result.map(|props| props.icon), Ok(IconName::Circle));
        assert_eq!(IconProps::default().icon, IconName::Circle);
    }
}
