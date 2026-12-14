//! The LibrarySpec (`spec/prompt.md`, section 2): the components a program may
//! call, their props in positional order, and the custom functions and actions.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value as Json};

use crate::value::Value;

/// Built-in action names a `$ref` may name besides the library's own actions
/// (prompt.md, section 2.3).
const BUILTIN_ACTION_REFS: [&str; 3] = ["ActionExpression", "OpenUrl", "ToAssistant"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub id: Option<String>,
    pub version: Option<String>,
    /// The root component used by the fallback entry rule (language.md, section 2.2).
    pub root: Option<String>,
    pub components: HashMap<String, Component>,
    pub functions: HashMap<String, Callable>,
    pub actions: HashMap<String, Callable>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub name: String,
    pub description: String,
    pub signature: String,
    /// In positional order.
    pub props: Vec<Param>,
}

/// A custom function or action. `returns` is `None` for actions.
#[derive(Clone, Debug, PartialEq)]
pub struct Callable {
    pub name: String,
    pub description: String,
    pub signature: String,
    /// In positional order.
    pub params: Vec<Param>,
    pub returns: Option<Json>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub required: bool,
    pub default: Option<Value>,
    /// The JSON Schema of the prop, as written in the library.
    pub schema: Json,
    /// The signature prints the prop as `$binding<type>` (language.md, section 5.2).
    pub bindable: bool,
}

impl Library {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let spec: Json = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let schema = spec.get("schema").unwrap_or(&Json::Null);
        let definitions = schema.get("$defs").and_then(Json::as_object);
        let signatures = spec.get("components").and_then(Json::as_object);

        let mut components = HashMap::new();
        for (name, reference) in object_entries(schema.get("properties")) {
            let definition = ref_name(reference)
                .and_then(|target| definitions?.get(target))
                .ok_or_else(|| format!("component {name} has no $defs entry"))?;
            let signature = signatures
                .and_then(|signatures| signatures.get(name))
                .and_then(|entry| entry.get("signature"))
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_string();
            components.insert(
                name.clone(),
                Component {
                    name: name.clone(),
                    description: string_field(definition, "description"),
                    props: params_of(definition, &signature),
                    signature,
                },
            );
        }

        let root = spec.get("root").and_then(Json::as_str).map(str::to_string);
        if let Some(root) = &root
            && !components.contains_key(root)
        {
            return Err(format!("root component {root} is not in the library"));
        }

        Ok(Self {
            id: spec.get("id").and_then(Json::as_str).map(str::to_string),
            version: spec
                .get("version")
                .and_then(Json::as_str)
                .map(str::to_string),
            root,
            components,
            functions: callables(schema.get("functions"), spec.get("functions")),
            actions: callables(schema.get("actions"), spec.get("actions")),
        })
    }

    /// Whether a `$ref` name is an action: the library's actions plus the
    /// built-in names of prompt.md, section 2.3.
    pub fn is_action_name(&self, name: &str) -> bool {
        self.actions.contains_key(name) || BUILTIN_ACTION_REFS.contains(&name)
    }

    /// A slot whose every option is a `$ref` to a component (language.md, section 8.4).
    pub fn is_component_slot(&self, schema: &Json) -> bool {
        let names = slot_ref_names(schema);
        !names.is_empty()
            && names
                .iter()
                .all(|name| name.is_some_and(|name| self.components.contains_key(name)))
    }

    /// An action position: a `$ref` to `ActionExpression`, or an `anyOf` of
    /// `$ref`s to action names (language.md, section 6.3).
    pub fn is_action_slot(&self, schema: &Json) -> bool {
        let names = slot_ref_names(schema);
        !names.is_empty()
            && names
                .iter()
                .all(|name| name.is_some_and(|name| self.is_action_name(name)))
    }
}

impl Param {
    /// The allowed values of an `enum` or `const` leaf.
    pub fn enum_values(&self) -> Option<Vec<Value>> {
        enum_values(&self.schema)
    }
}

pub(crate) fn enum_values(schema: &Json) -> Option<Vec<Value>> {
    if let Some(values) = schema.get("enum").and_then(Json::as_array) {
        return Some(values.iter().map(value_from_json).collect());
    }
    schema
        .get("const")
        .map(|value| vec![value_from_json(value)])
}

/// `{ "$ref": "#/$defs/Name" }` gives `Name`.
pub(crate) fn ref_name(schema: &Json) -> Option<&str> {
    schema.get("$ref")?.as_str()?.rsplit('/').next()
}

/// The `$ref` names of a slot: one for `$ref`, several for `anyOf` or `oneOf`.
/// An option that is not a `$ref` gives `None`.
pub(crate) fn slot_ref_names(schema: &Json) -> Vec<Option<&str>> {
    match schema.get("anyOf").or_else(|| schema.get("oneOf")) {
        Some(Json::Array(options)) => options.iter().map(ref_name).collect(),
        _ => vec![ref_name(schema)],
    }
}

pub(crate) fn value_from_json(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(boolean) => Value::Bool(*boolean),
        Json::Number(number) => Value::Number(number.as_f64().unwrap_or(0.0)),
        Json::String(text) => Value::String(text.clone()),
        Json::Array(items) => Value::Array(items.iter().map(value_from_json).collect()),
        Json::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), value_from_json(value)))
                .collect::<BTreeMap<_, _>>(),
        ),
    }
}

fn object_entries(json: Option<&Json>) -> impl Iterator<Item = (&String, &Json)> {
    json.and_then(Json::as_object)
        .into_iter()
        .flat_map(Map::iter)
}

fn string_field(json: &Json, key: &str) -> String {
    json.get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Positional params from an object schema: the key order of `properties`.
fn params_of(object_schema: &Json, signature: &str) -> Vec<Param> {
    let required: Vec<&str> = object_schema
        .get("required")
        .and_then(Json::as_array)
        .map(|names| names.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();
    let bindable = bindable_props(signature);
    object_entries(object_schema.get("properties"))
        .map(|(name, schema)| Param {
            name: name.clone(),
            required: required.contains(&name.as_str()),
            default: schema.get("default").map(value_from_json),
            schema: schema.clone(),
            bindable: bindable.contains(&name.as_str()),
        })
        .collect()
}

/// The props a signature prints as `name: $binding<...>` or `name?: $binding<...>`.
fn bindable_props(signature: &str) -> Vec<&str> {
    signature
        .match_indices("$binding<")
        .filter_map(|(index, _)| {
            let before = signature[..index].trim_end().strip_suffix(':')?;
            let before = before.trim_end();
            let before = before.strip_suffix('?').unwrap_or(before);
            let start = before
                .rfind(|character: char| !(character.is_alphanumeric() || character == '_'))
                .map_or(0, |position| position + 1);
            Some(&before[start..]).filter(|name| !name.is_empty())
        })
        .collect()
}

fn callables(schemas: Option<&Json>, signatures: Option<&Json>) -> HashMap<String, Callable> {
    object_entries(schemas)
        .map(|(name, schema)| {
            let signature = signatures
                .and_then(|signatures| signatures.get(name))
                .map(|entry| string_field(entry, "signature"))
                .unwrap_or_default();
            let params = schema
                .get("params")
                .map(|params| params_of(params, &signature))
                .unwrap_or_default();
            let callable = Callable {
                name: name.clone(),
                description: string_field(schema, "description"),
                params,
                returns: schema.get("returns").cloned(),
                signature,
            };
            (name.clone(), callable)
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fixture_library() -> Library {
        let text = include_str!("../tests/fixtures/library.json");
        Library::from_json(text).expect("the fixture library loads")
    }

    fn prop_names(component: &Component) -> Vec<&str> {
        component
            .props
            .iter()
            .map(|prop| prop.name.as_str())
            .collect()
    }

    #[test]
    fn fixture_library_loads_components_in_positional_order() {
        let library = fixture_library();
        assert_eq!(library.root.as_deref(), Some("Stack"));
        assert_eq!(library.components.len(), 12);
        let button = &library.components["Button"];
        assert_eq!(prop_names(button), ["label", "action", "variant", "share"]);
        assert!(button.props[0].required);
        assert!(!button.props[1].required);
        let input = &library.components["Input"];
        assert_eq!(prop_names(input), ["name", "placeholder", "value", "rules"]);
    }

    #[test]
    fn bindable_props_come_from_the_signature() {
        let library = fixture_library();
        let bindable = |component: &str| -> Vec<String> {
            library.components[component]
                .props
                .iter()
                .filter(|prop| prop.bindable)
                .map(|prop| prop.name.clone())
                .collect()
        };
        assert_eq!(bindable("Input"), ["value"]);
        assert_eq!(bindable("Select"), ["value"]);
        assert!(bindable("Text").is_empty());
    }

    #[test]
    fn slots_enums_and_callables() {
        let library = fixture_library();
        let stack = &library.components["Stack"];
        let children = &stack.props[0].schema["items"];
        assert!(library.is_component_slot(children));
        assert!(!library.is_component_slot(&stack.props[0].schema));
        assert_eq!(
            stack.props[1].enum_values(),
            Some(vec![
                Value::String("row".into()),
                Value::String("column".into())
            ])
        );

        let button = &library.components["Button"];
        assert!(library.is_action_slot(&button.props[1].schema));
        assert!(library.is_action_slot(&button.props[3].schema));
        assert!(!library.is_action_slot(&button.props[0].schema));

        let upper = &library.functions["Upper"];
        assert_eq!(upper.params.len(), 1);
        assert!(upper.params[0].required);
        assert!(upper.returns.is_some());
        let copy = &library.actions["CopyToClipboard"];
        assert_eq!(copy.params[0].name, "text");
        assert!(copy.returns.is_none());
    }

    #[test]
    fn defaults_and_bad_libraries() {
        let library = Library::from_json(
            r##"{ "schema": { "properties": { "A": { "$ref": "#/$defs/A" } },
                 "$defs": { "A": { "properties": { "n": { "type": "number", "default": 3 } } } } } }"##,
        )
        .expect("loads");
        assert_eq!(library.root, None);
        assert_eq!(
            library.components["A"].props[0].default,
            Some(Value::Number(3.0))
        );
        assert!(Library::from_json("{").is_err());
        assert!(Library::from_json(r#"{ "root": "Missing" }"#).is_err());
        assert!(
            Library::from_json(
                r##"{ "schema": { "properties": { "A": { "$ref": "#/$defs/A" } } } }"##
            )
            .is_err()
        );
    }
}
