use gpui::{AnyElement, App, IntoElement, Window, div};
use serde_json::Value;
use ui::prelude::*;

use crate::catalog::Catalog;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::surface::{ROOT_COMPONENT_ID, Surface};

/// Everything a `RenderFn` needs: prop resolution, child rendering and error reporting.
pub struct RenderContext<'a> {
    surface: &'a Surface,
    catalog: &'a Catalog,
    ancestors: Vec<String>,
    errors: Vec<ProtocolError>,
}

impl<'a> RenderContext<'a> {
    pub fn new(surface: &'a Surface, catalog: &'a Catalog) -> Self {
        Self {
            surface,
            catalog,
            ancestors: Vec::new(),
            errors: Vec::new(),
        }
    }

    pub fn surface(&self) -> &'a Surface {
        self.surface
    }

    pub fn errors(&self) -> &[ProtocolError] {
        &self.errors
    }

    pub fn take_errors(&mut self) -> Vec<ProtocolError> {
        std::mem::take(&mut self.errors)
    }

    pub fn render_root(&mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        self.render_component(ROOT_COMPONENT_ID, window, cx)
    }

    /// A missing component is not an error: while an agent streams, children can
    /// arrive after their parent, so it renders a placeholder until it does.
    pub fn render_component(&mut self, id: &str, window: &mut Window, cx: &mut App) -> AnyElement {
        let surface = self.surface;
        if self.ancestors.iter().any(|ancestor| ancestor == id) {
            self.report(ProtocolError::new(
                ErrorCode::IntegrityError,
                format!("component {id:?} contains itself"),
            ));
            return placeholder(format!("Cycle at {id:?}"), cx);
        }
        let Some(spec) = surface.component(id) else {
            return placeholder(format!("Waiting for component {id:?}"), cx);
        };
        let Some(render) = self.catalog.get(&spec.component) else {
            self.report(ProtocolError::new(
                ErrorCode::UnknownComponent,
                format!("{} {id:?} is not supported yet", spec.component),
            ));
            return placeholder(format!("{} (not supported yet)", spec.component), cx);
        };
        self.ancestors.push(id.to_string());
        let element = render(spec, self, window, cx);
        self.ancestors.pop();
        element
    }

    /// Renders the single child whose ID is in `prop` (a `ComponentId`).
    pub fn child(
        &mut self,
        spec: &ComponentSpec,
        prop: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        match spec.prop(prop)? {
            Value::String(id) => Some(self.render_component(id, window, cx)),
            _ => {
                self.report_prop(spec, prop, ErrorCode::ParseError, "must be a component ID");
                None
            }
        }
    }

    /// Renders the children listed in `prop` (a `ChildList`).
    pub fn children(
        &mut self,
        spec: &ComponentSpec,
        prop: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        match spec.prop(prop) {
            None => Vec::new(),
            Some(Value::Array(ids)) => ids
                .iter()
                .filter_map(|id| match id {
                    Value::String(id) => Some(self.render_component(id, window, cx)),
                    _ => {
                        self.report_prop(
                            spec,
                            prop,
                            ErrorCode::ParseError,
                            "entries must be component IDs",
                        );
                        None
                    }
                })
                .collect(),
            Some(Value::Object(_)) => {
                self.report_prop(
                    spec,
                    prop,
                    ErrorCode::ExpressionError,
                    "list templates are not supported yet",
                );
                Vec::new()
            }
            Some(_) => {
                self.report_prop(
                    spec,
                    prop,
                    ErrorCode::ParseError,
                    "must be a list of component IDs",
                );
                Vec::new()
            }
        }
    }

    pub fn report(&mut self, error: ProtocolError) {
        self.errors.push(error.for_surface(self.surface.id.clone()));
    }

    pub fn report_prop(
        &mut self,
        spec: &ComponentSpec,
        prop: &str,
        code: ErrorCode,
        message: &str,
    ) {
        self.report(ProtocolError::new(
            code,
            format!("{} {:?}, prop `{prop}`: {message}", spec.component, spec.id),
        ));
    }
}

/// The dashed box shown in place of a component that can't be rendered.
pub fn placeholder(label: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .p_2()
        .rounded_sm()
        .border_1()
        .border_dashed()
        .border_color(cx.theme().colors().border)
        .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, point, px, size};
    use serde_json::json;

    fn spec(value: Value) -> ComponentSpec {
        ComponentSpec::from_value(value).expect("valid component")
    }

    fn surface_with(components: Vec<Value>) -> Surface {
        let mut surface = Surface::new("test");
        for component in components {
            surface.upsert_component(spec(component));
        }
        surface
    }

    fn render_container(
        spec: &ComponentSpec,
        context: &mut RenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut children = context.children(spec, "children", window, cx);
        children.extend(context.child(spec, "child", window, cx));
        div().children(children).into_any_element()
    }

    fn render_text(
        spec: &ComponentSpec,
        _: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let text = spec
            .prop("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        div().child(text).into_any_element()
    }

    fn test_catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog.register("Column", render_container);
        catalog.register("Text", render_text);
        catalog
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    fn render_errors(
        surface: &Surface,
        catalog: &Catalog,
        cx: &mut TestAppContext,
    ) -> Vec<ProtocolError> {
        let window = cx.add_empty_window();
        let mut errors = Vec::new();
        window.draw(
            point(px(0.), px(0.)),
            size(px(800.), px(600.)),
            |window, cx| {
                let mut context = RenderContext::new(surface, catalog);
                let element = context.render_root(window, cx);
                errors = context.take_errors();
                element
            },
        );
        errors
    }

    fn codes(errors: &[ProtocolError]) -> Vec<ErrorCode> {
        errors.iter().map(|error| error.code).collect()
    }

    #[gpui::test]
    fn scenario_a_known_component_tree_renders_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(vec![
            json!({"id": "root", "component": "Column", "children": ["a", "b"], "child": "c"}),
            json!({"id": "a", "component": "Text", "text": "one"}),
            json!({"id": "b", "component": "Text", "text": "two"}),
            json!({"id": "c", "component": "Text", "text": "three"}),
        ]);
        assert_eq!(render_errors(&surface, &test_catalog(), cx), Vec::new());
    }

    #[gpui::test]
    fn scenario_an_unknown_component_renders_a_placeholder(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(vec![
            json!({"id": "root", "component": "Column", "children": ["chart"]}),
            json!({"id": "chart", "component": "LineChart"}),
        ]);
        let errors = render_errors(&surface, &test_catalog(), cx);
        assert_eq!(codes(&errors), vec![ErrorCode::UnknownComponent]);
        assert_eq!(errors[0].surface_id.as_deref(), Some("test"));
    }

    #[gpui::test]
    fn scenario_a_child_that_has_not_arrived_yet_is_not_an_error(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(vec![
            json!({"id": "root", "component": "Column", "children": ["later"]}),
        ]);
        assert_eq!(render_errors(&surface, &test_catalog(), cx), Vec::new());
        assert_eq!(
            render_errors(&Surface::new("empty"), &test_catalog(), cx),
            Vec::new()
        );
    }

    #[gpui::test]
    fn scenario_a_component_that_contains_itself_is_reported(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(vec![
            json!({"id": "root", "component": "Column", "children": ["loop"]}),
            json!({"id": "loop", "component": "Column", "child": "root"}),
        ]);
        assert_eq!(
            codes(&render_errors(&surface, &test_catalog(), cx)),
            vec![ErrorCode::IntegrityError]
        );
    }

    #[gpui::test]
    fn invalid_child_props_are_reported(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(vec![
            json!({"id": "root", "component": "Column", "children": ["a", 5, "b"], "child": 1}),
            json!({"id": "a", "component": "Column", "children": {"componentId": "x", "path": "/rows"}}),
            json!({"id": "b", "component": "Column", "children": "nope"}),
        ]);
        assert_eq!(
            codes(&render_errors(&surface, &test_catalog(), cx)),
            vec![
                ErrorCode::ExpressionError,
                ErrorCode::ParseError,
                ErrorCode::ParseError,
                ErrorCode::ParseError,
            ]
        );
    }

    #[test]
    fn context_exposes_its_surface() {
        let surface = Surface::new("test");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        assert_eq!(context.surface().id, "test");
        assert!(context.errors().is_empty());
        context.report(ProtocolError::new(ErrorCode::ParseError, "x"));
        assert_eq!(context.errors().len(), 1);
        assert_eq!(context.take_errors().len(), 1);
        assert!(context.errors().is_empty());
    }
}
