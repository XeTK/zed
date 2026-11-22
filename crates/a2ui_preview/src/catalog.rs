use std::collections::HashMap;

use gpui::{AnyElement, App, Window};

use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

/// Renders one component. Implementations read props through `RenderContext` so that
/// bindings and errors are handled in one place, and render children with
/// `RenderContext::child` / `RenderContext::children`.
pub type RenderFn = fn(&ComponentSpec, &mut RenderContext, &mut Window, &mut App) -> AnyElement;

#[derive(Default)]
pub struct Catalog {
    renderers: HashMap<&'static str, RenderFn>,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// The catalog the preview pane uses: every component registered in `components.rs`.
    pub fn with_all_components() -> Self {
        let mut catalog = Self::new();
        crate::components::register_all(&mut catalog);
        catalog
    }

    pub fn register(&mut self, name: &'static str, render: RenderFn) {
        if self.renderers.insert(name, render).is_some() {
            log::warn!("a2ui: component {name} registered twice, keeping the last one");
        }
    }

    pub fn get(&self, name: &str) -> Option<RenderFn> {
        self.renderers.get(name).copied()
    }

    pub fn names(&self) -> Vec<&'static str> {
        let mut names: Vec<_> = self.renderers.keys().copied().collect();
        names.sort_unstable();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{IntoElement, div};

    fn render_nothing(
        _: &ComponentSpec,
        _: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        div().into_any_element()
    }

    #[test]
    fn register_get_and_list_names() {
        let mut catalog = Catalog::new();
        assert!(catalog.get("Text").is_none());
        catalog.register("Text", render_nothing);
        catalog.register("Column", render_nothing);
        catalog.register("Text", render_nothing);
        assert!(catalog.get("Text").is_some());
        assert_eq!(catalog.names(), vec!["Column", "Text"]);
    }

    #[test]
    fn with_all_components_matches_register_all() {
        let mut expected = Catalog::new();
        crate::components::register_all(&mut expected);
        assert_eq!(Catalog::with_all_components().names(), expected.names());
    }
}
