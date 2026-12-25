//! Runtime values (spec section 3.1).

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
    Component(Box<ComponentValue>),
    /// Every action call evaluates to an `Action`, a list of one or more actions
    /// (spec section 6.3).
    Action(Vec<ActionCall>),
    /// A `$variable` passed to a bindable prop (spec section 5.2).
    Binding(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentValue {
    pub type_name: String,
    /// Props mapped from positional arguments by the library schema.
    pub props: BTreeMap<String, Value>,
    /// The statement the component was bound to, if any. Interactions and error
    /// objects refer to components by it.
    pub statement_id: Option<String>,
    /// Set only for a component the library lacks that the evaluator was asked to keep
    /// (`Options::keep_unknown_components`): its arguments, since no prop names them.
    pub unknown_arguments: Option<Vec<Value>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionCall {
    /// The action name without `@`: `ToAssistant`, `OpenUrl`, `Set`, `Reset`,
    /// `Run`, or a custom action.
    pub name: String,
    /// As summarized in the fixtures README: `Set` holds the target and its
    /// value, `Reset` the targets, `Run` the statement id.
    pub args: Vec<Value>,
}
