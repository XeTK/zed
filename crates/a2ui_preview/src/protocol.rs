//! A2UI v1.0 server-to-renderer messages.
//!
//! Spec: <https://a2ui.org/specification/v1.0-a2ui/>. Every line of a `.a2ui.jsonl`
//! file is one envelope: `{"version": "1.0", "<messageType>": {...}}`.
//!
//! Parsing is done by hand rather than with serde derives so that each failure maps
//! to a specific A2UI error code and keeps the surface ID when one is known.

use serde_json::{Map, Value};

use crate::error::{ErrorCode, ProtocolError};

pub const PROTOCOL_VERSION: &str = "1.0";

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentSpec {
    pub id: String,
    pub component: String,
    /// Every key other than `id` and `component`, including `@`-prefixed envelope keys.
    pub props: Map<String, Value>,
}

impl ComponentSpec {
    pub fn from_value(value: Value) -> Result<Self, ProtocolError> {
        let Value::Object(mut props) = value else {
            return Err(ProtocolError::new(
                ErrorCode::ParseError,
                "component must be a JSON object",
            ));
        };
        let id = take_string(&mut props, "id", "component")?;
        let component = take_string(&mut props, "component", "component")?;
        Ok(Self {
            id,
            component,
            props,
        })
    }

    pub fn prop(&self, name: &str) -> Option<&Value> {
        self.props.get(name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreateSurface {
    pub surface_id: String,
    pub catalog_id: Option<String>,
    pub send_data_model: bool,
    pub components: Vec<ComponentSpec>,
    pub data_model: Option<Value>,
    pub metadata: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateComponents {
    pub surface_id: String,
    pub components: Vec<ComponentSpec>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateDataModel {
    pub surface_id: String,
    /// `None` means the whole model (`/`).
    pub path: Option<String>,
    /// `None` when the key is absent. `Some(Value::Null)` removes the key at `path`.
    pub value: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeleteSurface {
    pub surface_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ServerMessage {
    CreateSurface(CreateSurface),
    UpdateComponents(UpdateComponents),
    UpdateDataModel(UpdateDataModel),
    DeleteSurface(DeleteSurface),
}

impl ServerMessage {
    pub fn surface_id(&self) -> &str {
        match self {
            ServerMessage::CreateSurface(message) => &message.surface_id,
            ServerMessage::UpdateComponents(message) => &message.surface_id,
            ServerMessage::UpdateDataModel(message) => &message.surface_id,
            ServerMessage::DeleteSurface(message) => &message.surface_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Envelope {
    pub version: String,
    pub message: ServerMessage,
}

/// Parses every non-blank line. Line numbers are 1-based and errors carry them.
pub fn parse_jsonl(text: &str) -> Vec<(usize, Result<Envelope, ProtocolError>)> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            let line_number = index + 1;
            (
                line_number,
                parse_envelope(line).map_err(|error| error.at_line(line_number)),
            )
        })
        .collect()
}

pub fn parse_envelope(line: &str) -> Result<Envelope, ProtocolError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|error| ProtocolError::new(ErrorCode::ParseError, error.to_string()))?;
    let Value::Object(mut object) = value else {
        return Err(ProtocolError::new(
            ErrorCode::ParseError,
            "message must be a JSON object",
        ));
    };

    let version = match object.remove("version") {
        Some(Value::String(version)) => version,
        Some(_) => {
            return Err(ProtocolError::new(
                ErrorCode::ParseError,
                "`version` must be a string",
            ));
        }
        None => {
            return Err(ProtocolError::new(
                ErrorCode::ParseError,
                "missing `version`",
            ));
        }
    };
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::new(
            ErrorCode::UnsupportedVersion,
            format!("version {version:?} is not supported, expected {PROTOCOL_VERSION:?}"),
        ));
    }

    if object.len() != 1 {
        return Err(ProtocolError::new(
            ErrorCode::ParseError,
            format!(
                "expected exactly one message besides `version`, found {}",
                object.len()
            ),
        ));
    }
    let Some((message_type, body)) = object.into_iter().next() else {
        return Err(ProtocolError::new(ErrorCode::ParseError, "empty message"));
    };
    let Value::Object(mut body) = body else {
        return Err(ProtocolError::new(
            ErrorCode::ParseError,
            format!("`{message_type}` must be a JSON object"),
        ));
    };

    let surface_id = take_string(&mut body, "surfaceId", &message_type)?;
    let message = parse_message(&message_type, &surface_id, body)
        .map_err(|error| error.for_surface(surface_id.clone()))?;
    Ok(Envelope { version, message })
}

fn parse_message(
    message_type: &str,
    surface_id: &str,
    mut body: Map<String, Value>,
) -> Result<ServerMessage, ProtocolError> {
    let surface_id = surface_id.to_string();
    match message_type {
        "createSurface" => Ok(ServerMessage::CreateSurface(CreateSurface {
            surface_id,
            catalog_id: take_optional_string(&mut body, "catalogId", message_type)?,
            send_data_model: match body.remove("sendDataModel") {
                None => false,
                Some(Value::Bool(send)) => send,
                Some(_) => {
                    return Err(ProtocolError::new(
                        ErrorCode::ParseError,
                        "`createSurface.sendDataModel` must be a boolean",
                    ));
                }
            },
            components: match body.remove("components") {
                None => Vec::new(),
                Some(components) => parse_components(components, message_type)?,
            },
            data_model: body.remove("dataModel"),
            metadata: body.remove("metadata"),
        })),
        "updateComponents" => {
            let components = body.remove("components").ok_or_else(|| {
                ProtocolError::new(
                    ErrorCode::ParseError,
                    "`updateComponents.components` is required",
                )
            })?;
            Ok(ServerMessage::UpdateComponents(UpdateComponents {
                surface_id,
                components: parse_components(components, message_type)?,
            }))
        }
        "updateDataModel" => Ok(ServerMessage::UpdateDataModel(UpdateDataModel {
            surface_id,
            path: take_optional_string(&mut body, "path", message_type)?,
            value: body.remove("value"),
        })),
        "deleteSurface" => Ok(ServerMessage::DeleteSurface(DeleteSurface { surface_id })),
        other => Err(ProtocolError::new(
            ErrorCode::UnsupportedMessage,
            format!("message type `{other}` is not supported by this renderer"),
        )),
    }
}

fn parse_components(value: Value, message_type: &str) -> Result<Vec<ComponentSpec>, ProtocolError> {
    let Value::Array(components) = value else {
        return Err(ProtocolError::new(
            ErrorCode::ParseError,
            format!("`{message_type}.components` must be an array"),
        ));
    };
    components
        .into_iter()
        .map(ComponentSpec::from_value)
        .collect()
}

fn take_string(
    object: &mut Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<String, ProtocolError> {
    take_optional_string(object, key, context)?.ok_or_else(|| {
        ProtocolError::new(
            ErrorCode::ParseError,
            format!("`{context}.{key}` is required"),
        )
    })
}

fn take_optional_string(
    object: &mut Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<Option<String>, ProtocolError> {
    match object.remove(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(ProtocolError::new(
            ErrorCode::ParseError,
            format!("`{context}.{key}` must be a string"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: Value) -> Result<Envelope, ProtocolError> {
        parse_envelope(&value.to_string())
    }

    fn error_code(value: Value) -> ErrorCode {
        match parse(value) {
            Ok(envelope) => panic!("expected an error, got {envelope:?}"),
            Err(error) => error.code,
        }
    }

    #[test]
    fn scenario_a_create_surface_message_is_parsed() {
        let envelope = parse(json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "report",
                "catalogId": "copilotkit-genui-2",
                "sendDataModel": true,
                "components": [{"id": "root", "component": "Column", "children": ["title"]}],
                "dataModel": {"title": "Hello"},
                "metadata": {"source": "test"}
            }
        }))
        .expect("valid createSurface");
        assert_eq!(envelope.version, "1.0");
        let ServerMessage::CreateSurface(create) = envelope.message else {
            panic!("expected createSurface");
        };
        assert_eq!(create.surface_id, "report");
        assert_eq!(create.catalog_id.as_deref(), Some("copilotkit-genui-2"));
        assert!(create.send_data_model);
        assert_eq!(create.components.len(), 1);
        assert_eq!(create.components[0].component, "Column");
        assert_eq!(
            create.components[0].prop("children"),
            Some(&json!(["title"]))
        );
        assert_eq!(create.data_model, Some(json!({"title": "Hello"})));
        assert_eq!(create.metadata, Some(json!({"source": "test"})));
    }

    #[test]
    fn create_surface_defaults() {
        let envelope = parse(json!({"version": "1.0", "createSurface": {"surfaceId": "s"}}))
            .expect("valid createSurface");
        assert_eq!(
            envelope.message,
            ServerMessage::CreateSurface(CreateSurface {
                surface_id: "s".into(),
                catalog_id: None,
                send_data_model: false,
                components: Vec::new(),
                data_model: None,
                metadata: None,
            })
        );
    }

    #[test]
    fn update_messages_are_parsed() {
        let components = parse(json!({
            "version": "1.0",
            "updateComponents": {"surfaceId": "s", "components": [{"id": "root", "component": "Text", "text": "hi"}]}
        }))
        .expect("valid updateComponents");
        assert_eq!(components.message.surface_id(), "s");
        assert!(
            matches!(components.message, ServerMessage::UpdateComponents(ref update) if update.components[0].prop("text") == Some(&json!("hi")))
        );

        let data = parse(json!({
            "version": "1.0",
            "updateDataModel": {"surfaceId": "s", "path": "/a", "value": null}
        }))
        .expect("valid updateDataModel");
        assert_eq!(
            data.message,
            ServerMessage::UpdateDataModel(UpdateDataModel {
                surface_id: "s".into(),
                path: Some("/a".into()),
                value: Some(Value::Null),
            })
        );

        let data_without_path =
            parse(json!({"version": "1.0", "updateDataModel": {"surfaceId": "s"}}))
                .expect("valid updateDataModel");
        assert_eq!(
            data_without_path.message,
            ServerMessage::UpdateDataModel(UpdateDataModel {
                surface_id: "s".into(),
                path: None,
                value: None,
            })
        );

        let delete = parse(json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}}))
            .expect("valid deleteSurface");
        assert_eq!(delete.message.surface_id(), "s");
    }

    #[test]
    fn scenario_a_line_that_is_not_json_is_a_parse_error() {
        let error = parse_envelope("{not json").expect_err("invalid json");
        assert_eq!(error.code, ErrorCode::ParseError);
    }

    #[test]
    fn scenario_an_unsupported_version_is_rejected() {
        assert_eq!(
            error_code(json!({"version": "0.9", "deleteSurface": {"surfaceId": "s"}})),
            ErrorCode::UnsupportedVersion
        );
    }

    #[test]
    fn scenario_a_message_type_this_renderer_does_not_handle_is_reported() {
        let error = parse(json!({
            "version": "1.0",
            "callRendererFunction": {"surfaceId": "s", "functionCallId": "1"}
        }))
        .expect_err("unsupported");
        assert_eq!(error.code, ErrorCode::UnsupportedMessage);
        assert_eq!(error.surface_id.as_deref(), Some("s"));
    }

    #[test]
    fn malformed_envelopes_are_parse_errors() {
        let cases = [
            json!([1, 2]),
            json!({"deleteSurface": {"surfaceId": "s"}}),
            json!({"version": 1, "deleteSurface": {"surfaceId": "s"}}),
            json!({"version": "1.0"}),
            json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}, "updateDataModel": {"surfaceId": "s"}}),
            json!({"version": "1.0", "deleteSurface": "s"}),
            json!({"version": "1.0", "deleteSurface": {}}),
            json!({"version": "1.0", "deleteSurface": {"surfaceId": 7}}),
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": 1}}),
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "sendDataModel": "yes"}}),
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "components": {}}}),
            json!({"version": "1.0", "updateComponents": {"surfaceId": "s"}}),
            json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [1]}}),
            json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [{"id": "x"}]}}),
            json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": 3}}),
        ];
        for case in cases {
            assert_eq!(error_code(case.clone()), ErrorCode::ParseError, "{case}");
        }
    }

    #[test]
    fn scenario_errors_report_their_line_number() {
        let text = concat!(
            "{\"version\": \"1.0\", \"createSurface\": {\"surfaceId\": \"s\"}}\n",
            "\n",
            "not json\n",
        );
        let parsed = parse_jsonl(text);
        assert_eq!(parsed.len(), 2, "blank lines are skipped");
        assert_eq!(parsed[0].0, 1);
        assert!(parsed[0].1.is_ok());
        assert_eq!(parsed[1].0, 3);
        let error = parsed[1].1.clone().expect_err("line 3 is invalid");
        assert_eq!(error.line, Some(3));
    }
}
