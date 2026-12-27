//! Evaluates a program against a library into the tree at stream end (spec
//! sections 2, 3, 5 and 8). Nothing runs: a query reads its defaults, a
//! mutation is idle, and actions are values.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ast::{BinaryOp, Expr, Program, Statement, UnaryOp};
use crate::builtins::call_builtin;
use crate::coerce::{is_truthy, loosely_equal, to_display_string, to_number};
use serde_json::Value as Json;

use crate::library::{Callable, Library, enum_values, value_from_json};
use crate::value::{ActionCall, ComponentValue, Value};

/// A custom function's implementation. It receives its arguments keyed by the
/// names of its `params` (prompt.md, section 2.5).
pub type CustomFunction = Box<dyn Fn(&BTreeMap<String, Value>) -> Result<Value, String>>;
pub type CustomFunctions = HashMap<String, CustomFunction>;

const BUILTIN_FUNCTIONS: [&str; 14] = [
    "Count", "First", "Last", "Sum", "Avg", "Min", "Max", "Filter", "Sort", "Round", "Abs",
    "Floor", "Ceil", "Each",
];
const BUILTIN_ACTIONS: [&str; 6] = ["Action", "Set", "Reset", "Run", "ToAssistant", "OpenUrl"];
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

/// Choices the spec leaves to the client.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// The spec drops an unknown component from its parent (section 8.4). With this on it
    /// stays in the tree, with its arguments in `ComponentValue::unknown_arguments`, so a
    /// client can show where it was. It is reported either way, once.
    pub keep_unknown_components: bool,
}

pub fn evaluate(program: &Program, library: &Library, functions: &CustomFunctions) -> Evaluation {
    evaluate_with(program, library, functions, Options::default())
}

pub fn evaluate_with(
    program: &Program,
    library: &Library,
    functions: &CustomFunctions,
    options: Options,
) -> Evaluation {
    let statements = statement_table(program);
    let mut evaluator = Evaluator::new(&statements, library, functions, options);
    evaluator.declare_state(&statements);

    let entry = pick_entry(&statements, library);
    let root = entry.and_then(|(entry, fallback)| evaluator.evaluate_entry(entry, fallback));
    evaluator.reach_data_statements(&statements);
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

pub(crate) fn children(expr: &Expr) -> Vec<&Expr> {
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
    /// A state default is evaluated before the client exists: custom functions,
    /// actions, and query and mutation results are null (spec section 5.1).
    for_state_default: bool,
    options: Options,
}

impl<'a> Evaluator<'a> {
    fn new(
        statements: &[&'a Statement],
        library: &'a Library,
        functions: &'a CustomFunctions,
        options: Options,
    ) -> Self {
        Self {
            library,
            functions,
            options,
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
            for_state_default: false,
        }
    }

    /// Evaluates the state defaults in order, each reading the defaults before
    /// it, then declares every other `$name` with the default null.
    fn declare_state(&mut self, statements: &[&'a Statement]) {
        let mut names = Vec::new();
        for statement in statements {
            collect_state_names(&statement.value, &mut names);
            if kind_of(statement) != Kind::State {
                continue;
            }
            let mut defaults =
                Evaluator::new(statements, self.library, self.functions, self.options);
            defaults.for_state_default = true;
            defaults.state = self.state.clone();
            let client_only = defaults.reaches(&statement.value, &mut Vec::new(), &|expr| {
                matches!(expr, Expr::Function { name, .. } if !BUILTIN_FUNCTIONS.contains(&name.as_str()))
                    || matches!(expr, Expr::Component { name, .. } if name == "Action")
            });
            let value = defaults.in_statement(&statement.name, |this| {
                this.value_node(&statement.value, &[])
                    .map_or(Value::Null, Node::into_value)
            });
            let value = if client_only { Value::Null } else { value };
            self.errors.extend(
                defaults
                    .errors
                    .into_iter()
                    .filter(|error| error.statement_id.as_ref() == Some(&statement.name)),
            );
            self.unresolved.extend(defaults.unresolved);
            self.reached.extend(defaults.reached);
            self.state.insert(statement.name.clone(), value);
        }
        for name in names {
            self.state.entry(name).or_insert(Value::Null);
        }
    }

    /// Evaluates the arguments of query and mutation statements, so the
    /// statements they reference are reached, and reports query cycles.
    fn reach_data_statements(&mut self, statements: &[&'a Statement]) {
        let mut queries = Vec::new();
        for statement in statements {
            let kind = kind_of(statement);
            let Expr::Component { args, .. } = &statement.value else {
                continue;
            };
            if kind == Kind::Query {
                self.reference_value(&statement.name, &[]);
                let mut reads = Vec::new();
                for arg in args.iter().take(2) {
                    self.query_reads(arg, &mut Vec::new(), &mut reads);
                }
                queries.push((statement.name.as_str(), reads));
            } else if kind != Kind::Mutation {
                continue;
            }
            self.in_statement(&statement.name, |this| {
                for (index, arg) in args.iter().enumerate() {
                    if kind == Kind::Mutation || index != 2 {
                        this.computed(arg, &[]);
                    }
                }
            });
        }
        for cycle in query_cycles(&queries) {
            let previous = self.statement_id.replace(cycle[0].to_string());
            let message = format!(
                "Queries {} read each other's results, so none of them can run first",
                cycle.join(", ")
            );
            self.report(ErrorCode::QueryCycle, "Query", "", message);
            self.statement_id = previous;
        }
    }

    /// The queries whose results an expression reads, through references.
    fn query_reads(&self, expr: &Expr, seen: &mut Vec<String>, reads: &mut Vec<String>) {
        if let Expr::Reference(name) = expr {
            if seen.contains(name) {
                return;
            }
            seen.push(name.clone());
            match self.statements.get(name.as_str()) {
                Some(statement) if kind_of(statement) == Kind::Query => reads.push(name.clone()),
                Some(statement) if kind_of(statement) == Kind::Value => {
                    self.query_reads(&statement.value, seen, reads)
                }
                _ => {}
            }
            return;
        }
        for child in children(expr) {
            self.query_reads(child, seen, reads);
        }
    }

    fn evaluate_entry(&mut self, entry: &Statement, fallback: bool) -> Option<Value> {
        let node = self.in_statement(&entry.name, |this| this.value_node(&entry.value, &[]));
        // An expression such as `$dark ? a : b` picks its component at runtime.
        let runtime_entry = matches!(node, Some(Node::Dynamic(_)))
            && self.reaches(&entry.value, &mut Vec::new(), &is_component_call);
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

    /// Whether `expr`, or a statement it references, has a part that matches.
    fn reaches(
        &self,
        expr: &Expr,
        seen: &mut Vec<String>,
        matches: &dyn Fn(&Expr) -> bool,
    ) -> bool {
        if matches(expr) {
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
                .is_some_and(|statement| self.reaches(&statement.value, seen, matches));
        }
        children(expr)
            .into_iter()
            .any(|child| self.reaches(child, seen, matches))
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
            hint: self.hint(code, component),
            warning: false,
        });
    }

    /// A short signature, or the available names for an unknown one (spec section 8.3).
    fn hint(&self, code: ErrorCode, name: &str) -> Option<String> {
        let library = self.library;
        let sorted = |names: Vec<&str>| {
            let mut names = names;
            names.sort_unstable();
            names.join(", ")
        };
        match code {
            ErrorCode::UnknownComponent => Some(format!(
                "Available components: {}",
                sorted(library.components.keys().map(String::as_str).collect())
            )),
            ErrorCode::UnknownFunction => {
                let mut names: Vec<&str> = BUILTIN_FUNCTIONS.to_vec();
                names.extend(library.functions.keys().map(String::as_str));
                names.extend(library.actions.keys().map(String::as_str));
                Some(format!("Available functions: {}", sorted(names)))
            }
            ErrorCode::MissingRequired
            | ErrorCode::NullRequired
            | ErrorCode::TypeMismatch
            | ErrorCode::ExcessArgs => {
                let params = match library.components.get(name) {
                    Some(component) => &component.props,
                    None => {
                        &library
                            .functions
                            .get(name)
                            .or_else(|| library.actions.get(name))?
                            .params
                    }
                };
                let params: Vec<String> = params
                    .iter()
                    .map(|param| format!("{}{}", param.name, if param.required { "*" } else { "" }))
                    .collect();
                Some(format!(
                    "Signature: {name}({}). * marks required",
                    params.join(", ")
                ))
            }
            _ => None,
        }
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
            Kind::Query | Kind::Mutation if this.for_state_default => Value::Null,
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
            let keep = self.options.keep_unknown_components;
            if checked && !keep {
                return None;
            }
            let mut arguments = Vec::new();
            for arg in args {
                let value = if checked {
                    self.value_node(arg, scope).map(Node::into_value)
                } else {
                    Some(self.computed(arg, scope))
                };
                arguments.extend(value);
            }
            let mut unknown = component_value(name, BTreeMap::new());
            if let Value::Component(component) = &mut unknown {
                component.unknown_arguments = keep.then_some(arguments);
            }
            return Some(unknown);
        };
        let mut props = BTreeMap::new();
        let mut null_required = Vec::new();
        let mut drop_component = false;
        for (param, arg) in definition.props.iter().zip(args) {
            let binding = match arg {
                Expr::State(target) | Expr::Assign { target, .. } if param.bindable => {
                    Some(Value::Binding(target.clone()))
                }
                _ => None,
            };
            if !checked {
                let value = binding.unwrap_or_else(|| self.computed(arg, scope));
                props.insert(param.name.clone(), value);
                continue;
            }
            // An unresolved reference or a dropped component is null here.
            let node = match binding {
                Some(binding) => Node::Dynamic(binding),
                None => self
                    .value_node(arg, scope)
                    .unwrap_or(Node::Data(Value::Null)),
            };
            if param.required && node == Node::Data(Value::Null) {
                null_required.push(param);
            }
            let path = format!("/{}", param.name);
            let mut issues = Vec::new();
            match validate(library, node, &param.schema, &path, &mut issues) {
                Some(node) => {
                    props.insert(param.name.clone(), node.into_value());
                }
                None => match (&param.default, param.required) {
                    (Some(default), _) => {
                        props.insert(param.name.clone(), default.clone());
                    }
                    (None, true) => drop_component = true,
                    (None, false) => {}
                },
            }
            self.report_issues(name, issues);
        }
        if checked {
            if args.len() > definition.props.len() {
                let message = format!(
                    "{name} takes {} arguments, got {}",
                    definition.props.len(),
                    args.len()
                );
                self.report(ErrorCode::ExcessArgs, name, "", message);
            }
            let mut unfilled = Vec::new();
            for (index, param) in definition.props.iter().enumerate() {
                let code = if index >= args.len() {
                    ErrorCode::MissingRequired
                } else if null_required.contains(&param) {
                    ErrorCode::NullRequired
                } else {
                    continue;
                };
                match &param.default {
                    Some(default) => {
                        props.insert(param.name.clone(), default.clone());
                    }
                    None if param.required => unfilled.push((param, code)),
                    None => {}
                }
            }
            for (param, code) in &unfilled {
                let path = format!("/{}", param.name);
                let message = format!("required field \"{path}\" is missing or null");
                self.report(*code, name, &path, message);
            }
            if drop_component || !unfilled.is_empty() {
                return None;
            }
        }
        props.retain(|_, value| *value != Value::Null);
        Some(component_value(name, props))
    }

    fn report_issues(&mut self, component: &str, issues: Vec<Issue>) {
        for issue in issues {
            self.report(issue.code, component, &issue.path, issue.message);
        }
    }

    /// Checks the arguments of a custom function or action against its params
    /// (spec section 3.6). `None` means the call does nothing.
    fn call_arguments(
        &mut self,
        callable: &Callable,
        args: &[Expr],
        scope: &[(String, Value)],
        is_action: bool,
    ) -> Option<BTreeMap<String, Value>> {
        let name = callable.name.as_str();
        if args.len() > callable.params.len() {
            let message = format!(
                "@{name} takes {} arguments, got {}",
                callable.params.len(),
                args.len()
            );
            self.report(ErrorCode::ExcessArgs, name, "", message);
        }
        let errors_before = self.errors.len();
        let mut named = BTreeMap::new();
        let mut invalid = false;
        for (index, param) in callable.params.iter().enumerate() {
            let arg = args.get(index);
            // Literal arguments are checked when parsing, the others when the call runs.
            let literal = arg.is_none_or(|arg| self.is_literal(arg, &mut Vec::new()));
            let value = arg.map_or(Value::Null, |arg| self.computed(arg, scope));
            let path = format!("/{}", param.name);
            if value == Value::Null {
                if let Some(default) = &param.default {
                    named.insert(param.name.clone(), default.clone());
                } else if param.required {
                    if literal {
                        let code = if arg.is_some() {
                            ErrorCode::NullRequired
                        } else {
                            ErrorCode::MissingRequired
                        };
                        let message = format!("required field \"{path}\" is missing or null");
                        self.report(code, name, &path, message);
                    }
                    invalid = true;
                }
                continue;
            }
            let mut issues = Vec::new();
            match validate(
                self.library,
                Node::data(value),
                &param.schema,
                &path,
                &mut issues,
            ) {
                Some(node) => {
                    named.insert(param.name.clone(), node.into_value());
                }
                None => match (&param.default, param.required) {
                    (Some(default), _) => {
                        named.insert(param.name.clone(), default.clone());
                    }
                    (None, true) => invalid = true,
                    (None, false) => {}
                },
            }
            if literal {
                self.report_issues(name, issues);
            } else if !issues.is_empty() {
                let message = issues
                    .iter()
                    .map(|issue| issue.message.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                self.report(ErrorCode::RuntimeError, name, &path, message);
            }
        }
        // An action never runs with a value the model did not write.
        if is_action && self.errors.len() > errors_before {
            invalid = true;
        }
        if invalid { None } else { Some(named) }
    }

    /// Made only of literals, arrays, objects, and references to them.
    fn is_literal(&self, expr: &Expr, seen: &mut Vec<String>) -> bool {
        match expr {
            Expr::Null | Expr::Bool(_) | Expr::Number(_) | Expr::String(_) => true,
            Expr::Array(_) | Expr::Object(_) => children(expr)
                .into_iter()
                .all(|child| self.is_literal(child, seen)),
            Expr::Reference(name) => {
                if seen.contains(name) || self.visiting.contains(name) {
                    return false;
                }
                seen.push(name.clone());
                self.statements.get(name.as_str()).is_some_and(|statement| {
                    kind_of(statement) == Kind::Value && self.is_literal(&statement.value, seen)
                })
            }
            _ => false,
        }
    }

    fn call_function(
        &mut self,
        callable: &Callable,
        args: &[Expr],
        scope: &[(String, Value)],
    ) -> Value {
        let name = callable.name.as_str();
        let Some(named) = self.call_arguments(callable, args, scope, false) else {
            return Value::Null;
        };
        let result = match self.functions.get(name) {
            Some(function) => function(&named),
            None => Err(format!("@{name} has no implementation")),
        };
        let message = match result {
            Ok(value) => {
                let Some(returns) = &callable.returns else {
                    return value;
                };
                let mut issues = Vec::new();
                let checked = validate(
                    self.library,
                    Node::data(value.clone()),
                    returns,
                    "",
                    &mut issues,
                );
                if checked.is_some() && issues.is_empty() {
                    return value;
                }
                format!("@{name} returned a value that does not match its returns schema")
            }
            Err(message) => message,
        };
        self.report(ErrorCode::RuntimeError, name, "", message);
        Value::Null
    }

    /// An `@` call, or `Action(...)`.
    fn call(&mut self, name: &str, args: &[Expr], scope: &[(String, Value)]) -> Value {
        if name == "Each" {
            return self.each(args, scope);
        }
        if BUILTIN_FUNCTIONS.contains(&name) {
            let values: Vec<Value> = args.iter().map(|arg| self.computed(arg, scope)).collect();
            // shortcut: a built-in the stand-in table lacks is null; #268 fills the table.
            return call_builtin(name, &values).unwrap_or(Value::Null);
        }
        let library = self.library;
        let is_action = BUILTIN_ACTIONS.contains(&name) || library.actions.contains_key(name);
        if (is_action || library.functions.contains_key(name)) && self.for_state_default {
            return Value::Null;
        }
        if is_action {
            return self.action(name, args, scope);
        }
        if let Some(callable) = library.functions.get(name) {
            return self.call_function(callable, args, scope);
        }
        let message = format!("Unknown function @{name}");
        self.report(ErrorCode::UnknownFunction, name, "", message);
        Value::Null
    }

    /// Every action call is an `Action` of one action, and `Action([...])` joins
    /// them (spec section 6.3). An invalid action is an empty `Action`, which
    /// does nothing.
    fn action(&mut self, name: &str, args: &[Expr], scope: &[(String, Value)]) -> Value {
        let values = |this: &mut Self| -> Vec<Value> {
            args.iter().map(|arg| this.computed(arg, scope)).collect()
        };
        let state_name = |arg: &Expr| match arg {
            Expr::State(target) => Some(Value::String(target.clone())),
            _ => None,
        };
        let action_args = match name {
            "Action" => {
                let mut calls = Vec::new();
                for value in values(self) {
                    collect_actions(value, &mut calls);
                }
                return Value::Action(calls);
            }
            "ToAssistant" => {
                let mut values = values(self);
                values.truncate(2);
                if values.get(1) == Some(&Value::Null) {
                    values.pop();
                }
                if values.is_empty() {
                    values.push(Value::Null);
                }
                Some(values)
            }
            "OpenUrl" => Some(values(self).into_iter().take(1).collect()),
            "Set" => match (args.first().and_then(state_name), args.get(1)) {
                (Some(target), Some(value)) => Some(vec![target, self.computed(value, scope)]),
                (Some(target), None) => Some(vec![target, Value::Null]),
                _ => None,
            },
            "Reset" => Some(args.iter().filter_map(state_name).collect()),
            "Run" => match args.first() {
                Some(Expr::Reference(target)) => {
                    self.reference_value(target, scope);
                    let known = self.statements.contains_key(target.as_str());
                    known.then(|| vec![Value::String(target.clone())])
                }
                _ => None,
            },
            _ => {
                let library = self.library;
                library.actions.get(name).and_then(|callable| {
                    let named = self.call_arguments(callable, args, scope, true)?;
                    Some(
                        callable
                            .params
                            .iter()
                            .map(|param| named.get(&param.name).cloned().unwrap_or(Value::Null))
                            .collect(),
                    )
                })
            }
        };
        Value::Action(
            action_args
                .map(|args| ActionCall {
                    name: name.to_string(),
                    args,
                })
                .into_iter()
                .collect(),
        )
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

impl Node {
    /// A runtime value, checked like a literal: function arguments and results.
    fn data(value: Value) -> Node {
        match value {
            Value::Array(items) => Node::List(items.into_iter().map(Node::data).collect()),
            Value::Object(map) => Node::Map(
                map.into_iter()
                    .map(|(key, value)| (key, Node::data(value)))
                    .collect(),
            ),
            value => Node::Data(value),
        }
    }
}

struct Issue {
    code: ErrorCode,
    path: String,
    message: String,
}

fn mismatch(issues: &mut Vec<Issue>, path: &str, expected: &str) -> Option<Node> {
    issues.push(Issue {
        code: ErrorCode::TypeMismatch,
        path: path.to_string(),
        message: format!("field \"{path}\" expects {expected}"),
    });
    None
}

fn is_composite(schema: &Json) -> bool {
    ["$ref", "anyOf", "oneOf", "allOf"]
        .iter()
        .any(|key| schema.get(key).is_some())
}

/// Checks a value in a value position against its schema (spec sections 8.2
/// and 8.4), reporting every violation. `None` means the value is invalid.
/// Invalid array items are left out, and an invalid object field takes its
/// default, is left out, or makes the object invalid when it is required.
// Follows `validateSchemaValue` in the reference's `parser/validation.ts`.
fn validate(
    library: &Library,
    node: Node,
    schema: &Json,
    path: &str,
    issues: &mut Vec<Issue>,
) -> Option<Node> {
    if !schema.is_object() {
        return Some(node);
    }
    let leaf_type = schema.get("type").and_then(Json::as_str);
    match &node {
        Node::Dynamic(_) | Node::Data(Value::Null) => return Some(node),
        Node::Data(Value::Component(_) | Value::Action(_) | Value::Binding(_)) => {
            // Only the position of a component is checked here: its own props already were.
            let data_slot =
                !is_composite(schema) && (leaf_type.is_some() || enum_values(schema).is_some());
            return if data_slot && is_kept_unknown(&node) {
                // Already reported as unknown; a second error about its place adds nothing.
                None
            } else if data_slot {
                mismatch(issues, path, leaf_type.unwrap_or("a literal value"))
            } else {
                Some(node)
            };
        }
        _ => {}
    }
    if is_composite(schema) {
        return if library.is_component_slot(schema) {
            mismatch(issues, path, "a component")
        } else {
            Some(node)
        };
    }
    match (leaf_type, node) {
        (Some("array"), Node::List(items)) => {
            let Some(item_schema) = schema.get("items").filter(|items| items.is_object()) else {
                return without_unknown(Node::List(items));
            };
            // A string shorthand marks a list read by position, so an invalid item holds its place.
            let keeps_positions = shorthand(item_schema) == Some("string");
            let items = items
                .into_iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    validate(
                        library,
                        item,
                        item_schema,
                        &format!("{path}/{index}"),
                        issues,
                    )
                    .or_else(|| keeps_positions.then_some(Node::Data(Value::Null)))
                })
                .collect();
            Some(Node::List(items))
        }
        (Some("array"), _) => mismatch(issues, path, "array"),
        (Some("object"), Node::Map(entries)) => {
            validate_object(library, entries, schema, path, issues)
        }
        (Some("object"), node @ Node::Data(Value::String(_)))
            if shorthand(schema) == Some("string") =>
        {
            Some(node)
        }
        // The host maps these cells by position, so a dropped one must not shift the rest.
        (Some("object"), Node::List(items)) if shorthand(schema) == Some("array") => {
            Some(Node::List(
                items
                    .into_iter()
                    .map(|item| without_unknown(item).unwrap_or(Node::Data(Value::Null)))
                    .collect(),
            ))
        }
        (Some("object"), _) => mismatch(issues, path, "object"),
        (_, node) => {
            if let Some(allowed) = enum_values(schema) {
                if let Node::Data(value @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) =
                    &node
                    && !allowed.contains(value)
                {
                    return mismatch(issues, path, "one of its enum values");
                }
                return Some(node);
            }
            let matches = match (leaf_type, &node) {
                (Some("string"), Node::Data(Value::String(_)))
                | (Some("number" | "integer"), Node::Data(Value::Number(_)))
                | (Some("boolean"), Node::Data(Value::Bool(_))) => true,
                (Some("string" | "number" | "integer" | "boolean"), _) => false,
                _ => true,
            };
            if matches {
                Some(node)
            } else {
                mismatch(issues, path, leaf_type.unwrap_or_default())
            }
        }
    }
}

/// The other JSON type a schema's `x-shorthand` lets stand for an object. The host expands it.
fn shorthand(schema: &Json) -> Option<&str> {
    schema.get("x-shorthand").and_then(Json::as_str)
}

fn is_kept_unknown(node: &Node) -> bool {
    matches!(node, Node::Data(Value::Component(component)) if component.unknown_arguments.is_some())
}

/// A kept unknown component only has a place in a component slot. Anywhere else it is what
/// it would be without `keep_unknown_components`: left out of a list, null in an object.
fn without_unknown(node: Node) -> Option<Node> {
    match node {
        node if is_kept_unknown(&node) => None,
        Node::List(items) => Some(Node::List(
            items.into_iter().filter_map(without_unknown).collect(),
        )),
        Node::Map(entries) => Some(Node::Map(
            entries
                .into_iter()
                .map(|(key, node)| {
                    (
                        key,
                        without_unknown(node).unwrap_or(Node::Data(Value::Null)),
                    )
                })
                .collect(),
        )),
        node => Some(node),
    }
}

fn validate_object(
    library: &Library,
    mut entries: Vec<(String, Node)>,
    schema: &Json,
    path: &str,
    issues: &mut Vec<Issue>,
) -> Option<Node> {
    let properties = schema.get("properties").and_then(Json::as_object);
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Json::as_array)
        .map(|names| names.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();
    let default_of = |key: &str| {
        properties
            .and_then(|properties| properties.get(key))
            .and_then(|property| property.get("default"))
            .map(|default| Node::data(value_from_json(default)))
    };
    let mut invalid = false;
    for key in &required {
        let position = entries.iter().position(|(existing, _)| existing == key);
        let present = position.is_some();
        let null = position
            .and_then(|position| entries.get(position))
            .is_none_or(|(_, node)| *node == Node::Data(Value::Null));
        if !null {
            continue;
        }
        if let Some(default) = default_of(key) {
            entries.retain(|(existing, _)| existing != key);
            entries.push((key.to_string(), default));
            continue;
        }
        let code = if present {
            ErrorCode::NullRequired
        } else {
            ErrorCode::MissingRequired
        };
        let field = format!("{path}/{key}");
        let message = format!("required field \"{field}\" is missing or null");
        issues.push(Issue {
            code,
            path: field,
            message,
        });
        invalid = true;
    }
    let mut checked = Vec::new();
    for (key, node) in entries {
        let Some(property) = properties.and_then(|properties| properties.get(&key)) else {
            let node = without_unknown(node).unwrap_or(Node::Data(Value::Null));
            checked.push((key, node));
            continue;
        };
        match validate(library, node, property, &format!("{path}/{key}"), issues) {
            Some(node) => checked.push((key, node)),
            None => match default_of(&key) {
                Some(default) => checked.push((key, default)),
                None if required.contains(&key.as_str()) => invalid = true,
                None => {}
            },
        }
    }
    if invalid {
        None
    } else {
        Some(Node::Map(checked))
    }
}

fn collect_actions(value: Value, calls: &mut Vec<ActionCall>) {
    match value {
        Value::Action(actions) => calls.extend(actions),
        Value::Array(items) => {
            for item in items {
                collect_actions(item, calls);
            }
        }
        _ => {}
    }
}

/// Queries that read each other's results, each in program order (spec
/// section 6.1).
// Follows `findQueryCycles` in the reference's `parser/parser.ts`.
fn query_cycles<'q>(queries: &[(&'q str, Vec<String>)]) -> Vec<Vec<&'q str>> {
    fn visit<'q>(
        id: &'q str,
        queries: &[(&'q str, Vec<String>)],
        path: &mut Vec<&'q str>,
        done: &mut HashSet<&'q str>,
        cycles: &mut Vec<Vec<&'q str>>,
    ) {
        path.push(id);
        let reads = queries
            .iter()
            .find(|(query, _)| *query == id)
            .map(|(_, reads)| reads.as_slice())
            .unwrap_or_default();
        for read in reads {
            if let Some(start) = path.iter().position(|step| step == read) {
                let mut cycle = path.get(start..).unwrap_or_default().to_vec();
                cycle.sort_by_key(|step| queries.iter().position(|(query, _)| query == step));
                cycles.push(cycle);
            } else if let Some((query, _)) = queries.iter().find(|(query, _)| query == read)
                && !done.contains(query)
            {
                visit(query, queries, path, done, cycles);
            }
        }
        path.pop();
        done.insert(id);
    }
    let mut cycles = Vec::new();
    let mut done = HashSet::new();
    for (query, _) in queries {
        if !done.contains(query) {
            visit(query, queries, &mut Vec::new(), &mut done, &mut cycles);
        }
    }
    cycles
}

fn component_value(name: &str, props: BTreeMap<String, Value>) -> Value {
    Value::Component(Box::new(ComponentValue {
        type_name: name.to_string(),
        props,
        statement_id: None,
        unknown_arguments: None,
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

    fn run_keeping_unknown(statements: Vec<(&str, Expr)>) -> Evaluation {
        evaluate_with(
            &program(statements),
            &fixture_library(),
            &CustomFunctions::new(),
            Options {
                keep_unknown_components: true,
            },
        )
    }

    fn unknown_arguments(value: &Value) -> Option<&Vec<Value>> {
        match value {
            Value::Component(component) => component.unknown_arguments.as_ref(),
            _ => None,
        }
    }

    #[test]
    fn an_unknown_component_is_dropped_unless_asked_to_keep_it() {
        let statements = || {
            vec![(
                "root",
                stack(vec![
                    call("Text", vec![text("a")]),
                    call("Chart", vec![call("Text", vec![text("inside")])]),
                ]),
            )]
        };
        let dropped = run(statements());
        assert_eq!(children_of(&dropped).len(), 1);
        assert_eq!(codes(&dropped), [("unknown-component", Some("root"))]);

        let kept = run_keeping_unknown(statements());
        let children = children_of(&kept);
        assert_eq!(children.len(), 2);
        assert_eq!(codes(&kept), [("unknown-component", Some("root"))]);
        let Value::Component(chart) = &children[1] else {
            panic!("not a component: {:?}", children[1]);
        };
        assert_eq!(chart.type_name, "Chart");
        assert!(chart.props.is_empty());
        let arguments = chart.unknown_arguments.as_ref().expect("kept arguments");
        assert!(matches!(
            arguments.as_slice(),
            [Value::Component(inside)] if inside.type_name == "Text"
        ));
        assert_eq!(unknown_arguments(&children[0]), None);
    }

    #[test]
    fn a_kept_unknown_component_can_be_the_root_and_holds_its_arguments() {
        let statements = || {
            vec![(
                "root",
                call(
                    "Chart",
                    vec![
                        text("literal"),
                        Expr::Array(vec![call("Text", vec![text("a")]), reference("missing")]),
                        call("Chart", vec![call("Text", vec![text("b")])]),
                    ],
                ),
            )]
        };
        assert_eq!(run(statements()).root, None);

        let kept = run_keeping_unknown(statements());
        assert_eq!(
            codes(&kept),
            [
                ("unknown-component", Some("root")),
                ("unknown-component", Some("root"))
            ]
        );
        let root = kept.root.expect("the unknown root is kept");
        let arguments = unknown_arguments(&root).expect("arguments");
        assert_eq!(arguments.len(), 3);
        assert_eq!(arguments[0], Value::String("literal".into()));
        assert!(matches!(&arguments[1], Value::Array(items) if items.len() == 1));
        assert_eq!(kept.unresolved, ["missing"]);
    }

    #[test]
    fn a_kept_unknown_component_used_twice_is_reported_once() {
        let kept = run_keeping_unknown(vec![
            (
                "root",
                stack(vec![reference("mystery"), reference("mystery")]),
            ),
            ("mystery", call("Chart", vec![])),
        ]);
        assert_eq!(children_of(&kept).len(), 2);
        assert_eq!(codes(&kept), [("unknown-component", Some("mystery"))]);
    }

    fn stack(children: Vec<Expr>) -> Expr {
        call("Stack", vec![Expr::Array(children)])
    }

    fn children_of(evaluation: &Evaluation) -> Vec<Value> {
        let root = evaluation.root.as_ref().expect("renders");
        match props(root).get("children") {
            Some(Value::Array(children)) => children.clone(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn required_props_and_error_objects() {
        let evaluation = run(vec![
            (
                "root",
                stack(vec![
                    call("Text", vec![text("a")]),
                    reference("chart"),
                    reference("bad"),
                ]),
            ),
            ("chart", call("Metric", vec![text("Revenue")])),
            ("bad", call("Text", vec![Expr::Null])),
        ]);
        assert_eq!(
            codes(&evaluation),
            [
                ("missing-required", Some("chart")),
                ("null-required", Some("bad"))
            ]
        );
        assert_eq!(children_of(&evaluation).len(), 1);
        let error = &evaluation.errors[0];
        assert_eq!(error.source, ErrorSource::Parser);
        assert_eq!(error.component.as_deref(), Some("Metric"));
        assert_eq!(error.path.as_deref(), Some("/value"));
        assert_eq!(
            error.hint.as_deref(),
            Some("Signature: Metric(label*, value*). * marks required")
        );
    }

    #[test]
    fn invalid_props_are_removed_or_drop_the_component() {
        let evaluation = run(vec![
            (
                "root",
                stack(vec![
                    reference("tag"),
                    reference("card"),
                    reference("t"),
                    reference("m"),
                ]),
            ),
            ("tag", call("Tag", vec![text("x"), text("purple")])),
            (
                "card",
                call("Card", vec![text("T"), call("Text", vec![text("a")])]),
            ),
            (
                "t",
                call("Text", vec![text("a"), text("body"), text("extra")]),
            ),
            ("m", call("Metric", vec![text("n"), text("not a number")])),
        ]);
        assert_eq!(
            codes(&evaluation),
            [
                ("type-mismatch", Some("tag")),
                ("type-mismatch", Some("card")),
                ("excess-args", Some("t")),
                ("type-mismatch", Some("m")),
            ]
        );
        let children = children_of(&evaluation);
        assert_eq!(children.len(), 3);
        assert_eq!(props(&children[0]).keys().collect::<Vec<_>>(), ["text"]);
        assert_eq!(props(&children[1]).keys().collect::<Vec<_>>(), ["title"]);
        assert_eq!(props(&children[2]).len(), 2);
    }

    #[test]
    fn component_slots_reject_data() {
        let evaluation = run(vec![
            (
                "root",
                stack(vec![
                    call("Text", vec![text("a")]),
                    text("plain"),
                    Expr::Object(vec![("title".into(), text("x"))]),
                    reference("card"),
                ]),
            ),
            (
                "card",
                call(
                    "Card",
                    vec![
                        text("T"),
                        Expr::Array(vec![call("Text", vec![text("b")]), Expr::Number(5.0)]),
                    ],
                ),
            ),
        ]);
        assert_eq!(
            codes(&evaluation),
            [
                ("type-mismatch", Some("card")),
                ("type-mismatch", Some("root")),
                ("type-mismatch", Some("root")),
            ]
        );
        assert_eq!(evaluation.errors[2].path.as_deref(), Some("/children/2"));
        let children = children_of(&evaluation);
        assert_eq!(children.len(), 2);
        let Some(Value::Array(card_children)) = props(&children[1]).get("children") else {
            panic!("no card children");
        };
        assert_eq!(card_children.len(), 1);
    }

    #[test]
    fn shorthand_values_keep_their_positions() {
        let library = fixture_library();
        let text = |value: &str| Node::Data(Value::String(value.to_string()));
        let null = || Node::Data(Value::Null);
        let unknown = || {
            Node::Data(Value::Component(Box::new(ComponentValue {
                type_name: "Nope".to_string(),
                props: BTreeMap::new(),
                statement_id: None,
                unknown_arguments: Some(Vec::new()),
            })))
        };
        let check = |items: Vec<Node>, item_schema: Json| {
            let mut issues = Vec::new();
            let schema = serde_json::json!({"type": "array", "items": item_schema});
            let node = validate(&library, Node::List(items), &schema, "/p", &mut issues);
            (node, issues.len())
        };

        let columns = check(
            vec![text("a"), Node::Data(Value::Number(1.0)), text("b")],
            serde_json::json!({"type": "object", "x-shorthand": "string"}),
        );
        assert_eq!(
            columns,
            (Some(Node::List(vec![text("a"), null(), text("b")])), 1)
        );

        let rows = check(
            vec![Node::List(vec![unknown(), text("x")])],
            serde_json::json!({"type": "object", "x-shorthand": "array"}),
        );
        let row = Node::List(vec![null(), text("x")]);
        assert_eq!(rows, (Some(Node::List(vec![row])), 0));
    }

    #[test]
    fn runtime_values_are_not_checked_against_the_schema() {
        let evaluation = run(vec![
            ("$n", Expr::Number(3.0)),
            (
                "root",
                stack(vec![
                    call("Text", vec![state("$n")]),
                    call("Metric", vec![text("m"), state("$missing")]),
                ]),
            ),
        ]);
        assert_eq!(codes(&evaluation), []);
        assert_eq!(children_of(&evaluation).len(), 2);
    }

    #[test]
    fn object_props_check_required_fields_and_defaults() {
        let library = Library::from_json(
            r##"{ "root": "Box", "schema": { "properties": { "Box": { "$ref": "#/$defs/Box" } },
                 "$defs": { "Box": { "properties": {
                   "size": { "type": "number", "default": 4 },
                   "style": { "type": "object", "properties": {
                     "color": { "type": "string" }, "width": { "type": "number", "default": 1 } },
                     "required": ["color", "width"] } },
                 "required": ["size"] } } } }"##,
        )
        .expect("loads");
        let functions = CustomFunctions::new();
        let style = |entries: Vec<(&str, Expr)>| {
            Expr::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.to_string(), value))
                    .collect(),
            )
        };
        let evaluation = evaluate(
            &program(vec![(
                "root",
                call(
                    "Box",
                    vec![
                        text("big"),
                        style(vec![("color", text("red")), ("width", text("wide"))]),
                    ],
                ),
            )]),
            &library,
            &functions,
        );
        assert_eq!(
            codes(&evaluation),
            [
                ("type-mismatch", Some("root")),
                ("type-mismatch", Some("root"))
            ]
        );
        let root = evaluation.root.expect("renders");
        assert_eq!(props(&root)["size"], Value::Number(4.0));
        let Value::Object(style_value) = &props(&root)["style"] else {
            panic!("no style");
        };
        assert_eq!(style_value["width"], Value::Number(1.0));

        let missing = evaluate(
            &program(vec![("root", call("Box", vec![Expr::Null, style(vec![])]))]),
            &library,
            &functions,
        );
        assert_eq!(codes(&missing), [("missing-required", Some("root"))]);
        let root = missing.root.expect("renders with defaults");
        assert_eq!(props(&root)["size"], Value::Number(4.0));
        assert!(!props(&root).contains_key("style"));
    }

    #[test]
    fn custom_function_arguments() {
        let input = |name: &str, placeholder: Expr| call("Input", vec![text(name), placeholder]);
        let upper = |args: Vec<Expr>| function("Upper", args);
        let evaluation = run(vec![
            (
                "root",
                stack(vec![
                    reference("a"),
                    reference("b"),
                    reference("c"),
                    reference("d"),
                    reference("e"),
                    reference("f"),
                ]),
            ),
            ("a", input("a", upper(vec![text("x"), text("y")]))),
            ("b", input("b", upper(vec![Expr::Number(3.0)]))),
            ("c", input("c", upper(vec![]))),
            ("d", input("d", upper(vec![state("$unset")]))),
            ("e", input("e", upper(vec![reference("missing")]))),
            (
                "f",
                input(
                    "f",
                    upper(vec![binary(
                        BinaryOp::Add,
                        Expr::Number(1.0),
                        Expr::Number(2.0),
                    )]),
                ),
            ),
        ]);
        assert_eq!(
            codes(&evaluation),
            [
                ("excess-args", Some("a")),
                ("type-mismatch", Some("b")),
                ("missing-required", Some("c")),
                ("runtime-error", Some("f")),
            ]
        );
        assert_eq!(evaluation.errors[3].source, ErrorSource::Runtime);
        let children = children_of(&evaluation);
        assert_eq!(
            props(&children[0])["placeholder"],
            Value::String("X".into())
        );
        for child in &children[1..] {
            assert!(!props(child).contains_key("placeholder"));
        }
        assert_eq!(evaluation.unresolved, ["missing"]);
    }

    #[test]
    fn a_failing_function_reports_a_runtime_error() {
        let library = fixture_library();
        let mut functions = CustomFunctions::new();
        let failing: CustomFunction = Box::new(|_| Err("boom".into()));
        functions.insert("Upper".into(), failing);
        let statements = vec![(
            "root",
            stack(vec![call("Text", vec![function("Upper", vec![text("x")])])]),
        )];
        let evaluation = evaluate(&program(statements.clone()), &library, &functions);
        assert_eq!(codes(&evaluation), [("runtime-error", Some("root"))]);

        let mut functions = CustomFunctions::new();
        let wrong_type: CustomFunction = Box::new(|_| Ok(Value::Number(1.0)));
        functions.insert("Upper".into(), wrong_type);
        let evaluation = evaluate(&program(statements), &library, &functions);
        assert_eq!(codes(&evaluation), [("runtime-error", Some("root"))]);
    }

    fn action_call(name: &str, args: Vec<Value>) -> ActionCall {
        ActionCall {
            name: name.to_string(),
            args,
        }
    }

    fn string(value: &str) -> Value {
        Value::String(value.to_string())
    }

    #[test]
    fn state_defaults_and_auto_declaration() {
        let evaluation = run(vec![
            ("$price", Expr::Number(10.0)),
            (
                "$total",
                binary(BinaryOp::Multiply, state("$price"), state("$later")),
            ),
            (
                "$tax",
                binary(BinaryOp::Multiply, state("$price"), Expr::Number(2.0)),
            ),
            ("$upper", function("Upper", vec![text("x")])),
            (
                "$rows",
                Expr::Member {
                    object: Box::new(reference("tickets")),
                    field: "rows".into(),
                },
            ),
            ("$later", Expr::Number(5.0)),
            (
                "$listed",
                Expr::Array(vec![reference("base"), Expr::Number(1.0)]),
            ),
            ("base", Expr::Number(7.0)),
            (
                "tickets",
                call(
                    "Query",
                    vec![
                        text("listTickets"),
                        Expr::Object(vec![]),
                        Expr::Object(vec![("rows".into(), Expr::Array(vec![]))]),
                    ],
                ),
            ),
            (
                "root",
                stack(vec![call(
                    "Text",
                    vec![Expr::Ternary {
                        condition: Box::new(binary(BinaryOp::Equal, state("$name"), Expr::Null)),
                        then: Box::new(text("anon")),
                        otherwise: Box::new(state("$name")),
                    }],
                )]),
            ),
        ]);
        assert_eq!(codes(&evaluation), []);
        let state = &evaluation.state;
        assert_eq!(state["$price"], Value::Number(10.0));
        assert_eq!(state["$total"], Value::Number(0.0));
        assert_eq!(state["$tax"], Value::Number(20.0));
        assert_eq!(state["$upper"], Value::Null);
        assert_eq!(state["$rows"], Value::Null);
        assert_eq!(state["$later"], Value::Number(5.0));
        assert_eq!(
            state["$listed"],
            Value::Array(vec![Value::Number(7.0), Value::Number(1.0)])
        );
        assert_eq!(state["$name"], Value::Null);
        assert!(evaluation.orphans.is_empty());
        assert_eq!(props(&children_of(&evaluation)[0])["text"], string("anon"));
    }

    #[test]
    fn bindable_props_bind_state() {
        let evaluation = run(vec![
            ("$query", text("")),
            (
                "root",
                stack(vec![
                    reference("search"),
                    call(
                        "Text",
                        vec![binary(BinaryOp::Add, text("You typed: "), state("$query"))],
                    ),
                ]),
            ),
            (
                "search",
                call(
                    "Input",
                    vec![text("search"), state("$query"), state("$query")],
                ),
            ),
        ]);
        assert_eq!(codes(&evaluation), []);
        let children = children_of(&evaluation);
        assert_eq!(
            props(&children[0])["value"],
            Value::Binding("$query".into())
        );
        assert_eq!(props(&children[0]).get("placeholder"), Some(&string("")));
        assert_eq!(props(&children[1])["text"], string("You typed: "));
        assert_eq!(evaluation.state["$query"], string(""));
    }

    #[test]
    fn actions_are_values() {
        let button = |label: &str, action: Expr| call("Button", vec![text(label), action]);
        let evaluation = run(vec![
            ("$n", Expr::Number(1.0)),
            (
                "root",
                stack(vec![
                    reference("go"),
                    reference("ask"),
                    reference("list"),
                    reference("copy"),
                    reference("run"),
                    reference("bad"),
                ]),
            ),
            (
                "go",
                button(
                    "Go",
                    call(
                        "Action",
                        vec![Expr::Array(vec![
                            function(
                                "Set",
                                vec![
                                    state("$n"),
                                    binary(BinaryOp::Add, state("$n"), Expr::Number(1.0)),
                                ],
                            ),
                            function("Reset", vec![state("$n"), state("$m")]),
                            function("OpenUrl", vec![text("https://openui.com")]),
                        ])],
                    ),
                ),
            ),
            ("ask", button("Ask", reference("step"))),
            (
                "step",
                function(
                    "ToAssistant",
                    vec![
                        text("Hi"),
                        Expr::Object(vec![("id".into(), Expr::Number(42.0))]),
                    ],
                ),
            ),
            (
                "list",
                button(
                    "List",
                    Expr::Array(vec![function("ToAssistant", vec![text("a"), Expr::Null])]),
                ),
            ),
            (
                "copy",
                call(
                    "Button",
                    vec![
                        text("Copy"),
                        Expr::Null,
                        Expr::Null,
                        function("CopyToClipboard", vec![text("link")]),
                    ],
                ),
            ),
            (
                "run",
                button("Run", function("Run", vec![reference("save")])),
            ),
            (
                "save",
                call(
                    "Mutation",
                    vec![
                        text("createTicket"),
                        Expr::Object(vec![("title".into(), reference("title"))]),
                    ],
                ),
            ),
            ("title", text("Bug")),
            (
                "bad",
                button("Bad", function("CopyToClipboard", vec![Expr::Number(3.0)])),
            ),
        ]);
        assert_eq!(codes(&evaluation), [("type-mismatch", Some("bad"))]);
        assert!(evaluation.orphans.is_empty());
        let children = children_of(&evaluation);
        let action = |index: usize, prop: &str| props(&children[index])[prop].clone();
        assert_eq!(
            action(0, "action"),
            Value::Action(vec![
                action_call("Set", vec![string("$n"), Value::Number(2.0)]),
                action_call("Reset", vec![string("$n"), string("$m")]),
                action_call("OpenUrl", vec![string("https://openui.com")]),
            ])
        );
        let context = Value::Object(BTreeMap::from([("id".to_string(), Value::Number(42.0))]));
        assert_eq!(
            action(1, "action"),
            Value::Action(vec![action_call(
                "ToAssistant",
                vec![string("Hi"), context]
            )])
        );
        assert_eq!(
            action(2, "action"),
            Value::Array(vec![Value::Action(vec![action_call(
                "ToAssistant",
                vec![string("a")]
            )])])
        );
        assert_eq!(
            action(3, "share"),
            Value::Action(vec![action_call("CopyToClipboard", vec![string("link")])])
        );
        assert_eq!(
            action(4, "action"),
            Value::Action(vec![action_call("Run", vec![string("save")])])
        );
        assert_eq!(action(5, "action"), Value::Action(Vec::new()));
    }

    #[test]
    fn queries_read_defaults_and_mutations_are_idle() {
        let query = |args: Vec<Expr>| call("Query", args);
        let field = |object: &str, field: &str| Expr::Member {
            object: Box::new(reference(object)),
            field: field.to_string(),
        };
        let evaluation = run(vec![
            (
                "root",
                stack(vec![
                    call("Text", vec![field("tickets", "label")]),
                    call("Text", vec![field("save", "status")]),
                ]),
            ),
            (
                "tickets",
                query(vec![
                    text("list"),
                    Expr::Object(vec![("filter".into(), reference("filter"))]),
                    Expr::Object(vec![("label".into(), text("none"))]),
                ]),
            ),
            ("filter", text("open")),
            ("save", call("Mutation", vec![text("create")])),
            ("$items", query(vec![text("list")])),
            (
                "first",
                query(vec![
                    text("a"),
                    Expr::Object(vec![("x".into(), reference("second"))]),
                ]),
            ),
            (
                "second",
                query(vec![
                    text("b"),
                    Expr::Object(vec![("x".into(), reference("viaFirst"))]),
                ]),
            ),
            ("viaFirst", reference("first")),
            ("own", query(vec![reference("own")])),
        ]);
        let texts: Vec<Value> = children_of(&evaluation)
            .iter()
            .map(|child| props(child)["text"].clone())
            .collect();
        assert_eq!(texts, [string("none"), string("idle")]);
        assert!(evaluation.orphans.is_empty());
        assert_eq!(evaluation.state.get("$items"), None);
        assert_eq!(
            codes(&evaluation),
            [("query-cycle", Some("first")), ("query-cycle", Some("own"))]
        );
    }
}
