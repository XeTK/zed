use std::collections::HashMap;

use crate::data_model::DataModel;
use crate::protocol::ComponentSpec;

pub const ROOT_COMPONENT_ID: &str = "root";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    pub id: String,
    pub catalog_id: Option<String>,
    pub components: HashMap<String, ComponentSpec>,
    pub data_model: DataModel,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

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
}
