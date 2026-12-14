//! Statements and expressions (spec sections 1.4 to 1.6). Parsing never fails:
//! lines that are not statements are skipped, and a token that cannot start an
//! operand reads as null.

use std::ops::Range;

use crate::ast::{BinaryOp, Expr, Program, Statement, UnaryOp};
use crate::coerce::to_display_string;
use crate::lexer::{Token, TokenKind, tokenize};
use crate::value::Value;

/// Built-ins and actions need the `@`: `Count(x)` is the reference `Count`
/// (spec section 1.5). `Action` works either way, so it is not listed.
const AT_ONLY_NAMES: &[&str] = &[
    "Count",
    "First",
    "Last",
    "Sum",
    "Avg",
    "Min",
    "Max",
    "Filter",
    "Sort",
    "Round",
    "Abs",
    "Floor",
    "Ceil",
    "Each",
    "Set",
    "Reset",
    "Run",
    "ToAssistant",
    "OpenUrl",
];

/// Deeper nesting reads as null, so hostile input cannot overflow the stack.
const MAX_NESTING: usize = 200;

/// Parses prepared text (see [`crate::source::prepare`]) in one batch.
pub fn parse(prepared: &str) -> Program {
    let statements: Vec<Statement> = statement_ranges(prepared)
        .into_iter()
        .filter_map(|statement| {
            let text = prepared.get(statement.range.clone())?;
            parse_statement(text, statement.range)
        })
        .collect();
    // Only the last statement can be unclosed: a newline inside a string or
    // bracket never ends a statement.
    let incomplete = statements
        .last()
        .is_some_and(|statement| statement.implicitly_closed);
    Program {
        statements,
        incomplete,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementRange {
    /// From the statement's name to the end of its last token.
    pub range: Range<usize>,
    /// The ending newline has arrived, and so has the next non-whitespace
    /// character, so section 1.4 can no longer extend the statement. The last
    /// statement of a text is never complete.
    pub complete: bool,
}

/// Splits prepared text into statements by the rules of spec section 1.4.
/// Batch parsing, streaming and the edit merge all use this, so they agree on
/// boundaries byte for byte.
pub fn statement_ranges(prepared: &str) -> Vec<StatementRange> {
    let tokens = tokenize(prepared);
    let mut statements = Vec::new();
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let is_start = matches!(token.kind, TokenKind::Identifier(_) | TokenKind::State(_))
            && tokens
                .get(index + 1)
                .is_some_and(|next| next.kind == TokenKind::Assign);
        if !is_start {
            index = tokens[index..]
                .iter()
                .position(|token| token.kind == TokenKind::Newline)
                .map_or(tokens.len(), |offset| index + offset + 1);
            continue;
        }
        let start = token.span.start;
        let mut end = None;
        let mut boundary = None;
        let mut open_brackets: Vec<TokenKind> = Vec::new();
        let mut open_ternaries = 0usize;
        let mut awaiting_else = false;
        index += 2;
        while let Some(token) = tokens.get(index) {
            if token.kind == TokenKind::Newline {
                let ternary_open = open_ternaries > 0 || awaiting_else;
                if open_brackets.is_empty() && !ternary_open {
                    let next = tokens[index + 1..]
                        .iter()
                        .find(|next| next.kind != TokenKind::Newline);
                    if !next.is_some_and(|next| next.kind == TokenKind::Question) {
                        boundary = Some(token.span.end);
                        break;
                    }
                }
                index += 1;
                continue;
            }
            match &token.kind {
                TokenKind::LeftParen => open_brackets.push(TokenKind::RightParen),
                TokenKind::LeftBracket => open_brackets.push(TokenKind::RightBracket),
                TokenKind::LeftBrace => open_brackets.push(TokenKind::RightBrace),
                closer @ (TokenKind::RightParen
                | TokenKind::RightBracket
                | TokenKind::RightBrace) => {
                    // A mismatched closer is skipped, as under implicit closing.
                    if open_brackets.last() == Some(closer) {
                        open_brackets.pop();
                    }
                }
                TokenKind::Question if open_brackets.is_empty() => open_ternaries += 1,
                TokenKind::Colon if open_brackets.is_empty() && open_ternaries > 0 => {
                    open_ternaries -= 1;
                    awaiting_else = true;
                }
                _ => {}
            }
            let starts_operand_only = matches!(
                token.kind,
                TokenKind::Not | TokenKind::Minus | TokenKind::Question | TokenKind::Colon
            );
            if open_brackets.is_empty() && !starts_operand_only {
                awaiting_else = false;
            }
            end = Some(token.span.end);
            index += 1;
        }
        if let Some(end) = end {
            let complete = boundary.is_some_and(|after_newline| {
                prepared
                    .get(after_newline..)
                    .is_some_and(|rest| !rest.trim_start().is_empty())
            });
            statements.push(StatementRange {
                range: start..end,
                complete,
            });
        }
    }
    statements
}

/// Implicit closing (spec section 4, rule 2): closes an unterminated string
/// (adding a `\` first if the text ends mid-escape), then unclosed brackets in
/// reverse order. A mismatched closer is skipped. `None` when nothing is open.
pub fn implicit_close(text: &str) -> Option<String> {
    let mut open_brackets = Vec::new();
    let mut open_quote = None;
    let mut escaped = false;
    for character in text.chars() {
        if let Some(quote) = open_quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == quote {
                open_quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => open_quote = Some(character),
            '(' => open_brackets.push(')'),
            '[' => open_brackets.push(']'),
            '{' => open_brackets.push('}'),
            ')' | ']' | '}' => {
                if open_brackets.last() == Some(&character) {
                    open_brackets.pop();
                }
            }
            _ => {}
        }
    }
    if open_quote.is_none() && open_brackets.is_empty() {
        return None;
    }
    let mut closed = text.to_string();
    if let Some(quote) = open_quote {
        if escaped {
            closed.push('\\');
        }
        closed.push(quote);
    }
    closed.extend(open_brackets.iter().rev());
    Some(closed)
}

/// Parses one statement's text, as given by [`statement_ranges`], applying
/// implicit closing when it is needed. `source` is the text's range in the
/// prepared text. `None` when the text is not `name = expression`.
pub fn parse_statement(text: &str, source: Range<usize>) -> Option<Statement> {
    let closed = implicit_close(text);
    let mut tokens = tokenize(closed.as_deref().unwrap_or(text));
    tokens.retain(|token| token.kind != TokenKind::Newline);
    let name = match &tokens.first()?.kind {
        TokenKind::Identifier(name) | TokenKind::State(name) => name.clone(),
        _ => return None,
    };
    if tokens.get(1)?.kind != TokenKind::Assign || tokens.len() < 3 {
        return None;
    }
    let mut parser = Parser {
        tokens: &tokens[2..],
        position: 0,
        nesting: 0,
    };
    Some(Statement {
        name,
        value: parser.parse_expression(0),
        source,
        implicitly_closed: closed.is_some(),
    })
}

// Binding powers, from spec section 1.5. Binary operators are left-associative.
const TERNARY: u8 = 1;
const OR: u8 = 2;
const AND: u8 = 3;
const EQUALITY: u8 = 4;
const COMPARISON: u8 = 5;
const ADDITIVE: u8 = 6;
const MULTIPLICATIVE: u8 = 7;
const UNARY: u8 = 8;
const POSTFIX: u8 = 9;

fn infix(kind: &TokenKind) -> Option<(u8, Option<BinaryOp>)> {
    Some(match kind {
        TokenKind::Question => (TERNARY, None),
        TokenKind::Or => (OR, Some(BinaryOp::Or)),
        TokenKind::And => (AND, Some(BinaryOp::And)),
        TokenKind::Equal => (EQUALITY, Some(BinaryOp::Equal)),
        TokenKind::NotEqual => (EQUALITY, Some(BinaryOp::NotEqual)),
        TokenKind::Greater => (COMPARISON, Some(BinaryOp::Greater)),
        TokenKind::Less => (COMPARISON, Some(BinaryOp::Less)),
        TokenKind::GreaterOrEqual => (COMPARISON, Some(BinaryOp::GreaterOrEqual)),
        TokenKind::LessOrEqual => (COMPARISON, Some(BinaryOp::LessOrEqual)),
        TokenKind::Plus => (ADDITIVE, Some(BinaryOp::Add)),
        TokenKind::Minus => (ADDITIVE, Some(BinaryOp::Subtract)),
        TokenKind::Star => (MULTIPLICATIVE, Some(BinaryOp::Multiply)),
        TokenKind::Slash => (MULTIPLICATIVE, Some(BinaryOp::Divide)),
        TokenKind::Percent => (MULTIPLICATIVE, Some(BinaryOp::Remainder)),
        TokenKind::Dot | TokenKind::LeftBracket => (POSTFIX, None),
        _ => return None,
    })
}

fn is_closer(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::RightParen | TokenKind::RightBracket | TokenKind::RightBrace
    )
}

/// A precedence-climbing parser, shaped like the reference `expressions.ts`.
struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
    nesting: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&TokenKind> {
        self.tokens.get(self.position).map(|token| &token.kind)
    }

    fn peek_is(&self, kind: &TokenKind) -> bool {
        self.peek() == Some(kind)
    }

    fn next(&mut self) -> Option<&TokenKind> {
        let token = self.tokens.get(self.position)?;
        self.position += 1;
        Some(&token.kind)
    }

    fn eat(&mut self, kind: &TokenKind) {
        if self.peek_is(kind) {
            self.position += 1;
        }
    }

    fn parse_expression(&mut self, min_power: u8) -> Expr {
        if self.nesting >= MAX_NESTING {
            self.position += 1;
            return Expr::Null;
        }
        self.nesting += 1;
        let mut left = self.parse_prefix();
        while let Some((power, op)) = self.peek().and_then(infix) {
            if power <= min_power {
                break;
            }
            left = self.parse_infix(left, power, op);
        }
        self.nesting -= 1;
        left
    }

    fn parse_prefix(&mut self) -> Expr {
        let Some(kind) = self.peek().cloned() else {
            return Expr::Null;
        };
        // A closer belongs to an enclosing list, which skips it.
        if is_closer(&kind) {
            return Expr::Null;
        }
        self.position += 1;
        match kind {
            TokenKind::String(text) => Expr::String(text),
            TokenKind::Number(number) => number.map_or(Expr::Null, Expr::Number),
            TokenKind::True => Expr::Bool(true),
            TokenKind::False => Expr::Bool(false),
            TokenKind::Null => Expr::Null,
            TokenKind::LeftBracket => Expr::Array(self.parse_list(&TokenKind::RightBracket)),
            TokenKind::LeftBrace => self.parse_object(),
            TokenKind::LeftParen => {
                let inner = self.parse_expression(0);
                self.eat(&TokenKind::RightParen);
                inner
            }
            TokenKind::State(name) => {
                if self.peek_is(&TokenKind::Assign) {
                    self.position += 1;
                    let value = self.parse_expression(0);
                    Expr::Assign {
                        target: name,
                        value: Box::new(value),
                    }
                } else {
                    Expr::State(name)
                }
            }
            TokenKind::Identifier(name) => {
                let is_component_name = name.starts_with(|first: char| first.is_ascii_uppercase());
                if !is_component_name || !self.peek_is(&TokenKind::LeftParen) {
                    Expr::Reference(name)
                } else if AT_ONLY_NAMES.contains(&name.as_str()) {
                    self.skip_parenthesized();
                    Expr::Reference(name)
                } else {
                    self.position += 1;
                    let args = self.parse_list(&TokenKind::RightParen);
                    Expr::Component { name, args }
                }
            }
            TokenKind::Function(name) => {
                if !self.peek_is(&TokenKind::LeftParen) {
                    // As in the reference parser.
                    return Expr::Reference(name);
                }
                self.position += 1;
                let args = self.parse_list(&TokenKind::RightParen);
                // `@Action(...)` and `Action(...)` are the same form.
                if name == "Action" {
                    Expr::Component { name, args }
                } else {
                    Expr::Function { name, args }
                }
            }
            TokenKind::Not => Expr::Unary {
                op: UnaryOp::Not,
                operand: Box::new(self.parse_expression(UNARY)),
            },
            TokenKind::Minus => Expr::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(self.parse_expression(UNARY)),
            },
            _ => Expr::Null,
        }
    }

    fn parse_infix(&mut self, left: Expr, power: u8, op: Option<BinaryOp>) -> Expr {
        let Some(kind) = self.next().cloned() else {
            return left;
        };
        if let Some(op) = op {
            let right = self.parse_expression(power);
            return Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        match kind {
            TokenKind::Question => {
                let then = self.parse_expression(0);
                self.eat(&TokenKind::Colon);
                let otherwise = self.parse_expression(0);
                Expr::Ternary {
                    condition: Box::new(left),
                    then: Box::new(then),
                    otherwise: Box::new(otherwise),
                }
            }
            TokenKind::Dot => Expr::Member {
                object: Box::new(left),
                field: self.parse_key(),
            },
            TokenKind::LeftBracket => {
                let index = self.parse_expression(0);
                self.eat(&TokenKind::RightBracket);
                Expr::Index {
                    object: Box::new(left),
                    index: Box::new(index),
                }
            }
            _ => left,
        }
    }

    /// Elements up to `closer`, after its opener. Commas are optional, and a
    /// mismatched closer is skipped.
    fn parse_list(&mut self, closer: &TokenKind) -> Vec<Expr> {
        let mut items = Vec::new();
        while let Some(kind) = self.peek() {
            if kind == closer {
                self.position += 1;
                break;
            }
            if is_closer(kind) {
                self.position += 1;
                continue;
            }
            items.push(self.parse_expression(0));
            self.eat(&TokenKind::Comma);
        }
        items
    }

    fn parse_object(&mut self) -> Expr {
        let mut entries = Vec::new();
        while let Some(kind) = self.peek() {
            if kind == &TokenKind::RightBrace {
                self.position += 1;
                break;
            }
            if is_closer(kind) {
                self.position += 1;
                continue;
            }
            let key = self.parse_key();
            self.eat(&TokenKind::Colon);
            entries.push((key, self.parse_expression(0)));
            self.eat(&TokenKind::Comma);
        }
        Expr::Object(entries)
    }

    /// An object key or a field after `.` (spec section 1.5). Any other token
    /// is the key `?`.
    fn parse_key(&mut self) -> String {
        match self.peek() {
            None => return "?".to_string(),
            Some(kind) if is_closer(kind) => return "?".to_string(),
            _ => {}
        }
        match self.next() {
            Some(TokenKind::Identifier(name)) | Some(TokenKind::String(name)) => name.clone(),
            Some(TokenKind::State(name)) => name.trim_start_matches('$').to_string(),
            Some(TokenKind::Number(Some(number))) => to_display_string(&Value::Number(*number)),
            _ => "?".to_string(),
        }
    }

    /// Drops the arguments of a call that has no call form, like `Count(x)`.
    fn skip_parenthesized(&mut self) {
        let mut depth = 0usize;
        while let Some(kind) = self.next() {
            match kind {
                TokenKind::LeftParen => depth += 1,
                TokenKind::RightParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(text: &str) -> Vec<(&str, bool)> {
        statement_ranges(text)
            .into_iter()
            .map(|statement| (&text[statement.range], statement.complete))
            .collect()
    }

    fn value(expression: &str) -> Expr {
        let text = format!("x = {expression}");
        parse_statement(&text, 0..text.len())
            .map(|statement| statement.value)
            .unwrap_or_else(|| panic!("no statement in {text:?}"))
    }

    fn number(value: f64) -> Expr {
        Expr::Number(value)
    }

    fn reference(name: &str) -> Expr {
        Expr::Reference(name.into())
    }

    fn binary(op: BinaryOp, left: Expr, right: Expr) -> Expr {
        Expr::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    fn member(object: Expr, field: &str) -> Expr {
        Expr::Member {
            object: Box::new(object),
            field: field.into(),
        }
    }

    #[test]
    fn statements_end_at_newlines_outside_brackets_and_strings() {
        let text = "a = Stack([\n  b\n])\nnot a statement (\nb = \"one\ntwo\"\n$c = 1";
        assert_eq!(
            ranges(text),
            [
                ("a = Stack([\n  b\n])", true),
                ("b = \"one\ntwo\"", true),
                ("$c = 1", false),
            ]
        );
        assert_eq!(ranges("a =\nb = 1"), [("b = 1", false)]);
        assert_eq!(ranges("a = 1\n\n  "), [("a = 1", false)]);
    }

    #[test]
    fn a_mismatched_closer_does_not_close_a_bracket() {
        assert_eq!(ranges("a = [1)\nb = 2"), [("a = [1)\nb = 2", false)]);
    }

    #[test]
    fn multiline_ternaries_continue_the_statement() {
        let text = "s = $n > 0\n  ? \"some\"\n  : \"none\"\nt = 1";
        assert_eq!(
            ranges(text),
            [
                ("s = $n > 0\n  ? \"some\"\n  : \"none\"", true),
                ("t = 1", false)
            ]
        );
        // Either branch still empty.
        assert_eq!(ranges("s = a ?\n b : c\nt = 1")[0].0, "s = a ?\n b : c");
        assert_eq!(ranges("s = a ? b :\n c\nt = 1")[0].0, "s = a ? b :\n c");
        assert_eq!(ranges("s = a ? b\n : c\nt = 1")[0].0, "s = a ? b\n : c");
        assert_eq!(ranges("s = a ? b : -\n c\nt = 1")[0].0, "s = a ? b : -\n c");
        // Colons inside braces are not ternary colons.
        assert_eq!(
            ranges("s = a ? {k: 1} : {k: 2}\nt = 1")[0].0,
            "s = a ? {k: 1} : {k: 2}"
        );
    }

    #[test]
    fn a_boundary_waits_for_the_next_line() {
        assert_eq!(ranges("s = $n > 0\n"), [("s = $n > 0", false)]);
        assert_eq!(ranges("s = $n > 0\n  "), [("s = $n > 0", false)]);
        assert_eq!(ranges("s = $n > 0\n  ?"), [("s = $n > 0\n  ?", false)]);
        assert_eq!(ranges("s = 1\nt"), [("s = 1", true)]);
    }

    #[test]
    fn implicit_closing() {
        assert_eq!(implicit_close("a = [1, 2]"), None);
        assert_eq!(
            implicit_close("a = X([{k: \"v").as_deref(),
            Some("a = X([{k: \"v\"}])")
        );
        assert_eq!(
            implicit_close("a = X(\"a\\").as_deref(),
            Some("a = X(\"a\\\\\")")
        );
        assert_eq!(
            implicit_close("a = X('it\\'s").as_deref(),
            Some("a = X('it\\'s')")
        );
        assert_eq!(implicit_close("a = X([)").as_deref(), Some("a = X([)])"));
    }

    #[test]
    fn last_statement_is_implicitly_closed() {
        let program = parse("a = 1\nt = Text(\"a\\");
        assert!(program.incomplete);
        assert!(!program.statements[0].implicitly_closed);
        let last = &program.statements[1];
        assert!(last.implicitly_closed);
        assert_eq!(last.source, 6..18);
        assert_eq!(
            last.value,
            Expr::Component {
                name: "Text".into(),
                args: vec![Expr::String("a\\".into())]
            }
        );
        assert!(!parse("a = 1").incomplete);
    }

    #[test]
    fn precedence_and_associativity() {
        use BinaryOp::*;
        assert_eq!(
            value("1 + 2 * 3 - 4"),
            binary(
                Subtract,
                binary(Add, number(1.0), binary(Multiply, number(2.0), number(3.0))),
                number(4.0)
            )
        );
        assert_eq!(
            value("a || b && c == d > e"),
            binary(
                Or,
                reference("a"),
                binary(
                    And,
                    reference("b"),
                    binary(
                        Equal,
                        reference("c"),
                        binary(Greater, reference("d"), reference("e"))
                    )
                )
            )
        );
        assert_eq!(
            value("!!a.b"),
            Expr::Unary {
                op: UnaryOp::Not,
                operand: Box::new(Expr::Unary {
                    op: UnaryOp::Not,
                    operand: Box::new(member(reference("a"), "b")),
                }),
            }
        );
        let ternary = |condition: Expr, then: Expr, otherwise: Expr| Expr::Ternary {
            condition: Box::new(condition),
            then: Box::new(then),
            otherwise: Box::new(otherwise),
        };
        assert_eq!(
            value("a ? b : c ? d : e"),
            ternary(
                reference("a"),
                reference("b"),
                ternary(reference("c"), reference("d"), reference("e"))
            )
        );
        assert_eq!(value("1 -2"), binary(Subtract, number(1.0), number(2.0)));
        assert_eq!(
            value("(1 + 2) * 3"),
            binary(Multiply, binary(Add, number(1.0), number(2.0)), number(3.0))
        );
    }

    #[test]
    fn keys_and_fields() {
        assert_eq!(
            value("{name: 1, \"quoted key\": 2, 2: 3, $s: 4, Card: 5, true: 6}"),
            Expr::Object(
                [
                    ("name", 1.0),
                    ("quoted key", 2.0),
                    ("2", 3.0),
                    ("s", 4.0),
                    ("Card", 5.0),
                    ("?", 6.0)
                ]
                .into_iter()
                .map(|(key, value)| (key.to_string(), number(value)))
                .collect()
            )
        );
        assert_eq!(value("m.0"), member(reference("m"), "0"));
        assert_eq!(value("m.0.1"), member(reference("m"), "0.1"));
        assert_eq!(value("m.a.$b"), member(member(reference("m"), "a"), "b"));
        assert_eq!(
            value("m[1][0]"),
            Expr::Index {
                object: Box::new(Expr::Index {
                    object: Box::new(reference("m")),
                    index: Box::new(number(1.0)),
                }),
                index: Box::new(number(0.0)),
            }
        );
        assert_eq!(value("1.x"), member(number(1.0), "x"));
    }

    #[test]
    fn calls() {
        let component = |name: &str, args: Vec<Expr>| Expr::Component {
            name: name.into(),
            args,
        };
        assert_eq!(
            value("Stack([a b,], Card)"),
            component(
                "Stack",
                vec![
                    Expr::Array(vec![reference("a"), reference("b")]),
                    reference("Card")
                ]
            )
        );
        assert_eq!(
            value("@Count(x)"),
            Expr::Function {
                name: "Count".into(),
                args: vec![reference("x")]
            }
        );
        assert_eq!(
            value("@upper(x)"),
            Expr::Function {
                name: "upper".into(),
                args: vec![reference("x")]
            }
        );
        // The arguments are lost.
        assert_eq!(
            value("[Count(x), 1]"),
            Expr::Array(vec![reference("Count"), number(1.0)])
        );
        assert_eq!(
            value("Action([])"),
            component("Action", vec![Expr::Array(vec![])])
        );
        assert_eq!(
            value("@Action([])"),
            component("Action", vec![Expr::Array(vec![])])
        );
        assert_eq!(value("foo.bar"), member(reference("foo"), "bar"));
        assert_eq!(value("Query"), reference("Query"));
    }

    #[test]
    fn binding_assignment() {
        assert_eq!(
            value("$x = $y == 1"),
            Expr::Assign {
                target: "$x".into(),
                value: Box::new(binary(
                    BinaryOp::Equal,
                    Expr::State("$y".into()),
                    number(1.0)
                )),
            }
        );
    }

    #[test]
    fn junk_recovers() {
        assert_eq!(
            value("[1 ) 2]"),
            Expr::Array(vec![number(1.0), number(2.0)])
        );
        assert_eq!(value("{a}"), Expr::Object(vec![("a".into(), Expr::Null)]));
        assert_eq!(value("1e"), Expr::Null);
        assert_eq!(value("1 +"), binary(BinaryOp::Add, number(1.0), Expr::Null));
        assert_eq!(parse("= 1\n1 = 2\n== 3").statements, []);
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let text = format!("x = {}", "[".repeat(100_000));
        let program = parse(&text);
        assert!(program.incomplete);
        let text = format!("x = {}1", "!-".repeat(100_000));
        assert_eq!(parse(&text).statements.len(), 1);
    }
}
