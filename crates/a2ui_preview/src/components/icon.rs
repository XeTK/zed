//! `Icon`. The name is looked up first in the catalog's camelCase names, then in a table
//! of Lucide names. A name in neither shows a circle, so an agent that uses an icon this
//! preview does not know still gets something visible.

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

/// The catalog's `Icon.name` enum (`/tmp/claude/a2spec/catalog.json`, `components.Icon`)
/// mapped to `IconName`, sorted by name for binary search. Catalog names with no close
/// `IconName` (`call`, `home`, `shoppingCart`, ...) are left out and fall back to the
/// Lucide table, then to a circle.
const CATALOG_ICONS: &[(&str, IconName)] = &[
    ("accountCircle", IconName::Person),
    ("add", IconName::Plus),
    ("arrowBack", IconName::ArrowLeft),
    ("arrowForward", IconName::ArrowRight),
    ("attachFile", IconName::Paperclip),
    ("check", IconName::Check),
    ("close", IconName::Close),
    ("delete", IconName::Trash),
    ("download", IconName::Download),
    ("edit", IconName::Pencil),
    ("error", IconName::XCircle),
    ("fastForward", IconName::FastForward),
    ("favorite", IconName::StarFilled),
    ("favoriteOff", IconName::Star),
    ("folder", IconName::Folder),
    ("help", IconName::CircleHelp),
    ("info", IconName::Info),
    ("lock", IconName::Lock),
    ("lockOpen", IconName::LockOff),
    ("mail", IconName::Envelope),
    ("menu", IconName::Menu),
    ("moreHoriz", IconName::Ellipsis),
    ("moreVert", IconName::Ellipsis),
    ("notifications", IconName::Bell),
    ("notificationsOff", IconName::BellOff),
    ("person", IconName::Person),
    ("photo", IconName::Image),
    ("play", IconName::PlayOutlined),
    ("refresh", IconName::RotateCw),
    ("search", IconName::MagnifyingGlass),
    ("send", IconName::Send),
    ("settings", IconName::Settings),
    ("share", IconName::Share),
    ("star", IconName::Star),
    ("stop", IconName::Stop),
    ("visibility", IconName::Eye),
    ("visibilityOff", IconName::EyeOff),
    ("volumeDown", IconName::AudioOn),
    ("volumeMute", IconName::AudioOff),
    ("volumeOff", IconName::AudioOff),
    ("volumeUp", IconName::AudioOn),
    ("warning", IconName::Warning),
];

/// The 40 most common Lucide names, sorted by name for binary search. Used when a name is
/// not in `CATALOG_ICONS`.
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

fn lookup(table: &[(&str, IconName)], name: &str) -> Option<IconName> {
    table
        .binary_search_by_key(&name, |(entry, _)| *entry)
        .ok()
        .and_then(|index| table.get(index))
        .map(|(_, icon)| *icon)
}

/// The catalog name first, then the Lucide name, so a name in both maps the same way.
pub fn icon_for_name(name: &str) -> Option<IconName> {
    lookup(CATALOG_ICONS, name).or_else(|| lookup(LUCIDE_ICONS, name))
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
    let icon = icon_for_name(&name).unwrap_or_else(|| {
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
    fn tables_are_sorted_unique_and_the_lucide_table_has_forty_names() {
        for table in [CATALOG_ICONS, LUCIDE_ICONS] {
            assert!(
                table
                    .windows(2)
                    .all(|pair| matches!(pair, [first, second] if first.0 < second.0)),
                "icon tables must be sorted by name with no duplicates"
            );
        }
        assert_eq!(LUCIDE_ICONS.len(), 40);
    }

    #[test]
    fn every_table_name_maps_to_its_icon() {
        for table in [CATALOG_ICONS, LUCIDE_ICONS] {
            for (name, icon) in table {
                assert_eq!(lookup(table, name), Some(*icon), "{name}");
            }
        }
        assert_eq!(icon_for_name("not-an-icon"), None);
        assert_eq!(icon_for_name("unicorn"), None);
    }

    #[test]
    fn catalog_names_win_and_lucide_names_are_the_fallback() {
        assert_eq!(icon_for_name("accountCircle"), Some(IconName::Person));
        assert_eq!(icon_for_name("volumeUp"), Some(IconName::AudioOn));
        assert_eq!(icon_for_name("arrow-left"), Some(IconName::ArrowLeft));
        assert_eq!(icon_for_name("call"), None);
    }

    #[test]
    fn icon_props_read_a_catalog_or_lucide_name_or_fall_back_to_a_circle() {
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
        assert_eq!(result.map(|props| props.icon), Ok(IconName::Person));
        let (result, _) = parse_with(
            json!({"id": "i", "component": "Icon", "name": "call"}),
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
