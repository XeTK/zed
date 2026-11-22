use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    ParseError,
    IntegrityError,
    UnknownComponent,
    ExpressionError,
    UnsupportedVersion,
    UnsupportedMessage,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::ParseError => "PARSE_ERROR",
            ErrorCode::IntegrityError => "INTEGRITY_ERROR",
            ErrorCode::UnknownComponent => "UNKNOWN_COMPONENT",
            ErrorCode::ExpressionError => "EXPRESSION_ERROR",
            ErrorCode::UnsupportedVersion => "UNSUPPORTED_VERSION",
            ErrorCode::UnsupportedMessage => "UNSUPPORTED_MESSAGE",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProtocolError {
    pub code: ErrorCode,
    pub message: String,
    pub line: Option<usize>,
    pub surface_id: Option<String>,
}

impl ProtocolError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            line: None,
            surface_id: None,
        }
    }

    pub fn at_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }

    pub fn for_surface(mut self, surface_id: impl Into<String>) -> Self {
        self.surface_id = Some(surface_id.into());
        self
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(formatter, "line {line}: ")?;
        }
        write!(formatter, "{} {}", self.code.as_str(), self.message)?;
        if let Some(surface_id) = &self.surface_id {
            write!(formatter, " (surface {surface_id})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ProtocolError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_includes_line_code_and_surface() {
        let error = ProtocolError::new(ErrorCode::IntegrityError, "duplicate surface")
            .at_line(3)
            .for_surface("report");
        assert_eq!(
            error.to_string(),
            "line 3: INTEGRITY_ERROR duplicate surface (surface report)"
        );
    }

    #[test]
    fn display_without_optional_parts() {
        let error = ProtocolError::new(ErrorCode::ParseError, "bad json");
        assert_eq!(error.to_string(), "PARSE_ERROR bad json");
    }

    #[test]
    fn every_code_has_a_distinct_name() {
        let codes = [
            ErrorCode::ParseError,
            ErrorCode::IntegrityError,
            ErrorCode::UnknownComponent,
            ErrorCode::ExpressionError,
            ErrorCode::UnsupportedVersion,
            ErrorCode::UnsupportedMessage,
        ];
        let names: std::collections::HashSet<_> = codes.iter().map(|code| code.as_str()).collect();
        assert_eq!(names.len(), codes.len());
    }
}
