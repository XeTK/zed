//! Evaluates a program against a library into the tree at stream end (spec
//! sections 2, 3, 5 and 8). Nothing runs: a query reads its defaults, a
//! mutation is idle, and actions are values.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ast::{BinaryOp, Expr, Program, Statement, UnaryOp};
use crate::builtins::call_builtin;
use crate::coerce::{is_truthy, loosely_equal, to_display_string, to_number};
use crate::library::Library;
use crate::value::{ComponentValue, Value};

/// A custom function's implementation. It receives its arguments keyed by the
/// names of its `params` (prompt.md, section 2.5).
pub type CustomFunction = Box<dyn Fn(&BTreeMap<String, Value>) -> Result<Value, String>>;
pub type CustomFunctions = HashMap<String, CustomFunction>;

const BUILTIN_FUNCTIONS: [&str; 14] = [
    "Count", "First", "Last", "Sum", "Avg", "Min", "Max", "Filter", "Sort", "Round", "Abs",
    "Floor", "Ceil", "Each",
];
const ROOT_STATEMENT: &str = "root";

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

pub fn evaluate(program: &Program, library: &Library, functions: &CustomFunctions) -> Evaluation {
    let statements = statement_table(program);
    let mut evaluator = Evaluator::new(&statements, library, functions);
    evaluator.declare_state(&statements);

    let entry = pick_entry(&statements, library);
    let root = entry.and_then(|(entry, fallback)| evaluator.evaluate_entry(entry, fallback));
    if entry.is_none() {
        let component = library.root.as_deref().unwrap_or_default();
        evaluator.report(ErrorCode::NoRoot, component, "", "No usable entry".into());
    }

    // With no entry nothing is reachable, and `no-root` alone describes the problem.
    let orphans = match entry {
        Some((entry, _)) => statements
            .iter()
            .filter(|statement| {
                kind_of(statement) == Kind::Value
                    && statement.name != entry.name
                    && !evaluator.reached.contains(&statement.name)
            })
            .map(|statement| statement.name.clone())
            .collect(),
        None => Vec::new(),
    };
    let mut unresolved = Vec::new();
    for name in evaluator.unresolved {
        if !unresolved.contains(&name) {
            unresolved.push(name);
        }
    }
    Evaluation {
        root,
        errors: evaluator.errors,
        unresolved,
        orphans,
        state: evaluator.state,
        incomplete: program.incomplete,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Query,
    Mutation,
    State,
    Value,
}

/// Spec section 2.1.
fn kind_of(statement: &Statement) -> Kind {
    match &statement.value {
        Expr::Component { name, .. } if name == "Query" => Kind::Query,
        Expr::Component { name, .. } if name == "Mutation" => Kind::Mutation,
        _ if statement.name.starts_with('$') => Kind::State,
        _ => Kind::Value,
    }
}

/// One statement per name, in order of first definition, holding the last
/// definition (spec section 2.4).
fn statement_table(program: &Program) -> Vec<&Statement> {
    let mut table: Vec<&Statement> = Vec::new();
    let mut positions: HashMap<&str, usize> = HashMap::new();
    for statement in &program.statements {
        match positions.get(statement.name.as_str()) {
            Some(&position) => {
                if let Some(slot) = table.get_mut(position) {
                    *slot = statement;
                }
            }
            None => {
                positions.insert(&statement.name, table.len());
                table.push(statement);
            }
        }
    }
    table
}

fn is_component_call(expr: &Expr) -> bool {
    matches!(expr, Expr::Component { name, .. } if !matches!(name.as_str(), "Query" | "Mutation" | "Action"))
}

/// The entry and whether it is the fallback (spec section 2.2).
fn pick_entry<'a>(
    statements: &[&'a Statement],
    library: &Library,
) -> Option<(&'a Statement, bool)> {
    if let Some(root) = statements
        .iter()
        .find(|statement| statement.name == ROOT_STATEMENT)
    {
        return Some((root, false));
    }
    let root_component = library.root.as_deref()?;
    statements
        .iter()
        .find(|statement| {
            kind_of(statement) == Kind::Value
                && matches!(&statement.value, Expr::Component { name, .. } if name == root_component)
        })
        .map(|statement| (*statement, true))
}

fn children(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Array(items) => items.iter().collect(),
        Expr::Object(entries) => entries.iter().map(|(_, value)| value).collect(),
        Expr::Component { args, .. } | Expr::Function { args, .. } => args.iter().collect(),
        Expr::Member { object, .. } => vec![object],
        Expr::Index { object, index } => vec![object, index],
        Expr::Unary { operand, .. } => vec![operand],
        Expr::Binary { left, right, .. } => vec![left, right],
        Expr::Ternary {
            condition,
            then,
            otherwise,
        } => vec![condition, then, otherwise],
        Expr::Assign { value, .. } => vec![value],
        _ => Vec::new(),
    }
}

fn collect_state_names(expr: &Expr, names: &mut Vec<String>) {
    match expr {
        Expr::State(name) | Expr::Assign { target: name, .. } => names.push(name.clone()),
        _ => {}
    }
    for child in children(expr) {
        collect_state_names(child, names);
    }
}

fn lookup<'s>(scope: &'s [(String, Value)], name: &str) -> Option<&'s Value> {
    scope
        .iter()
        .rev()
        .find(|(variable, _)| variable == name)
        .map(|(_, value)| value)
}

/// A value in a value position, before it is checked against its prop's schema.
#[derive(Clone, Debug, PartialEq)]
enum Node {
    /// A literal, or a component, whose own props are already checked.
    Data(Value),
    /// Only known at runtime, so it is not checked against the schema.
    Dynamic(Value),
    List(Vec<Node>),
    Map(Vec<(String, Node)>),
}

impl Node {
    fn into_value(self) -> Value {
        match self {
            Node::Data(value) | Node::Dynamic(value) => value,
            Node::List(items) => Value::Array(items.into_iter().map(Node::into_value).collect()),
            Node::Map(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, node)| (key, node.into_value()))
                    .collect(),
            ),
        }
    }
}

struct Evaluator<'a> {
    library: &'a Library,
    functions: &'a CustomFunctions,
    statements: HashMap<&'a str, &'a Statement>,
    state: BTreeMap<String, Value>,
    /// The statement being evaluated, which errors name.
    statement_id: Option<String>,
    /// Statements being evaluated: a reference to one closes a cycle.
    visiting: Vec<String>,
    reached: HashSet<String>,
    unresolved: Vec<String>,
    errors: Vec<OpenUiError>,
    value_memo: HashMap<String, Option<Node>>,
    computed_memo: HashMap<String, Value>,
}

impl<'a> Evaluator<'a> {
    fn new(
        statements: &[&'a Statement],
        library: &'a Library,
        functions: &'a CustomFunctions,
    ) -> Self {
        Self {
            library,
            functions,
            statements: statements
                .iter()
                .map(|statement| (statement.name.as_str(), *statement))
                .collect(),
            state: BTreeMap::new(),
            statement_id: None,
            visiting: Vec::new(),
            reached: HashSet::new(),
            unresolved: Vec::new(),
            errors: Vec::new(),
            value_memo: HashMap::new(),
            computed_memo: HashMap::new(),
        }
    }

    /// An undeclared `$name` is declared with the default null.
    fn declare_state(&mut self, statements: &[&Statement]) {
        let mut names = Vec::new();
        for statement in statements {
            if kind_of(statement) == Kind::State {
                names.push(statement.name.clone());
            }
            collect_state_names(&statement.value, &mut names);
        }
        for name in names {
            self.state.entry(name).or_insert(Value::Null);
        }
    }

    fn evaluate_entry(&mut self, entry: &Statement, fallback: bool) -> Option<Value> {
        let node = self.in_statement(&entry.name, |this| this.value_node(&entry.value, &[]));
        // An expression such as `$dark ? a : b` picks its component at runtime.
        let runtime_entry = matches!(node, Some(Node::Dynamic(_)))
            && self.contains_component_call(&entry.value, &mut Vec::new());
        let root = match node {
            Some(Node::Data(Value::Component(mut component)))
            | Some(Node::Dynamic(Value::Component(mut component))) => {
                component.statement_id = Some(entry.name.clone());
                Some(Value::Component(component))
            }
            _ => None,
        };
        let previous = self.statement_id.replace(entry.name.clone());
        let component = self.library.root.clone().unwrap_or_default();
        if root.is_none() && !runtime_entry && !self.resolves_to_component_call(&entry.value) {
            let message = "root does not evaluate to a component".into();
            self.report(ErrorCode::NoRoot, &component, "", message);
        } else if fallback {
            let rendered = root.is_some();
            let message = "No root statement".into();
            self.report(ErrorCode::NoRoot, &component, "", message);
            if let Some(error) = self.errors.last_mut() {
                error.warning = rendered;
            }
        } else if root.is_none() && runtime_entry {
            let message = "root does not evaluate to a component".into();
            self.report(ErrorCode::NoRoot, &component, "", message);
            if let Some(error) = self.errors.last_mut() {
                error.source = ErrorSource::Runtime;
            }
        }
        self.statement_id = previous;
        root
    }

    /// A component call reached through references only, which validation
    /// dropped and already reported.
    fn resolves_to_component_call<'e>(&'e self, mut expr: &'e Expr) -> bool {
        let mut seen = Vec::new();
        while let Expr::Reference(name) = expr {
            if seen.contains(&name) {
                return false;
            }
            seen.push(name);
            match self.statements.get(name.as_str()) {
                Some(statement) => expr = &statement.value,
                None => return false,
            }
        }
        is_component_call(expr)
    }

    fn contains_component_call(&self, expr: &Expr, seen: &mut Vec<String>) -> bool {
        if is_component_call(expr) {
            return true;
        }
        if let Expr::Reference(name) = expr {
            if seen.contains(name) {
                return false;
            }
            seen.push(name.clone());
            return self
                .statements
                .get(name.as_str())
                .is_some_and(|statement| self.contains_component_call(&statement.value, seen));
        }
        children(expr)
            .into_iter()
            .any(|child| self.contains_component_call(child, seen))
    }

    fn report(&mut self, code: ErrorCode, component: &str, path: &str, message: String) {
        let source = match code {
            ErrorCode::RuntimeError => ErrorSource::Runtime,
            _ => ErrorSource::Parser,
        };
        self.errors.push(OpenUiError {
            source,
            code,
            statement_id: self.statement_id.clone(),
            component: Some(component.to_string()).filter(|name| !name.is_empty()),
            path: Some(path.to_string()).filter(|path| !path.is_empty()),
            message,
            hint: None,
            warning: false,
        });
    }

    fn in_statement<T>(&mut self, name: &str, evaluate: impl FnOnce(&mut Self) -> T) -> T {
        self.reached.insert(name.to_string());
        self.visiting.push(name.to_string());
        let previous = self.statement_id.replace(name.to_string());
        let result = evaluate(self);
        self.statement_id = previous;
        self.visiting.pop();
        result
    }

    /// The statement a reference names, or `None` when it is unresolved:
    /// missing, or closing a cycle (spec section 2.3).
    fn resolve(&mut self, name: &str) -> Option<&'a Statement> {
        let statement = self
            .statements
            .get(name)
            .copied()
            .filter(|statement| kind_of(statement) != Kind::State);
        if statement.is_none() || self.visiting.iter().any(|visiting| visiting == name) {
            self.unresolved.push(name.to_string());
            return None;
        }
        statement
    }

    /// Evaluates an expression in a value position (spec section 2.1). `None`
    /// means it renders nothing and is left out of arrays.
    fn value_node(&mut self, expr: &Expr, scope: &[(String, Value)]) -> Option<Node> {
        match expr {
            Expr::Null => Some(Node::Data(Value::Null)),
            Expr::Bool(boolean) => Some(Node::Data(Value::Bool(*boolean))),
            Expr::Number(number) => Some(Node::Data(Value::Number(*number))),
            Expr::String(text) => Some(Node::Data(Value::String(text.clone()))),
            Expr::Array(items) => Some(Node::List(
                items
                    .iter()
                    .filter_map(|item| self.value_node(item, scope))
                    .collect(),
            )),
            Expr::Object(entries) => {
                let mut map: Vec<(String, Node)> = Vec::new();
                for (key, value) in entries {
                    // An object value is a computed expression, where a reserved call is null with no error.
                    let node = if matches!(value, Expr::Component { name, .. } if name == "Query" || name == "Mutation")
                    {
                        Node::Data(Value::Null)
                    } else {
                        self.value_node(value, scope)
                            .unwrap_or(Node::Data(Value::Null))
                    };
                    map.retain(|(existing, _)| existing != key);
                    map.push((key.clone(), node));
                }
                Some(Node::Map(map))
            }
            Expr::Reference(name) => self.reference_node(name, scope),
            Expr::Component { name, args } => match name.as_str() {
                "Query" | "Mutation" => {
                    let message = format!("{name}() must be a whole statement");
                    self.report(ErrorCode::InlineReserved, name, "", message);
                    None
                }
                "Action" => Some(Node::Dynamic(self.computed(expr, scope))),
                _ => self.component(name, args, scope, true).map(Node::Data),
            },
            _ => Some(Node::Dynamic(self.computed(expr, scope))),
        }
    }

    fn reference_node(&mut self, name: &str, scope: &[(String, Value)]) -> Option<Node> {
        if let Some(value) = lookup(scope, name) {
            return Some(Node::Dynamic(value.clone()));
        }
        if let Some(node) = self.value_memo.get(name) {
            return node.clone();
        }
        let statement = self.resolve(name)?;
        let value_shaped = (kind_of(statement) == Kind::Value
            && matches!(
                &statement.value,
                Expr::Null
                    | Expr::Bool(_)
                    | Expr::Number(_)
                    | Expr::String(_)
                    | Expr::Array(_)
                    | Expr::Object(_)
                    | Expr::Reference(_)
            ))
            || is_component_call(&statement.value);
        if !value_shaped {
            return Some(Node::Dynamic(self.reference_value(name, &[])));
        }
        let unresolved_before = self.unresolved.len();
        let node = self.in_statement(name, |this| match this.value_node(&statement.value, &[]) {
            Some(Node::Data(Value::Component(mut component))) => {
                component.statement_id = Some(name.to_string());
                Some(Node::Data(Value::Component(component)))
            }
            node => node,
        });
        // A result that met an unresolved reference depends on the path to it.
        if self.unresolved.len() == unresolved_before {
            self.value_memo.insert(name.to_string(), node.clone());
        }
        node
    }

    fn reference_value(&mut self, name: &str, scope: &[(String, Value)]) -> Value {
        if let Some(value) = lookup(scope, name) {
            return value.clone();
        }
        if let Some(value) = self.computed_memo.get(name) {
            return value.clone();
        }
        let Some(statement) = self.resolve(name) else {
            return Value::Null;
        };
        let unresolved_before = self.unresolved.len();
        let value = self.in_statement(name, |this| match kind_of(statement) {
            Kind::Query => match &statement.value {
                Expr::Component { args, .. } => args
                    .get(2)
                    .map_or(Value::Null, |defaults| this.computed(defaults, &[])),
                _ => Value::Null,
            },
            Kind::Mutation => Value::Object(BTreeMap::from([
                ("status".to_string(), Value::String("idle".into())),
                ("data".to_string(), Value::Null),
                ("error".to_string(), Value::Null),
            ])),
            _ => match this.computed(&statement.value, &[]) {
                Value::Component(mut component) => {
                    component.statement_id = Some(name.to_string());
                    Value::Component(component)
                }
                value => value,
            },
        });
        if self.unresolved.len() == unresolved_before {
            self.computed_memo.insert(name.to_string(), value.clone());
        }
        value
    }

    /// Evaluates an expression in a computed position (spec section 2.1).
    fn computed(&mut self, expr: &Expr, scope: &[(String, Value)]) -> Value {
        match expr {
            Expr::Null => Value::Null,
            Expr::Bool(boolean) => Value::Bool(*boolean),
            Expr::Number(number) => Value::Number(*number),
            Expr::String(text) => Value::String(text.clone()),
            Expr::Array(_) => self
                .value_node(expr, scope)
                .map_or(Value::Null, Node::into_value),
            Expr::Object(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(key, value)| (key.clone(), self.computed(value, scope)))
                    .collect(),
            ),
            Expr::Reference(name) => self.reference_value(name, scope),
            Expr::State(name) => self.state.get(name).cloned().unwrap_or(Value::Null),
            Expr::Component { name, args } => match name.as_str() {
                "Query" | "Mutation" => Value::Null,
                "Action" => self.call(name, args, scope),
                _ => self
                    .component(name, args, scope, false)
                    .unwrap_or(Value::Null),
            },
            Expr::Function { name, args } => self.call(name, args, scope),
            Expr::Member { object, field } => member(self.computed(object, scope), field),
            Expr::Index { object, index } => {
                let object = self.computed(object, scope);
                index_value(object, self.computed(index, scope))
            }
            Expr::Unary { op, operand } => {
                let operand = self.computed(operand, scope);
                match op {
                    UnaryOp::Not => Value::Bool(!is_truthy(&operand)),
                    UnaryOp::Negate => Value::Number(-to_number(&operand)),
                }
            }
            // Both sides are evaluated, so every reference is reached as when parsing.
            Expr::Binary { op, left, right } => {
                let left = self.computed(left, scope);
                binary(*op, left, self.computed(right, scope))
            }
            Expr::Ternary {
                condition,
                then,
                otherwise,
            } => {
                let condition = self.computed(condition, scope);
                let then = self.computed(then, scope);
                let otherwise = self.computed(otherwise, scope);
                if is_truthy(&condition) {
                    then
                } else {
                    otherwise
                }
            }
            Expr::Assign { target, value } => {
                self.computed(value, scope);
                self.state.get(target).cloned().unwrap_or(Value::Null)
            }
        }
    }

    /// A component call. In a value position (`checked`) an unknown component is
    /// dropped. In a computed one it stays, with no props, for the error to
    /// point at (spec section 8.4).
    fn component(
        &mut self,
        name: &str,
        args: &[Expr],
        scope: &[(String, Value)],
        checked: bool,
    ) -> Option<Value> {
        let library = self.library;
        let Some(definition) = library.components.get(name) else {
            let message = format!("Unknown component {name}");
            self.report(ErrorCode::UnknownComponent, name, "", message);
            if checked {
                return None;
            }
            for arg in args {
                self.computed(arg, scope);
            }
            return Some(component_value(name, BTreeMap::new()));
        };
        let mut props = BTreeMap::new();
        for (param, arg) in definition.props.iter().zip(args) {
            let value = if checked {
                self.value_node(arg, scope)
                    .map_or(Value::Null, Node::into_value)
            } else {
                self.computed(arg, scope)
            };
            if value != Value::Null {
                props.insert(param.name.clone(), value);
            }
        }
        Some(component_value(name, props))
    }

    /// An `@` call, or `Action(...)`.
    fn call(&mut self, name: &str, args: &[Expr], scope: &[(String, Value)]) -> Value {
        if name == "Each" {
            return self.each(args, scope);
        }
        if name == "Action" {
            // shortcut: actions are null until the next commit builds them.
            return Value::Null;
        }
        if BUILTIN_FUNCTIONS.contains(&name) {
            let values: Vec<Value> = args.iter().map(|arg| self.computed(arg, scope)).collect();
            // shortcut: a built-in the stand-in table lacks is null; #268 fills the table.
            return call_builtin(name, &values).unwrap_or(Value::Null);
        }
        let (functions, library) = (self.functions, self.library);
        if let (Some(function), Some(callable)) = (functions.get(name), library.functions.get(name))
        {
            let mut named = BTreeMap::new();
            for (param, arg) in callable.params.iter().zip(args) {
                named.insert(param.name.clone(), self.computed(arg, scope));
            }
            return function(&named).unwrap_or(Value::Null);
        }
        let message = format!("Unknown function @{name}");
        self.report(ErrorCode::UnknownFunction, name, "", message);
        Value::Null
    }

    /// `@Each(array, varName, template)` (spec section 3.5).
    fn each(&mut self, args: &[Expr], scope: &[(String, Value)]) -> Value {
        let (Some(array), Some(variable), Some(template)) =
            (args.first(), args.get(1), args.get(2))
        else {
            return Value::Array(Vec::new());
        };
        let items = match self.computed(array, scope) {
            Value::Array(items) => items,
            _ => Vec::new(),
        };
        let (Expr::Reference(variable) | Expr::String(variable)) = variable else {
            return Value::Array(Vec::new());
        };
        let mut inner = scope.to_vec();
        if items.is_empty() {
            // Evaluated once anyway, so the template's references are reached.
            inner.push((variable.clone(), Value::Null));
            self.computed(template, &inner);
            return Value::Array(Vec::new());
        }
        let mut results = Vec::new();
        for item in items {
            inner.push((variable.clone(), item));
            results.push(self.computed(template, &inner));
            inner.pop();
        }
        Value::Array(results)
    }
}

fn component_value(name: &str, props: BTreeMap<String, Value>) -> Value {
    Value::Component(Box::new(ComponentValue {
        type_name: name.to_string(),
        props,
        statement_id: None,
    }))
}

/// Spec section 3.2.
fn binary(op: BinaryOp, left: Value, right: Value) -> Value {
    let numbers = |left: &Value, right: &Value| (to_number(left), to_number(right));
    match op {
        BinaryOp::Or => {
            if is_truthy(&left) {
                left
            } else {
                right
            }
        }
        BinaryOp::And => {
            if is_truthy(&left) {
                right
            } else {
                left
            }
        }
        BinaryOp::Equal => Value::Bool(loosely_equal(&left, &right)),
        BinaryOp::NotEqual => Value::Bool(!loosely_equal(&left, &right)),
        BinaryOp::Greater => Value::Bool(to_number(&left) > to_number(&right)),
        BinaryOp::Less => Value::Bool(to_number(&left) < to_number(&right)),
        BinaryOp::GreaterOrEqual => Value::Bool(to_number(&left) >= to_number(&right)),
        BinaryOp::LessOrEqual => Value::Bool(to_number(&left) <= to_number(&right)),
        BinaryOp::Add => {
            if matches!(left, Value::String(_)) || matches!(right, Value::String(_)) {
                Value::String(to_display_string(&left) + &to_display_string(&right))
            } else {
                Value::Number(to_number(&left) + to_number(&right))
            }
        }
        BinaryOp::Subtract => Value::Number(to_number(&left) - to_number(&right)),
        BinaryOp::Multiply => Value::Number(to_number(&left) * to_number(&right)),
        BinaryOp::Divide | BinaryOp::Remainder => {
            let (dividend, divisor) = numbers(&left, &right);
            if divisor == 0.0 {
                Value::Number(0.0)
            } else if op == BinaryOp::Divide {
                Value::Number(dividend / divisor)
            } else {
                Value::Number(dividend % divisor)
            }
        }
    }
}

/// Spec section 3.3.
fn member(object: Value, field: &str) -> Value {
    match object {
        Value::Object(mut map) => map.remove(field).unwrap_or(Value::Null),
        Value::Array(items) if field == "length" => Value::Number(items.len() as f64),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| match item {
                    Value::Object(mut map) => map.remove(field).unwrap_or(Value::Null),
                    // A digit field reads an element of a nested array, as JavaScript's `[1, 2]["0"]`.
                    Value::Array(inner) => field
                        .parse::<usize>()
                        .ok()
                        .and_then(|position| inner.into_iter().nth(position))
                        .unwrap_or(Value::Null),
                    _ => Value::Null,
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn index_value(object: Value, index: Value) -> Value {
    match (object, &index) {
        (Value::Array(items), Value::Number(position))
            if *position >= 0.0 && position.fract() == 0.0 =>
        {
            items
                .into_iter()
                .nth(*position as usize)
                .unwrap_or(Value::Null)
        }
        (Value::Object(mut map), Value::String(_) | Value::Number(_)) => map
            .remove(&to_display_string(&index))
            .unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::library::tests::fixture_library;

    pub(crate) fn program(statements: Vec<(&str, Expr)>) -> Program {
        Program {
            statements: statements
                .into_iter()
                .map(|(name, value)| Statement {
                    name: name.to_string(),
                    value,
                    source: 0..0,
                    implicitly_closed: false,
                })
                .collect(),
            incomplete: false,
        }
    }

    pub(crate) fn call(name: &str, args: Vec<Expr>) -> Expr {
        Expr::Component {
            name: name.to_string(),
            args,
        }
    }

    pub(crate) fn function(name: &str, args: Vec<Expr>) -> Expr {
        Expr::Function {
            name: name.to_string(),
            args,
        }
    }

    pub(crate) fn reference(name: &str) -> Expr {
        Expr::Reference(name.to_string())
    }

    pub(crate) fn state(name: &str) -> Expr {
        Expr::State(name.to_string())
    }

    pub(crate) fn text(value: &str) -> Expr {
        Expr::String(value.to_string())
    }

    pub(crate) fn binary(op: BinaryOp, left: Expr, right: Expr) -> Expr {
        Expr::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    pub(crate) fn run(statements: Vec<(&str, Expr)>) -> Evaluation {
        let mut functions = CustomFunctions::new();
        let upper: CustomFunction = Box::new(|args| match args.get("text") {
            Some(Value::String(text)) => Ok(Value::String(text.to_uppercase())),
            _ => Err("not a string".into()),
        });
        functions.insert("Upper".into(), upper);
        evaluate(&program(statements), &fixture_library(), &functions)
    }

    pub(crate) fn codes(evaluation: &Evaluation) -> Vec<(&'static str, Option<&str>)> {
        evaluation
            .errors
            .iter()
            .map(|error| (error.code.as_str(), error.statement_id.as_deref()))
            .collect()
    }

    fn props(value: &Value) -> &BTreeMap<String, Value> {
        match value {
            Value::Component(component) => &component.props,
            other => panic!("not a component: {other:?}"),
        }
    }

    /// The `data` of the first Col of `root = Stack([Table([Col("c", data)])])`.
    fn column(data: Expr) -> Value {
        let evaluation = run(vec![(
            "root",
            call(
                "Stack",
                vec![Expr::Array(vec![call(
                    "Table",
                    vec![Expr::Array(vec![call("Col", vec![text("c"), data])])],
                )])],
            ),
        )]);
        assert_eq!(codes(&evaluation), []);
        let root = evaluation.root.expect("renders");
        let Some(Value::Array(children)) = props(&root).get("children") else {
            panic!("no children");
        };
        let Some(Value::Array(columns)) = props(&children[0]).get("columns") else {
            panic!("no columns");
        };
        props(&columns[0])
            .get("data")
            .cloned()
            .unwrap_or(Value::Null)
    }

    #[test]
    fn entry_is_root_or_the_first_root_component_call() {
        let evaluation = run(vec![
            (
                "root",
                call("Stack", vec![Expr::Array(vec![reference("t")])]),
            ),
            ("t", call("Text", vec![text("Hi")])),
        ]);
        assert_eq!(codes(&evaluation), []);
        let root = evaluation.root.expect("renders");
        let Value::Component(component) = &root else {
            panic!("not a component");
        };
        assert_eq!(component.statement_id.as_deref(), Some("root"));
        let Some(Value::Array(children)) = component.props.get("children") else {
            panic!("no children");
        };
        let Value::Component(child) = &children[0] else {
            panic!("child is not a component");
        };
        assert_eq!(child.statement_id.as_deref(), Some("t"));

        let fallback = run(vec![
            ("$tab", text("a")),
            ("title", call("Text", vec![text("Orders")])),
            (
                "page",
                call("Stack", vec![Expr::Array(vec![reference("title")])]),
            ),
        ]);
        assert!(fallback.root.is_some());
        assert_eq!(codes(&fallback), [("no-root", Some("page"))]);
        assert!(fallback.errors[0].warning);
        assert!(fallback.orphans.is_empty());

        let no_entry = run(vec![("title", call("Text", vec![text("Orders")]))]);
        assert!(no_entry.root.is_none());
        assert_eq!(codes(&no_entry), [("no-root", None)]);
        assert!(!no_entry.errors[0].warning);
        assert!(no_entry.orphans.is_empty());

        let not_component = run(vec![("root", text("hello"))]);
        assert!(not_component.root.is_none());
        assert_eq!(codes(&not_component), [("no-root", Some("root"))]);
    }

    #[test]
    fn ternary_root_picks_a_component_and_reaches_both_branches() {
        let ternary = Expr::Ternary {
            condition: Box::new(state("$dark")),
            then: Box::new(reference("darkPage")),
            otherwise: Box::new(reference("lightPage")),
        };
        let evaluation = run(vec![
            ("$dark", Expr::Bool(false)),
            ("root", ternary),
            ("darkPage", call("Card", vec![text("Dark")])),
            ("lightPage", call("Card", vec![text("Light")])),
        ]);
        assert_eq!(codes(&evaluation), []);
        assert!(evaluation.orphans.is_empty());
        let root = evaluation.root.expect("renders");
        assert_eq!(props(&root)["title"], Value::String("Light".into()));

        let empty = run(vec![(
            "root",
            Expr::Ternary {
                condition: Box::new(Expr::Bool(false)),
                then: Box::new(call("Card", vec![text("A")])),
                otherwise: Box::new(Expr::Null),
            },
        )]);
        assert!(empty.root.is_none());
        assert_eq!(empty.errors[0].source, ErrorSource::Runtime);
    }

    #[test]
    fn references_cycles_orphans_and_duplicates() {
        let cycle = run(vec![
            (
                "root",
                call("Stack", vec![Expr::Array(vec![reference("a")])]),
            ),
            (
                "a",
                call("Card", vec![text("A"), Expr::Array(vec![reference("b")])]),
            ),
            (
                "b",
                call("Card", vec![text("B"), Expr::Array(vec![reference("a")])]),
            ),
            ("unused", call("Text", vec![text("x")])),
        ]);
        assert_eq!(cycle.unresolved, ["a"]);
        assert_eq!(cycle.orphans, ["unused"]);

        let duplicate = run(vec![
            (
                "root",
                call("Stack", vec![Expr::Array(vec![reference("t")])]),
            ),
            ("t", call("Text", vec![text("first")])),
            ("t", call("Text", vec![text("second")])),
        ]);
        let root = duplicate.root.expect("renders");
        let Some(Value::Array(children)) = props(&root).get("children") else {
            panic!("no children");
        };
        assert_eq!(props(&children[0])["text"], Value::String("second".into()));

        let unresolved_root = run(vec![
            ("root", reference("main")),
            ("other", call("Stack", vec![Expr::Array(vec![])])),
        ]);
        assert!(unresolved_root.root.is_none());
        assert_eq!(unresolved_root.unresolved, ["main"]);
        assert_eq!(unresolved_root.orphans, ["other"]);
        assert_eq!(codes(&unresolved_root), [("no-root", Some("root"))]);
    }

    #[test]
    fn operators_coerce_values() {
        use BinaryOp::*;
        let number = Expr::Number;
        let data = column(Expr::Array(vec![
            binary(Multiply, text("5"), number(2.0)),
            binary(Add, Expr::Bool(true), number(1.0)),
            binary(Add, text("a"), Expr::Null),
            binary(Equal, number(5.0), text("5")),
            binary(Equal, Expr::Null, number(0.0)),
            binary(Divide, number(7.0), number(0.0)),
            binary(Remainder, number(7.0), number(0.0)),
            binary(Add, binary(Add, number(1.0), number(2.0)), text("x")),
            binary(Or, state("$u"), text("fallback")),
            binary(And, number(0.0), text("no")),
            Expr::Unary {
                op: UnaryOp::Not,
                operand: Box::new(number(0.0)),
            },
            Expr::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(text("3")),
            },
            binary(GreaterOrEqual, number(3.0), text("3")),
            reference("missing"),
        ]));
        let expected = [
            Value::Number(10.0),
            Value::Number(2.0),
            Value::String("a".into()),
            Value::Bool(true),
            Value::Bool(false),
            Value::Number(0.0),
            Value::Number(0.0),
            Value::String("3x".into()),
            Value::String("fallback".into()),
            Value::Number(0.0),
            Value::Bool(true),
            Value::Number(-3.0),
            Value::Bool(true),
        ];
        assert_eq!(data, Value::Array(expected.to_vec()));
    }

    #[test]
    fn member_access_plucks_and_indexes() {
        let row = |name: &str, n: Option<f64>| {
            let mut entries = vec![("name".to_string(), text(name))];
            if let Some(n) = n {
                entries.push(("n".to_string(), Expr::Number(n)));
            }
            Expr::Object(entries)
        };
        let rows = Expr::Array(vec![row("a", Some(1.0)), row("b", None)]);
        let field = |object: Expr, field: &str| Expr::Member {
            object: Box::new(object),
            field: field.to_string(),
        };
        let index = |object: Expr, index: Expr| Expr::Index {
            object: Box::new(object),
            index: Box::new(index),
        };
        let object = Expr::Object(vec![("k".to_string(), text("v"))]);
        let data = column(Expr::Array(vec![
            field(rows.clone(), "name"),
            field(rows.clone(), "n"),
            field(rows.clone(), "length"),
            field(index(rows, Expr::Number(1.0)), "name"),
            field(
                Expr::Array(vec![
                    Expr::Array(vec![Expr::Number(1.0), Expr::Number(2.0)]),
                    Expr::Array(vec![Expr::Number(3.0)]),
                ]),
                "0",
            ),
            index(object.clone(), text("k")),
            field(Expr::Null, "field"),
            index(object, Expr::Null),
        ]));
        let strings = |values: &[&str]| {
            Value::Array(
                values
                    .iter()
                    .map(|value| Value::String(value.to_string()))
                    .collect(),
            )
        };
        assert_eq!(
            data,
            Value::Array(vec![
                strings(&["a", "b"]),
                Value::Array(vec![Value::Number(1.0), Value::Null]),
                Value::Number(2.0),
                Value::String("b".into()),
                Value::Array(vec![Value::Number(1.0), Value::Number(3.0)]),
                Value::String("v".into()),
                Value::Null,
                Value::Null,
            ])
        );
    }

    #[test]
    fn each_binds_its_variable_and_functions_resolve() {
        let rows = Expr::Array(vec![text("a"), text("b")]);
        let template = binary(BinaryOp::Add, reference("item"), text("!"));
        let data = column(Expr::Array(vec![
            function("Each", vec![rows, text("item"), template]),
            function("Each", vec![Expr::Null, text("item"), reference("item")]),
            function("Upper", vec![text("hi")]),
        ]));
        assert_eq!(
            data,
            Value::Array(vec![
                Value::Array(vec![Value::String("a!".into()), Value::String("b!".into())]),
                Value::Array(Vec::new()),
                Value::String("HI".into()),
            ])
        );

        let unknown = run(vec![
            (
                "root",
                call("Stack", vec![Expr::Array(vec![reference("t")])]),
            ),
            (
                "t",
                call("Text", vec![function("Nope", vec![Expr::Number(1.0)])]),
            ),
        ]);
        assert_eq!(codes(&unknown), [("unknown-function", Some("t"))]);
    }

    #[test]
    fn reserved_calls_and_unknown_components() {
        let query = || call("Query", vec![text("listTickets")]);
        let evaluation = run(vec![(
            "root",
            call(
                "Stack",
                vec![Expr::Array(vec![
                    call("Text", vec![text("a")]),
                    query(),
                    call("Chart", vec![Expr::Number(1.0)]),
                    Expr::Null,
                    reference("missing"),
                    call("Text", vec![binary(BinaryOp::Equal, query(), Expr::Null)]),
                ])],
            ),
        )]);
        assert_eq!(
            codes(&evaluation),
            [
                ("inline-reserved", Some("root")),
                ("unknown-component", Some("root"))
            ]
        );
        let root = evaluation.root.expect("renders");
        let Some(Value::Array(children)) = props(&root).get("children") else {
            panic!("no children");
        };
        assert_eq!(children.len(), 3);
        assert_eq!(children[1], Value::Null);
        assert_eq!(evaluation.unresolved, ["missing"]);
    }
}
