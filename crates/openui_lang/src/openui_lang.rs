//! A parser and evaluator for OpenUI Lang 1.0, the text format for generated
//! interfaces from <https://github.com/thesysdev/openui>.
//!
//! Spec: `spec/language.md` in that repository. The conformance fixtures are
//! vendored in `tests/fixtures`, under their MIT licence.

pub mod ast;
pub mod builtins;
pub mod coerce;
pub mod edit;
pub mod evaluate;
pub mod lexer;
pub mod library;
pub mod parser;
pub mod source;
pub mod streaming;
pub mod summary;
pub mod value;

pub use ast::{BinaryOp, Expr, Program, Statement, UnaryOp};
pub use value::{ActionCall, ComponentValue, Value};
