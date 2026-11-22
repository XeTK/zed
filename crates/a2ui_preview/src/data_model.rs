//! A surface's data model, addressed with JSON Pointers (RFC 6901).

use serde_json::{Map, Value};

use crate::error::{ErrorCode, ProtocolError};

#[derive(Clone, Debug, PartialEq)]
pub struct DataModel(Value);

impl Default for DataModel {
    fn default() -> Self {
        Self(Value::Object(Map::new()))
    }
}

impl DataModel {
    pub fn new(value: Value) -> Self {
        let mut model = Self::default();
        model.replace(value);
        model
    }

    pub fn value(&self) -> &Value {
        &self.0
    }

    /// `""` and `"/"` both mean the whole model. A missing path is `None`, not an error.
    pub fn get(&self, pointer: &str) -> Option<&Value> {
        if is_root(pointer) {
            return Some(&self.0);
        }
        self.0.pointer(pointer)
    }

    /// Replaces the whole model. `null` resets it to an empty object.
    pub fn replace(&mut self, value: Value) {
        self.0 = match value {
            Value::Null => Value::Object(Map::new()),
            value => value,
        };
    }

    /// Upserts `value` at `pointer`, creating missing parent objects. `null` removes the key.
    /// For arrays, an index equal to the length (or `-`) appends.
    pub fn set(&mut self, pointer: &str, value: Value) -> Result<(), ProtocolError> {
        if is_root(pointer) {
            self.replace(value);
            return Ok(());
        }
        let tokens = parse_pointer(pointer)?;
        let Some((last, parents)) = tokens.split_last() else {
            self.replace(value);
            return Ok(());
        };

        let mut node = &mut self.0;
        for token in parents {
            node = match node {
                Value::Object(object) => object
                    .entry(token.clone())
                    .or_insert_with(|| Value::Object(Map::new())),
                Value::Array(array) => {
                    let index = array_index(token, array.len(), pointer)?;
                    array.get_mut(index).ok_or_else(|| out_of_bounds(pointer))?
                }
                _ => return Err(not_a_container(pointer)),
            };
        }

        match node {
            Value::Object(object) => {
                if value.is_null() {
                    object.remove(last);
                } else {
                    object.insert(last.clone(), value);
                }
            }
            Value::Array(array) => {
                let length = array.len();
                let index = if last == "-" {
                    length
                } else {
                    array_index(last, length, pointer)?
                };
                if index == length {
                    if !value.is_null() {
                        array.push(value);
                    }
                } else if index < length {
                    if value.is_null() {
                        array.remove(index);
                    } else if let Some(slot) = array.get_mut(index) {
                        *slot = value;
                    }
                } else {
                    return Err(out_of_bounds(pointer));
                }
            }
            _ => return Err(not_a_container(pointer)),
        }
        Ok(())
    }
}

fn is_root(pointer: &str) -> bool {
    pointer.is_empty() || pointer == "/"
}

fn parse_pointer(pointer: &str) -> Result<Vec<String>, ProtocolError> {
    let Some(rest) = pointer.strip_prefix('/') else {
        return Err(ProtocolError::new(
            ErrorCode::ExpressionError,
            format!("JSON Pointer {pointer:?} must start with `/`"),
        ));
    };
    Ok(rest
        .split('/')
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .collect())
}

fn array_index(token: &str, length: usize, pointer: &str) -> Result<usize, ProtocolError> {
    let index: usize = token.parse().map_err(|_| {
        ProtocolError::new(
            ErrorCode::ExpressionError,
            format!("{token:?} in {pointer:?} is not an array index"),
        )
    })?;
    if index > length {
        return Err(out_of_bounds(pointer));
    }
    Ok(index)
}

fn out_of_bounds(pointer: &str) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::ExpressionError,
        format!("array index out of bounds in {pointer:?}"),
    )
}

fn not_a_container(pointer: &str) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::ExpressionError,
        format!("cannot set {pointer:?}: a parent is not an object or array"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn get_reads_root_and_nested_paths() {
        let model = DataModel::new(json!({"a": {"b": [10, 20]}, "x/y": 1, "t~": 2}));
        assert_eq!(model.get(""), Some(model.value()));
        assert_eq!(model.get("/"), Some(model.value()));
        assert_eq!(model.get("/a/b/1"), Some(&json!(20)));
        assert_eq!(model.get("/x~1y"), Some(&json!(1)));
        assert_eq!(model.get("/t~0"), Some(&json!(2)));
        assert_eq!(model.get("/missing"), None);
    }

    #[test]
    fn default_and_null_replacement_are_empty_objects() {
        assert_eq!(DataModel::default().value(), &json!({}));
        let mut model = DataModel::new(json!({"a": 1}));
        model.replace(Value::Null);
        assert_eq!(model.value(), &json!({}));
        assert_eq!(DataModel::new(Value::Null).value(), &json!({}));
    }

    #[test]
    fn set_upserts_and_creates_parents() {
        let mut model = DataModel::default();
        model.set("/a/b", json!(1)).expect("set");
        model.set("/a/c", json!("two")).expect("set");
        model.set("/a/b", json!(3)).expect("overwrite");
        assert_eq!(model.value(), &json!({"a": {"b": 3, "c": "two"}}));
    }

    #[test]
    fn set_null_removes_keys() {
        let mut model = DataModel::new(json!({"a": {"b": 1, "c": 2}}));
        model.set("/a/b", Value::Null).expect("remove");
        assert_eq!(model.value(), &json!({"a": {"c": 2}}));
        model
            .set("/a/missing", Value::Null)
            .expect("removing a missing key is fine");
        assert_eq!(model.value(), &json!({"a": {"c": 2}}));
    }

    #[test]
    fn set_at_root_replaces_everything() {
        let mut model = DataModel::new(json!({"a": 1}));
        model.set("/", json!({"b": 2})).expect("replace");
        assert_eq!(model.value(), &json!({"b": 2}));
        model.set("", json!({"c": 3})).expect("replace");
        assert_eq!(model.value(), &json!({"c": 3}));
    }

    #[test]
    fn set_handles_arrays() {
        let mut model = DataModel::new(json!({"list": [1, 2], "rows": [{"x": 1}]}));
        model.set("/list/0", json!(9)).expect("replace element");
        model.set("/list/2", json!(3)).expect("append at length");
        model.set("/list/-", json!(4)).expect("append with -");
        model.set("/list/1", Value::Null).expect("remove element");
        model
            .set("/list/-", Value::Null)
            .expect("appending null is a no-op");
        model
            .set("/rows/0/x", json!(5))
            .expect("descend through array");
        assert_eq!(
            model.value(),
            &json!({"list": [9, 3, 4], "rows": [{"x": 5}]})
        );
    }

    #[test]
    fn set_rejects_invalid_paths() {
        let mut model = DataModel::new(json!({"list": [1], "text": "hi"}));
        let cases = [
            "no-slash",
            "/list/5",
            "/list/abc",
            "/list/5/x",
            "/list/0/x",
            "/text/x",
        ];
        for pointer in cases {
            let error = model.set(pointer, json!(1)).expect_err(pointer);
            assert_eq!(error.code, ErrorCode::ExpressionError, "{pointer}");
        }
        assert_eq!(model.value(), &json!({"list": [1], "text": "hi"}));
    }
}
