use std::collections::HashMap;

use serde_json::Value;
use util::ResultExt as _;

use crate::data_model::DataModel;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::{
    ComponentSpec, CreateSurface, DeleteSurface, Envelope, PROTOCOL_VERSION, ServerMessage,
    UpdateComponents, UpdateDataModel, parse_jsonl,
};

pub const ROOT_COMPONENT_ID: &str = "root";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    pub id: String,
    pub catalog_id: Option<String>,
    pub components: HashMap<String, ComponentSpec>,
    pub data_model: DataModel,
    /// Set by a generator that has already reported every unknown component, so rendering one
    /// shows a warning in its place without reporting it a second time.
    pub unknown_components_reported: bool,
}

impl Surface {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    pub fn component(&self, id: &str) -> Option<&ComponentSpec> {
        self.components.get(id)
    }

    pub fn has_root(&self) -> bool {
        self.components.contains_key(ROOT_COMPONENT_ID)
    }

    /// Replaces any component with the same ID completely; A2UI never merges props.
    pub fn upsert_component(&mut self, component: ComponentSpec) {
        self.components.insert(component.id.clone(), component);
    }
}

/// Surfaces in creation order. A message that fails changes nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceStore {
    surfaces: Vec<Surface>,
}

impl From<Surface> for SurfaceStore {
    fn from(surface: Surface) -> Self {
        Self {
            surfaces: vec![surface],
        }
    }
}

impl SurfaceStore {
    pub fn apply(&mut self, envelope: Envelope) -> Result<(), ProtocolError> {
        let surface_id = envelope.message.surface_id().to_string();
        if envelope.version != PROTOCOL_VERSION {
            return Err(ProtocolError::new(
                ErrorCode::UnsupportedVersion,
                format!(
                    "version {:?} is not supported, expected {PROTOCOL_VERSION:?}",
                    envelope.version
                ),
            )
            .for_surface(surface_id));
        }
        let result = match envelope.message {
            ServerMessage::CreateSurface(create) => self.create_surface(create),
            ServerMessage::UpdateComponents(update) => self.update_components(update),
            ServerMessage::UpdateDataModel(update) => self.update_data_model(update),
            ServerMessage::DeleteSurface(delete) => self.delete_surface(delete),
        };
        result.map_err(|error| error.for_surface(surface_id))
    }

    /// Keeps going after a failed line, so one bad line does not hide the rest of the file.
    pub fn apply_jsonl(&mut self, text: &str) -> Vec<ProtocolError> {
        parse_jsonl(text)
            .into_iter()
            .filter_map(|(line_number, parsed)| {
                parsed
                    .and_then(|envelope| self.apply(envelope))
                    .err()
                    .map(|error| error.at_line(line_number))
            })
            .collect()
    }

    pub fn surfaces(&self) -> impl Iterator<Item = &Surface> {
        self.surfaces.iter()
    }

    pub fn surface(&self, id: &str) -> Option<&Surface> {
        self.surfaces.iter().find(|surface| surface.id == id)
    }

    /// Sets a value the person entered. A path the data model cannot hold is left alone.
    pub(crate) fn set_data(&mut self, surface_id: &str, pointer: &str, value: Value) {
        if let Some(surface) = self
            .surfaces
            .iter_mut()
            .find(|surface| surface.id == surface_id)
        {
            surface.data_model.set(pointer, value).log_err();
        }
    }

    pub fn has_root(&self, id: &str) -> bool {
        self.surface(id).is_some_and(Surface::has_root)
    }

    fn create_surface(&mut self, create: CreateSurface) -> Result<(), ProtocolError> {
        if self.surface(&create.surface_id).is_some() {
            return Err(ProtocolError::new(
                ErrorCode::IntegrityError,
                format!("surface {:?} already exists", create.surface_id),
            ));
        }
        let mut surface = Surface::new(create.surface_id);
        surface.catalog_id = create.catalog_id;
        // The data model goes in first so the components are never seen without it.
        if let Some(data_model) = create.data_model {
            surface.data_model.replace(data_model);
        }
        for component in create.components {
            surface.upsert_component(component);
        }
        self.surfaces.push(surface);
        Ok(())
    }

    fn update_components(&mut self, update: UpdateComponents) -> Result<(), ProtocolError> {
        let surface = self.surface_mut(&update.surface_id)?;
        for component in update.components {
            surface.upsert_component(component);
        }
        Ok(())
    }

    fn update_data_model(&mut self, update: UpdateDataModel) -> Result<(), ProtocolError> {
        let surface = self.surface_mut(&update.surface_id)?;
        let pointer = update.path.as_deref().unwrap_or("/");
        surface
            .data_model
            .set(pointer, update.value.unwrap_or(Value::Null))
    }

    fn delete_surface(&mut self, delete: DeleteSurface) -> Result<(), ProtocolError> {
        if self.surface(&delete.surface_id).is_none() {
            return Err(missing_surface(&delete.surface_id));
        }
        self.surfaces
            .retain(|surface| surface.id != delete.surface_id);
        Ok(())
    }

    fn surface_mut(&mut self, surface_id: &str) -> Result<&mut Surface, ProtocolError> {
        self.surfaces
            .iter_mut()
            .find(|surface| surface.id == surface_id)
            .ok_or_else(|| missing_surface(surface_id))
    }
}

fn missing_surface(surface_id: &str) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::IntegrityError,
        format!("surface {surface_id:?} does not exist"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_envelope;
    use serde_json::{Map, json};

    fn apply_json(store: &mut SurfaceStore, value: Value) -> Result<(), ProtocolError> {
        store.apply(parse_envelope(&value.to_string()).expect("test message is valid"))
    }

    fn spec(id: &str, component: &str, props: serde_json::Value) -> ComponentSpec {
        let serde_json::Value::Object(props) = props else {
            panic!("props must be an object");
        };
        ComponentSpec {
            id: id.into(),
            component: component.into(),
            props,
        }
    }

    #[test]
    fn upsert_replaces_without_merging() {
        let mut surface = Surface::new("s");
        assert!(!surface.has_root());
        surface.upsert_component(spec("root", "Text", json!({"text": "a", "size": 2})));
        surface.upsert_component(spec("root", "Text", json!({"text": "b"})));
        assert!(surface.has_root());
        let root = surface.component("root").expect("root exists");
        assert_eq!(root.prop("text"), Some(&json!("b")));
        assert_eq!(root.prop("size"), None);
        assert_eq!(surface.component("missing"), None);
        assert_eq!(surface.id, "s");
        assert_eq!(Surface::new("t").components, HashMap::new());
        assert_eq!(spec("x", "Y", json!({})).props, Map::new());
    }

    #[test]
    fn scenario_creating_a_surface_applies_its_data_model_before_its_components() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {
                "surfaceId": "s",
                "catalogId": "cat",
                "dataModel": {"title": "Hi"},
                "components": [{"id": "root", "component": "Text", "text": {"path": "/title"}}]
            }}),
        )
        .expect("create");
        let surface = store.surface("s").expect("surface was created");
        assert_eq!(surface.data_model.value(), &json!({"title": "Hi"}));
        assert_eq!(surface.catalog_id.as_deref(), Some("cat"));
        assert!(store.has_root("s"));
    }

    #[test]
    fn scenario_creating_a_surface_that_already_exists_is_an_integrity_error() {
        let mut store = SurfaceStore::default();
        let create = json!({"version": "1.0", "createSurface": {"surfaceId": "s"}});
        apply_json(&mut store, create.clone()).expect("first create");
        let error = apply_json(&mut store, create).expect_err("duplicate create");
        assert_eq!(error.code, ErrorCode::IntegrityError);
        assert_eq!(error.surface_id.as_deref(), Some("s"));
        assert_eq!(store.surfaces().count(), 1);
    }

    #[test]
    fn scenario_a_surface_can_be_created_again_after_it_is_deleted() {
        let mut store = SurfaceStore::default();
        let create = json!({"version": "1.0", "createSurface": {"surfaceId": "s"}});
        apply_json(&mut store, create.clone()).expect("create");
        apply_json(
            &mut store,
            json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}}),
        )
        .expect("delete");
        apply_json(&mut store, create).expect("create again");
        assert_eq!(store.surfaces().count(), 1);
    }

    #[test]
    fn scenario_an_updated_component_replaces_the_old_one_completely() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s",
                "components": [{"id": "root", "component": "Text", "text": "a", "size": 2}]}}),
        )
        .expect("create");
        apply_json(
            &mut store,
            json!({"version": "1.0", "updateComponents": {"surfaceId": "s",
                "components": [{"id": "root", "component": "Text", "text": "b"}]}}),
        )
        .expect("update");
        let root = store
            .surface("s")
            .and_then(|surface| surface.component("root"))
            .expect("root exists");
        assert_eq!(root.prop("text"), Some(&json!("b")));
        assert_eq!(root.prop("size"), None);
    }

    #[test]
    fn scenario_an_update_before_its_create_is_rejected() {
        let mut store = SurfaceStore::default();
        let error = apply_json(
            &mut store,
            json!({"version": "1.0", "updateComponents": {"surfaceId": "s",
                "components": [{"id": "root", "component": "Text"}]}}),
        )
        .expect_err("update before create");
        assert_eq!(error.code, ErrorCode::IntegrityError);
        assert_eq!(error.surface_id.as_deref(), Some("s"));
        assert!(store.surface("s").is_none());

        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}),
        )
        .expect("create");
        assert!(!store.has_root("s"));
    }

    #[test]
    fn scenario_each_line_is_applied_and_errors_keep_their_line_numbers() {
        let text = concat!(
            "{\"version\": \"1.0\", \"createSurface\": {\"surfaceId\": \"s\"}}\n",
            "\n",
            "not json\n",
            "{\"version\": \"1.0\", \"deleteSurface\": {\"surfaceId\": \"gone\"}}\n",
            "{\"version\": \"1.0\", \"updateComponents\": {\"surfaceId\": \"s\", \"components\": [{\"id\": \"root\", \"component\": \"Text\"}]}}\n",
        );
        let mut store = SurfaceStore::default();
        let errors = store.apply_jsonl(text);
        let lines: Vec<Option<usize>> = errors.iter().map(|error| error.line).collect();
        assert_eq!(lines, [Some(3), Some(4)]);
        assert!(store.has_root("s"));
    }

    #[test]
    fn scenario_the_error_fixture_reports_exactly_its_expected_errors() {
        let mut store = SurfaceStore::default();
        let errors = store.apply_jsonl(include_str!("../fixtures/errors.a2ui.jsonl"));
        let reported: Vec<(Option<usize>, ErrorCode)> = errors
            .iter()
            .map(|error| (error.line, error.code))
            .collect();
        assert_eq!(
            reported,
            [
                (Some(2), ErrorCode::ParseError),
                (Some(3), ErrorCode::UnsupportedVersion),
                (Some(4), ErrorCode::IntegrityError),
                (Some(5), ErrorCode::IntegrityError),
                (Some(7), ErrorCode::UnsupportedMessage),
                (Some(8), ErrorCode::IntegrityError),
            ]
        );
        assert!(store.surface("broken").is_some());
    }

    #[test]
    fn scenario_a_data_model_update_for_a_missing_surface_is_an_integrity_error() {
        let mut store = SurfaceStore::default();
        let error = apply_json(
            &mut store,
            json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "value": 1}}),
        )
        .expect_err("missing surface");
        assert_eq!(error.code, ErrorCode::IntegrityError);
        assert!(store.surface("s").is_none());
    }

    #[test]
    fn scenario_a_data_model_update_without_a_path_replaces_the_whole_model() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "dataModel": {"a": 1}}}),
        )
        .expect("create");
        apply_json(
            &mut store,
            json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "value": {"b": 2}}}),
        )
        .expect("update");
        let surface = store.surface("s").expect("surface exists");
        assert_eq!(surface.data_model.value(), &json!({"b": 2}));
    }

    #[test]
    fn scenario_a_data_model_update_sets_the_value_at_its_path() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "dataModel": {"a": {"b": 1}}}}),
        )
        .expect("create");
        apply_json(
            &mut store,
            json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "/a/c", "value": 3}}),
        )
        .expect("update");
        let surface = store.surface("s").expect("surface exists");
        assert_eq!(surface.data_model.value(), &json!({"a": {"b": 1, "c": 3}}));
    }

    #[test]
    fn absent_value_removes_the_key_at_path() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "dataModel": {"a": 1, "b": 2}}}),
        )
        .expect("create");
        apply_json(
            &mut store,
            json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "/a"}}),
        )
        .expect("update");
        let surface = store.surface("s").expect("surface exists");
        assert_eq!(surface.data_model.value(), &json!({"b": 2}));
    }

    #[test]
    fn invalid_data_model_path_is_an_expression_error() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "dataModel": {"a": 1}}}),
        )
        .expect("create");
        let error = apply_json(
            &mut store,
            json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "a/b", "value": 2}}),
        )
        .expect_err("relative pointer");
        assert_eq!(error.code, ErrorCode::ExpressionError);
        assert_eq!(error.surface_id.as_deref(), Some("s"));
        let surface = store.surface("s").expect("surface exists");
        assert_eq!(surface.data_model.value(), &json!({"a": 1}));
    }

    #[test]
    fn scenario_deleting_a_surface_removes_it() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}),
        )
        .expect("create");
        apply_json(
            &mut store,
            json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}}),
        )
        .expect("delete");
        assert!(store.surface("s").is_none());
        assert_eq!(store.surfaces().count(), 0);
    }

    #[test]
    fn scenario_deleting_a_surface_that_does_not_exist_is_an_integrity_error() {
        let mut store = SurfaceStore::default();
        let error = apply_json(
            &mut store,
            json!({"version": "1.0", "deleteSurface": {"surfaceId": "never"}}),
        )
        .expect_err("missing surface");
        assert_eq!(error.code, ErrorCode::IntegrityError);
        assert_eq!(error.surface_id.as_deref(), Some("never"));
    }

    #[test]
    fn scenario_a_later_update_wins_over_an_earlier_one() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}),
        )
        .expect("create");
        for text in ["a", "b"] {
            apply_json(
                &mut store,
                json!({"version": "1.0", "updateComponents": {"surfaceId": "s",
                    "components": [{"id": "root", "component": "Text", "text": text}]}}),
            )
            .expect("update");
        }
        let root = store
            .surface("s")
            .and_then(|surface| surface.component("root"))
            .expect("root exists");
        assert_eq!(root.prop("text"), Some(&json!("b")));
    }

    #[test]
    fn scenario_a_message_with_an_unsupported_version_is_not_applied() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}),
        )
        .expect("create");
        let envelope = Envelope {
            version: "0.9".into(),
            message: ServerMessage::DeleteSurface(DeleteSurface {
                surface_id: "s".into(),
            }),
        };
        let error = store.apply(envelope).expect_err("unsupported version");
        assert_eq!(error.code, ErrorCode::UnsupportedVersion);
        assert_eq!(error.surface_id.as_deref(), Some("s"));
        assert!(store.surface("s").is_some());
    }

    #[test]
    fn surfaces_are_listed_in_creation_order() {
        let mut store = SurfaceStore::default();
        for id in ["b", "a", "c"] {
            apply_json(
                &mut store,
                json!({"version": "1.0", "createSurface": {"surfaceId": id}}),
            )
            .expect("create");
        }
        apply_json(
            &mut store,
            json!({"version": "1.0", "deleteSurface": {"surfaceId": "a"}}),
        )
        .expect("delete");
        let ids: Vec<&str> = store
            .surfaces()
            .map(|surface| surface.id.as_str())
            .collect();
        assert_eq!(ids, ["b", "c"]);
    }

    #[test]
    fn has_root_is_false_for_missing_surfaces_and_surfaces_without_root() {
        let mut store = SurfaceStore::default();
        assert!(!store.has_root("s"));
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}),
        )
        .expect("create");
        assert!(!store.has_root("s"));
    }

    #[test]
    fn create_without_optional_fields_has_no_catalog_and_an_empty_model() {
        let mut store = SurfaceStore::default();
        apply_json(
            &mut store,
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}),
        )
        .expect("create");
        let surface = store.surface("s").expect("surface exists");
        assert_eq!(surface.catalog_id, None);
        assert_eq!(surface.data_model.value(), &json!({}));
    }
}
