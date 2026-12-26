use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Entity, IntoElement, Window, div};
use serde_json::{Map, Value};
use ui::prelude::*;

use crate::binding::{self, Scope};
use crate::catalog::Catalog;
use crate::error::{ErrorCode, ProtocolError};
use crate::form::Form;
use crate::protocol::ComponentSpec;
use crate::surface::{ROOT_COMPONENT_ID, Surface};

/// A click on a component's `action`. See decision 0009.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionEvent {
    pub surface_id: String,
    pub component_id: String,
    pub name: String,
    /// The action's `context`, with bindings resolved when the component rendered.
    pub context: Map<String, Value>,
}

/// Set only by code that generates the surface itself, never for files (decision 0009).
pub type ActionHandler = Rc<dyn Fn(&ActionEvent, &mut Window, &mut App)>;

/// Everything a `RenderFn` needs: prop resolution, child rendering and error reporting.
pub struct RenderContext<'a> {
    surface: &'a Surface,
    catalog: &'a Catalog,
    ancestors: Vec<String>,
    errors: Vec<ProtocolError>,
    /// The list item being rendered: its pointer (for example `/guests/0`) and index.
    item: Option<(String, usize)>,
    action_handler: Option<ActionHandler>,
    form: Option<Entity<Form>>,
}

impl<'a> RenderContext<'a> {
    pub fn new(surface: &'a Surface, catalog: &'a Catalog) -> Self {
        Self {
            surface,
            catalog,
            ancestors: Vec::new(),
            errors: Vec::new(),
            item: None,
            action_handler: None,
            form: None,
        }
    }

    pub fn with_action_handler(mut self, action_handler: Option<ActionHandler>) -> Self {
        self.action_handler = action_handler;
        self
    }

    pub(crate) fn with_form(mut self, form: Entity<Form>) -> Self {
        self.form = Some(form);
        self
    }

    pub(crate) fn form(&self) -> Option<Entity<Form>> {
        self.form.clone()
    }

    /// What an input is called in the answer, and the data model pointer it writes to: the
    /// bound path, or else the component ID (with the item index inside a list template).
    pub(crate) fn input_name(&self, spec: &ComponentSpec) -> (String, Option<String>) {
        let pointer = spec
            .prop("value")
            .and_then(|value| value.get("@path"))
            .and_then(Value::as_str)
            .and_then(|path| binding::pointer_for(path, &self.scope()).ok());
        let name = match (&pointer, &self.item) {
            (Some(pointer), _) => pointer.trim_start_matches('/').to_string(),
            (None, Some((_, index))) => format!("{}/{index}", spec.id),
            (None, None) => spec.id.clone(),
        };
        (name, pointer)
    }

    /// A click listener for `action` (an A2UI action object: `name` and an optional
    /// `context`), or `None` when the view has no action handler, so components stay inert
    /// and nothing is reported. Data-driven components pass the action of an item; `Button`
    /// passes its `action` prop.
    pub fn action_listener(
        &mut self,
        spec: &ComponentSpec,
        action: &Value,
    ) -> Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static> {
        let handler = self.action_handler.clone()?;
        let Some(Value::String(name)) = action.get("name") else {
            self.report_prop(spec, "action", ErrorCode::ParseError, "needs a `name`");
            return None;
        };
        let context = match action.get("context") {
            None => Map::new(),
            Some(raw) => match binding::resolve(raw, &self.scope()) {
                Ok(Value::Object(context)) => context,
                Ok(_) => {
                    self.report_prop(
                        spec,
                        "action",
                        ErrorCode::ParseError,
                        "`context` must be an object",
                    );
                    return None;
                }
                Err(error) => {
                    self.report_prop(spec, "action", error.code, &error.message);
                    return None;
                }
            },
        };
        let event = ActionEvent {
            surface_id: self.surface.id.clone(),
            component_id: spec.id.clone(),
            name: name.clone(),
            context,
        };
        Some(move |_: &ClickEvent, window: &mut Window, cx: &mut App| handler(&event, window, cx))
    }

    pub(crate) fn scope(&self) -> Scope<'a> {
        let surface: &'a Surface = self.surface;
        Scope {
            model: &surface.data_model,
            base_path: self.item.as_ref().map(|(pointer, _)| pointer.clone()),
            index: self.item.as_ref().map(|(_, index)| *index),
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
            if surface.unknown_components_reported {
                return self.render_unknown(spec, window, cx);
            }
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

    /// A warning naming the component, then whatever the component held. The surface's
    /// generator has reported the unknown component already.
    fn render_unknown(
        &mut self,
        spec: &ComponentSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.ancestors.push(spec.id.clone());
        let children = self.children(spec, "children", window, cx);
        self.ancestors.pop();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(placeholder_in(
                format!("Unknown component {}", spec.component),
                Color::Warning,
                cx,
            ))
            .when(!children.is_empty(), |element| {
                element.child(div().flex().flex_col().gap_3().pl_4().children(children))
            })
            .into_any_element()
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
            Some(Value::Object(template)) => self.render_template(spec, prop, template, window, cx),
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

    /// The resolved value of `prop`, or `None` if it is absent, `null`, unbound or invalid.
    pub fn value(&mut self, spec: &ComponentSpec, prop: &str) -> Option<Value> {
        let raw = spec.prop(prop)?;
        match binding::resolve(raw, &self.scope()) {
            Ok(Value::Null) => None,
            Ok(value) => Some(value),
            Err(error) => {
                self.report_prop(spec, prop, error.code, &error.message);
                None
            }
        }
    }

    /// The number in `prop`, without reporting anything. A container reads its children's
    /// `weight` this way, and each child reports its own bad values when it renders.
    pub fn peek_number(&self, spec: &ComponentSpec, prop: &str) -> Option<f64> {
        binding::resolve(spec.prop(prop)?, &self.scope())
            .ok()?
            .as_f64()
    }

    /// Renders `componentId` once per item of the array at `path`, in a scope where
    /// relative paths read that item. A missing array renders nothing.
    fn render_template(
        &mut self,
        spec: &ComponentSpec,
        prop: &str,
        template: &Map<String, Value>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let (Some(Value::String(component_id)), Some(Value::String(path))) =
            (template.get("componentId"), template.get("path"))
        else {
            self.report_prop(
                spec,
                prop,
                ErrorCode::ParseError,
                "a list template needs a `componentId` and a `path`",
            );
            return Vec::new();
        };
        let pointer = match binding::pointer_for(path, &self.scope()) {
            Ok(pointer) => pointer,
            Err(error) => {
                self.report_prop(spec, prop, error.code, &error.message);
                return Vec::new();
            }
        };
        let count = match self.surface.data_model.get(&pointer) {
            None | Some(Value::Null) => 0,
            Some(Value::Array(items)) => items.len(),
            Some(_) => {
                self.report_prop(spec, prop, ErrorCode::ExpressionError, "must be a list");
                return Vec::new();
            }
        };
        let mut elements = Vec::with_capacity(count);
        for index in 0..count {
            let item_pointer = format!("{}/{index}", pointer.trim_end_matches('/'));
            let outer_item = self.item.replace((item_pointer, index));
            elements.push(self.render_component(component_id, window, cx));
            self.item = outer_item;
        }
        elements
    }

    /// Numbers and booleans become text; `null` and missing values are `None`.
    pub fn string(&mut self, spec: &ComponentSpec, prop: &str) -> Option<String> {
        match self.value(spec, prop)? {
            Value::Null => None,
            Value::String(text) => Some(text),
            Value::Number(number) => Some(number.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            Value::Array(_) | Value::Object(_) => {
                self.report_prop(spec, prop, ErrorCode::ExpressionError, "must be text");
                None
            }
        }
    }

    pub fn number(&mut self, spec: &ComponentSpec, prop: &str) -> Option<f64> {
        match self.value(spec, prop)? {
            Value::Null => None,
            Value::Number(number) => number.as_f64(),
            _ => {
                self.report_prop(spec, prop, ErrorCode::ExpressionError, "must be a number");
                None
            }
        }
    }

    pub fn bool(&mut self, spec: &ComponentSpec, prop: &str) -> Option<bool> {
        match self.value(spec, prop)? {
            Value::Null => None,
            Value::Bool(flag) => Some(flag),
            _ => {
                self.report_prop(
                    spec,
                    prop,
                    ErrorCode::ExpressionError,
                    "must be true or false",
                );
                None
            }
        }
    }

    /// The resolved array in `prop`, for data-driven components such as charts and tables.
    pub fn list(&mut self, spec: &ComponentSpec, prop: &str) -> Option<Vec<Value>> {
        match self.value(spec, prop)? {
            Value::Null => None,
            Value::Array(items) => Some(items),
            _ => {
                self.report_prop(spec, prop, ErrorCode::ExpressionError, "must be a list");
                None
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
    placeholder_in(label, Color::Muted, cx)
}

fn placeholder_in(label: impl Into<SharedString>, color: Color, cx: &App) -> AnyElement {
    div()
        .p_2()
        .rounded_sm()
        .border_1()
        .border_dashed()
        .border_color(cx.theme().colors().border)
        .child(Label::new(label).size(LabelSize::Small).color(color))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, point, px, size};
    use serde_json::json;

    use crate::data_model::DataModel;
    use crate::protocol::{ServerMessage, parse_jsonl};

    fn spec(value: Value) -> ComponentSpec {
        ComponentSpec::from_value(value).expect("valid component")
    }

    fn surface_with(components: Vec<Value>, model: Value) -> Surface {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(model);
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
        context: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let text = context.string(spec, "text").unwrap_or_default();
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

    fn render_echo(
        spec: &ComponentSpec,
        context: &mut RenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let text = context.string(spec, "text").unwrap_or_default();
        context.report(ProtocolError::new(ErrorCode::ExpressionError, text));
        div().into_any_element()
    }

    fn echo_catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog.register("Column", render_container);
        catalog.register("Text", render_echo);
        catalog
    }

    /// Each item's text is reported as an error message, so the messages list what
    /// rendered, in order.
    fn rendered_texts(errors: &[ProtocolError]) -> Vec<&str> {
        errors.iter().map(|error| error.message.as_str()).collect()
    }

    #[gpui::test]
    fn scenario_a_known_component_tree_renders_without_errors(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": ["a", "b"], "child": "c"}),
                json!({"id": "a", "component": "Text", "text": {"@path": "/title"}}),
                json!({"id": "b", "component": "Text", "text": 4}),
                json!({"id": "c", "component": "Text", "text": true}),
            ],
            json!({"title": "Hello"}),
        );
        assert_eq!(render_errors(&surface, &test_catalog(), cx), Vec::new());
    }

    #[gpui::test]
    fn scenario_an_unknown_component_renders_a_placeholder(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": ["chart"]}),
                json!({"id": "chart", "component": "Mystery"}),
            ],
            json!({}),
        );
        let errors = render_errors(&surface, &test_catalog(), cx);
        assert_eq!(codes(&errors), vec![ErrorCode::UnknownComponent]);
        assert_eq!(errors[0].surface_id.as_deref(), Some("test"));
    }

    #[gpui::test]
    fn scenario_an_unknown_component_in_an_oui_report_renders_a_warning_and_its_children(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let mut surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": ["a", "m", "c"]}),
                json!({"id": "a", "component": "Text", "text": "before"}),
                json!({"id": "m", "component": "Mystery", "children": ["b", "inner"]}),
                json!({"id": "b", "component": "Text", "text": "held"}),
                json!({"id": "inner", "component": "Other", "children": ["d"]}),
                json!({"id": "d", "component": "Text", "text": "deep"}),
                json!({"id": "c", "component": "Text", "text": "after"}),
            ],
            json!({}),
        );
        surface.unknown_components_reported = true;
        let errors = render_errors(&surface, &echo_catalog(), cx);
        assert_eq!(
            rendered_texts(&errors),
            ["before", "held", "deep", "after"],
            "nothing is reported twice, and every text renders"
        );
        assert!(
            errors
                .iter()
                .all(|error| error.code != ErrorCode::UnknownComponent)
        );

        surface.unknown_components_reported = false;
        let errors = render_errors(&surface, &echo_catalog(), cx);
        assert_eq!(
            errors
                .iter()
                .filter(|error| error.code == ErrorCode::UnknownComponent)
                .count(),
            1,
            "an A2UI surface still reports it, and stops at it"
        );
    }

    #[gpui::test]
    fn scenario_a_child_that_has_not_arrived_yet_is_not_an_error(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![json!({"id": "root", "component": "Column", "children": ["later"]})],
            json!({}),
        );
        assert_eq!(render_errors(&surface, &test_catalog(), cx), Vec::new());
        assert_eq!(
            render_errors(&Surface::new("empty"), &test_catalog(), cx),
            Vec::new()
        );
    }

    #[gpui::test]
    fn scenario_a_component_that_contains_itself_is_reported(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": ["loop"]}),
                json!({"id": "loop", "component": "Column", "child": "root"}),
            ],
            json!({}),
        );
        assert_eq!(
            codes(&render_errors(&surface, &test_catalog(), cx)),
            vec![ErrorCode::IntegrityError]
        );
    }

    #[gpui::test]
    fn scenario_a_list_template_renders_one_child_per_item(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": {"path": "/guests", "componentId": "row"}}),
                json!({"id": "row", "component": "Text", "text": {"@path": "name"}}),
            ],
            json!({"guests": [{"name": "Ada"}, {"name": "Grace"}]}),
        );
        let errors = render_errors(&surface, &echo_catalog(), cx);
        assert_eq!(rendered_texts(&errors), vec!["Ada", "Grace"]);
    }

    #[gpui::test]
    fn scenario_a_missing_list_renders_nothing(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": {"path": "/later", "componentId": "row"}}),
                json!({"id": "row", "component": "Text", "text": {"@path": "name"}}),
            ],
            json!({}),
        );
        assert_eq!(render_errors(&surface, &echo_catalog(), cx), Vec::new());
    }

    #[gpui::test]
    fn invalid_props_are_reported(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(
            vec![
                json!({"id": "root", "component": "Column", "children": ["a", 5, "b", "c", "d", "e"], "child": 1}),
                json!({"id": "a", "component": "Column", "children": {"componentId": "x", "path": "/rows"}}),
                json!({"id": "b", "component": "Column", "children": "nope"}),
                json!({"id": "c", "component": "Text", "text": [1]}),
                json!({"id": "d", "component": "Text", "text": {"@call": "f"}}),
                json!({"id": "e", "component": "Text", "text": null}),
            ],
            json!({}),
        );
        assert_eq!(
            codes(&render_errors(&surface, &test_catalog(), cx)),
            vec![
                ErrorCode::ParseError,
                ErrorCode::ParseError,
                ErrorCode::ExpressionError,
                ErrorCode::ExpressionError,
                ErrorCode::ParseError,
            ]
        );
    }

    #[gpui::test]
    fn typed_value_helpers(cx: &mut TestAppContext) {
        init(cx);
        let surface = surface_with(Vec::new(), json!({"n": 2.5, "flag": true, "rows": [1, 2]}));
        let catalog = Catalog::new();
        let component = spec(json!({
            "id": "x", "component": "Stat",
            "n": {"@path": "/n"}, "flag": {"@path": "/flag"}, "rows": {"@path": "/rows"},
            "nothing": null, "text": "t", "missing_path": {"@path": "/nope"}
        }));
        let mut context = RenderContext::new(&surface, &catalog);
        assert_eq!(context.surface().id, "test");
        assert_eq!(context.number(&component, "n"), Some(2.5));
        assert_eq!(context.bool(&component, "flag"), Some(true));
        assert_eq!(
            context.list(&component, "rows"),
            Some(vec![json!(1), json!(2)])
        );
        assert_eq!(context.number(&component, "nothing"), None);
        assert_eq!(context.bool(&component, "nothing"), None);
        assert_eq!(context.list(&component, "nothing"), None);
        assert_eq!(context.string(&component, "missing_path"), None);
        assert_eq!(context.string(&component, "absent"), None);
        assert!(context.errors().is_empty());

        assert_eq!(context.number(&component, "text"), None);
        assert_eq!(context.bool(&component, "text"), None);
        assert_eq!(context.list(&component, "text"), None);
        assert_eq!(context.errors().len(), 3);
        assert!(
            context
                .errors()
                .iter()
                .all(|error| error.code == ErrorCode::ExpressionError)
        );
        assert_eq!(context.take_errors().len(), 3);
        assert!(context.errors().is_empty());
    }

    #[gpui::test]
    fn scenario_the_flake_report_fixture_renders(cx: &mut TestAppContext) {
        init(cx);
        let text = include_str!("../fixtures/flake-report.a2ui.jsonl");
        let mut surface = Surface::new("ci-flake-report");
        for (line, envelope) in parse_jsonl(text) {
            let envelope = envelope.unwrap_or_else(|error| panic!("line {line}: {error}"));
            match envelope.message {
                ServerMessage::CreateSurface(create) => surface.catalog_id = create.catalog_id,
                ServerMessage::UpdateDataModel(update) => {
                    surface
                        .data_model
                        .set(
                            update.path.as_deref().unwrap_or("/"),
                            update.value.unwrap_or(Value::Null),
                        )
                        .expect("valid data model update");
                }
                ServerMessage::UpdateComponents(update) => {
                    for component in update.components {
                        surface.upsert_component(component);
                    }
                }
                ServerMessage::DeleteSurface(_) => panic!("fixture has no deleteSurface"),
            }
        }
        assert!(surface.has_root());
        let errors = render_errors(&surface, &test_catalog(), cx);
        assert!(!errors.is_empty());
        assert!(
            errors
                .iter()
                .all(|error| error.code == ErrorCode::UnknownComponent),
            "{errors:?}"
        );
    }
}

/// Test support. Components render inside a window view, as the preview pane renders them: a
/// bare window draw has no view, and some elements (scroll containers, keyed state) need one.
#[cfg(test)]
pub(crate) mod test_view {
    use gpui::prelude::FluentBuilder;
    use gpui::{
        Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
        VisualTestContext, Window, div, px,
    };

    use super::{ActionHandler, RenderContext};
    use crate::catalog::Catalog;
    use crate::error::ProtocolError;
    use crate::surface::Surface;

    pub struct TestView {
        pub surface: Surface,
        pub catalog: Catalog,
        pub roots: Vec<String>,
        pub errors: Vec<ProtocolError>,
        pub rendered: bool,
        pub width: Option<f32>,
        pub action_handler: Option<ActionHandler>,
    }

    impl Render for TestView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mut context = RenderContext::new(&self.surface, &self.catalog)
                .with_action_handler(self.action_handler.clone());
            let mut children = Vec::new();
            for root in &self.roots {
                children.push(context.render_component(root, window, cx));
            }
            self.errors = context.take_errors();
            self.rendered = true;
            div()
                .when_some(self.width, |element, width| element.w(px(width)))
                .children(children)
        }
    }

    /// Renders each of `roots` in a window view and returns the errors the renderers reported.
    pub fn render_in_view(
        cx: &mut TestAppContext,
        surface: Surface,
        catalog: Catalog,
        roots: &[&str],
    ) -> Vec<ProtocolError> {
        let roots = roots.iter().map(|root| root.to_string()).collect();
        let (view, cx): (Entity<TestView>, _) = cx.add_window_view(|_, _| TestView {
            surface,
            catalog,
            roots,
            errors: Vec::new(),
            rendered: false,
            width: None,
            action_handler: None,
        });
        cx.run_until_parked();
        view.update(cx, |view, _| {
            assert!(view.rendered, "the test view was not rendered");
            std::mem::take(&mut view.errors)
        })
    }

    /// Renders `root` in a window view `width` pixels wide, so a test can read the bounds of
    /// elements that set a `debug_selector`.
    pub fn render_at_width<'a>(
        cx: &'a mut TestAppContext,
        surface: Surface,
        catalog: Catalog,
        root: &str,
        width: f32,
    ) -> &'a mut VisualTestContext {
        let roots = vec![root.to_string()];
        let (_, cx) = cx.add_window_view(|_, _| TestView {
            surface,
            catalog,
            roots,
            errors: Vec::new(),
            rendered: false,
            width: Some(width),
            action_handler: None,
        });
        cx.run_until_parked();
        cx
    }
}
