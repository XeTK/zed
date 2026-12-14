//! The parsed form of a program (spec section 1). Parsing never fails: lines that
//! are not statements are skipped, so a program is just the statements that parsed.

use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub statements: Vec<Statement>,
    /// The input ended inside an unclosed string or bracket (spec Appendix B).
    pub incomplete: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    /// A reference, component or state name. State names keep their `$`.
    pub name: String,
    pub value: Expr,
    /// Byte range of the statement in the prepared text (after fence extraction
    /// and comment stripping), for streaming and the edit merge.
    pub source: Range<usize>,
    /// The statement only parsed after implicit closing (spec section 4, rule 2).
    pub implicitly_closed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Expr>),
    /// Keys in source order. Duplicate keys are kept; evaluation decides.
    Object(Vec<(String, Expr)>),
    /// A bare identifier in operand position, whatever its case.
    Reference(String),
    /// `$name`, with the `$`.
    State(String),
    /// An uppercase call head: a library component, or the reserved forms
    /// `Query`, `Mutation` and `Action`.
    Component {
        name: String,
        args: Vec<Expr>,
    },
    /// `@Name(...)`: a built-in, custom function or action. `name` has no `@`.
    Function {
        name: String,
        args: Vec<Expr>,
    },
    Member {
        object: Box<Expr>,
        field: String,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        condition: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    /// `$name = expression` inside an expression (spec section 1.5).
    Assign {
        target: String,
        value: Box<Expr>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Negate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterOrEqual,
    LessOrEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}
