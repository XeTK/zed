//! OpenUI Lang support (#271): the components of `Catalog::with_all_components()` as an
//! OpenUI LibrarySpec, with their A2UI names and props.

pub const LIBRARY_JSON: &str = include_str!("openui_library.json");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use serde_json::Value;

    fn sorted_keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    fn collect_refs<'a>(value: &'a Value, refs: &mut Vec<&'a str>) {
        match value {
            Value::Object(object) => {
                for (key, inner) in object {
                    match (key.as_str(), inner) {
                        ("$ref", Value::String(reference)) => refs.push(reference),
                        _ => collect_refs(inner, refs),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| collect_refs(item, refs)),
            _ => {}
        }
    }

    #[test]
    fn library_matches_the_catalog_and_every_ref_resolves() {
        let library: Value = serde_json::from_str(LIBRARY_JSON).expect("valid JSON");
        let names = Catalog::with_all_components().names();
        let definitions = &library["schema"]["$defs"];

        assert_eq!(sorted_keys(&library["components"]), names);
        assert_eq!(sorted_keys(&library["schema"]["properties"]), names);
        assert_eq!(sorted_keys(definitions), names);
        let root = library["root"].as_str().expect("a root");
        assert!(names.contains(&root));

        let mut refs = Vec::new();
        collect_refs(&library["schema"], &mut refs);
        assert!(!refs.is_empty());
        for reference in refs {
            let name = reference
                .strip_prefix("#/$defs/")
                .unwrap_or_else(|| panic!("{reference} is not a $defs reference"));
            assert!(definitions.get(name).is_some(), "{reference} does not resolve");
        }
    }
}
