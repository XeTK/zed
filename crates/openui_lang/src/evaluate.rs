//! Evaluates a program against a library into the tree at stream end (spec
//! sections 2, 3, 5 and 8). Nothing runs: a query reads its defaults, a
//! mutation is idle, and actions are values.

use std::collections::{BTreeMap, HashMap};

use crate::value::Value;

/// A custom function's implementation. It receives its arguments keyed by the
/// names of its `params` (prompt.md, section 2.5).
pub type CustomFunction = Box<dyn Fn(&BTreeMap<String, Value>) -> Result<Value, String>>;
pub type CustomFunctions = HashMap<String, CustomFunction>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorSource {
    Parser,
    Runtime,
    Query,
    Mutation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    UnknownComponent,
    MissingRequired,
    NullRequired,
    TypeMismatch,
    ExcessArgs,
    InlineReserved,
    UnknownFunction,
    QueryCycle,
    NoRoot,
    ParseFailed,
    ParseException,
    RuntimeError,
    RenderError,
    ToolNotFound,
    ToolError,
    McpError,
}

/// The error object of spec section 8.3.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenUiError {
    pub source: ErrorSource,
    pub code: ErrorCode,
    pub statement_id: Option<String>,
    pub component: Option<String>,
    /// A JSON pointer to the prop, such as `/value`.
    pub path: Option<String>,
    pub message: String,
    pub hint: Option<String>,
    /// The page renders through it: only the non-fatal `no-root`.
    pub warning: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evaluation {
    /// The entry's component, or `None` when nothing renders.
    pub root: Option<Value>,
    pub errors: Vec<OpenUiError>,
    pub unresolved: Vec<String>,
    pub orphans: Vec<String>,
    /// Every `$name` with its default (spec section 5.1).
    pub state: BTreeMap<String, Value>,
    pub incomplete: bool,
}

impl ErrorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Parser => "parser",
            Self::Runtime => "runtime",
            Self::Query => "query",
            Self::Mutation => "mutation",
        }
    }
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownComponent => "unknown-component",
            Self::MissingRequired => "missing-required",
            Self::NullRequired => "null-required",
            Self::TypeMismatch => "type-mismatch",
            Self::ExcessArgs => "excess-args",
            Self::InlineReserved => "inline-reserved",
            Self::UnknownFunction => "unknown-function",
            Self::QueryCycle => "query-cycle",
            Self::NoRoot => "no-root",
            Self::ParseFailed => "parse-failed",
            Self::ParseException => "parse-exception",
            Self::RuntimeError => "runtime-error",
            Self::RenderError => "render-error",
            Self::ToolNotFound => "tool-not-found",
            Self::ToolError => "tool-error",
            Self::McpError => "mcp-error",
        }
    }
}
