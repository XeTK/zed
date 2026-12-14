//! The lexer (spec section 1.3). Lexing never fails: a character that matches
//! no rule is skipped.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Newline,
    LeftParen,
    RightParen,
    LeftBracket,
    RightBracket,
    LeftBrace,
    RightBrace,
    Comma,
    Colon,
    /// `=`
    Assign,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterOrEqual,
    LessOrEqual,
    And,
    Or,
    Not,
    Question,
    Dot,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    True,
    False,
    Null,
    String(String),
    /// `None` for a number with a dangling exponent (`1e`), which is not usable.
    Number(Option<f64>),
    Identifier(String),
    /// `$name`, with the `$`.
    State(String),
    /// `@name`, without the `@`.
    Function(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    /// Byte range in the lexed text.
    pub span: Range<usize>,
}

fn is_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_identifier_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub fn tokenize(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let byte_at = |index: usize| bytes.get(index).copied().unwrap_or(0);
    let mut tokens: Vec<Token> = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        let start = position;
        let byte = bytes[position];
        let next = byte_at(position + 1);
        let kind = match byte {
            b' ' | b'\t' | b'\r' => {
                position += 1;
                continue;
            }
            b'\n' => single(&mut position, TokenKind::Newline),
            b'(' => single(&mut position, TokenKind::LeftParen),
            b')' => single(&mut position, TokenKind::RightParen),
            b'[' => single(&mut position, TokenKind::LeftBracket),
            b']' => single(&mut position, TokenKind::RightBracket),
            b'{' => single(&mut position, TokenKind::LeftBrace),
            b'}' => single(&mut position, TokenKind::RightBrace),
            b',' => single(&mut position, TokenKind::Comma),
            b':' => single(&mut position, TokenKind::Colon),
            b'?' => single(&mut position, TokenKind::Question),
            b'.' => single(&mut position, TokenKind::Dot),
            b'+' => single(&mut position, TokenKind::Plus),
            b'*' => single(&mut position, TokenKind::Star),
            b'/' => single(&mut position, TokenKind::Slash),
            b'%' => single(&mut position, TokenKind::Percent),
            b'=' if next == b'=' => double(&mut position, TokenKind::Equal),
            b'=' => single(&mut position, TokenKind::Assign),
            b'!' if next == b'=' => double(&mut position, TokenKind::NotEqual),
            b'!' => single(&mut position, TokenKind::Not),
            b'>' if next == b'=' => double(&mut position, TokenKind::GreaterOrEqual),
            b'>' => single(&mut position, TokenKind::Greater),
            b'<' if next == b'=' => double(&mut position, TokenKind::LessOrEqual),
            b'<' => single(&mut position, TokenKind::Less),
            b'&' if next == b'&' => double(&mut position, TokenKind::And),
            b'&' => single(&mut position, TokenKind::And),
            b'|' if next == b'|' => double(&mut position, TokenKind::Or),
            b'|' => single(&mut position, TokenKind::Or),
            b'"' => {
                let (value, end) = lex_double_quoted(text, position + 1);
                position = end;
                TokenKind::String(value)
            }
            b'\'' => {
                let (value, end) = lex_single_quoted(text, position + 1);
                position = end;
                TokenKind::String(value)
            }
            b'-' if next.is_ascii_digit() && !follows_value(&tokens) => {
                lex_number(text, &mut position)
            }
            b'-' => single(&mut position, TokenKind::Minus),
            b'0'..=b'9' => lex_number(text, &mut position),
            b'$' | b'@' if is_identifier_start(next) => {
                position += 1;
                let name = lex_identifier(text, &mut position);
                if byte == b'$' {
                    TokenKind::State(format!("${name}"))
                } else {
                    TokenKind::Function(name.to_string())
                }
            }
            _ if is_identifier_start(byte) => match lex_identifier(text, &mut position) {
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                "null" => TokenKind::Null,
                name => TokenKind::Identifier(name.to_string()),
            },
            _ => {
                // Skip one whole character, which may be several bytes.
                position += text[position..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
        };
        tokens.push(Token {
            kind,
            span: start..position,
        });
    }
    tokens
}

fn single(position: &mut usize, kind: TokenKind) -> TokenKind {
    *position += 1;
    kind
}

fn double(position: &mut usize, kind: TokenKind) -> TokenKind {
    *position += 2;
    kind
}

/// A `-` after a value is subtraction. `}` does not count as a value (spec
/// section 1.3).
fn follows_value(tokens: &[Token]) -> bool {
    tokens.last().is_some_and(|token| {
        matches!(
            token.kind,
            TokenKind::Number(_)
                | TokenKind::String(_)
                | TokenKind::Identifier(_)
                | TokenKind::State(_)
                | TokenKind::Function(_)
                | TokenKind::True
                | TokenKind::False
                | TokenKind::Null
                | TokenKind::RightParen
                | TokenKind::RightBracket
        )
    })
}

fn lex_identifier<'a>(text: &'a str, position: &mut usize) -> &'a str {
    let start = *position;
    let bytes = text.as_bytes();
    while bytes
        .get(*position)
        .is_some_and(|byte| is_identifier_continue(*byte))
    {
        *position += 1;
    }
    &text[start..*position]
}

fn lex_number(text: &str, position: &mut usize) -> TokenKind {
    let bytes = text.as_bytes();
    let is_digit_at = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let start = *position;
    if bytes.get(*position) == Some(&b'-') {
        *position += 1;
    }
    while is_digit_at(*position) {
        *position += 1;
    }
    if bytes.get(*position) == Some(&b'.') && is_digit_at(*position + 1) {
        *position += 1;
        while is_digit_at(*position) {
            *position += 1;
        }
    }
    if matches!(bytes.get(*position), Some(b'e' | b'E')) {
        *position += 1;
        if matches!(bytes.get(*position), Some(b'+' | b'-')) {
            *position += 1;
        }
        while is_digit_at(*position) {
            *position += 1;
        }
    }
    TokenKind::Number(text[start..*position].parse::<f64>().ok())
}

/// Reads a JSON-escaped string body starting after the opening quote. Returns
/// the value and the position after the closing quote (or the end of text).
fn lex_double_quoted(text: &str, start: usize) -> (String, usize) {
    let mut value = String::new();
    let mut characters = text[start..].char_indices().peekable();
    while let Some((offset, character)) = characters.next() {
        match character {
            '"' => return (value, start + offset + 1),
            '\\' => {
                let Some((_, escaped)) = characters.next() else {
                    // The text ended mid-escape.
                    value.push('\\');
                    break;
                };
                match escaped {
                    'n' => value.push('\n'),
                    't' => value.push('\t'),
                    'r' => value.push('\r'),
                    'b' => value.push('\u{8}'),
                    'f' => value.push('\u{c}'),
                    'u' => {
                        let rest = &text[start + offset + 1..];
                        match decode_unicode_escape(rest) {
                            Some((decoded, length)) => {
                                value.push(decoded);
                                for _ in 0..length - 1 {
                                    characters.next();
                                }
                            }
                            // A partly received escape is kept as written.
                            None => value.push_str("\\u"),
                        }
                    }
                    '"' | '\\' | '/' => value.push(escaped),
                    // Not a JSON escape. The reference parser keeps the raw text.
                    other => {
                        value.push('\\');
                        value.push(other);
                    }
                }
            }
            other => value.push(other),
        }
    }
    (value, text.len())
}

/// Decodes `XXXX` (and a following `\uXXXX` low surrogate) after `\u`. Returns
/// the character and how many bytes of `rest` it used, counting the `u`.
fn decode_unicode_escape(rest: &str) -> Option<(char, usize)> {
    let hex_at = |offset: usize| {
        rest.get(offset..offset + 4)
            .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
    };
    let high = hex_at(1)?;
    if (0xD800..0xDC00).contains(&high)
        && rest.get(5..7) == Some("\\u")
        && let Some(low) = hex_at(7).filter(|low| (0xDC00..0xE000).contains(low))
    {
        let combined = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
        return Some((char::from_u32(combined).unwrap_or('\u{FFFD}'), 11));
    }
    Some((char::from_u32(high).unwrap_or('\u{FFFD}'), 5))
}

/// Reads a single-quoted string body, which knows only `\'`, `\\`, `\n` and
/// `\t`. Any other escaped character is kept without the backslash.
fn lex_single_quoted(text: &str, start: usize) -> (String, usize) {
    let mut value = String::new();
    let mut characters = text[start..].char_indices();
    while let Some((offset, character)) = characters.next() {
        match character {
            '\'' => return (value, start + offset + 1),
            '\\' => match characters.next() {
                Some((_, 'n')) => value.push('\n'),
                Some((_, 't')) => value.push('\t'),
                Some((_, escaped)) => value.push(escaped),
                None => break,
            },
            other => value.push(other),
        }
    }
    (value, text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<TokenKind> {
        tokenize(text).into_iter().map(|token| token.kind).collect()
    }

    fn number(value: f64) -> TokenKind {
        TokenKind::Number(Some(value))
    }

    #[test]
    fn minus_before_a_digit_depends_on_the_previous_token() {
        use TokenKind::*;
        assert_eq!(
            kinds("[1 -2]"),
            [LeftBracket, number(1.0), Minus, number(2.0), RightBracket]
        );
        assert_eq!(kinds(", -5"), [Comma, number(-5.0)]);
        assert_eq!(kinds("x -5"), [Identifier("x".into()), Minus, number(5.0)]);
        assert_eq!(kinds(") -5"), [RightParen, Minus, number(5.0)]);
        assert_eq!(kinds("} -5"), [RightBrace, number(-5.0)]);
        assert_eq!(kinds("- 5"), [Minus, number(5.0)]);
        assert_eq!(kinds("\n-5"), [Newline, number(-5.0)]);
    }

    #[test]
    fn a_dot_is_part_of_a_number_only_before_a_digit() {
        use TokenKind::*;
        assert_eq!(kinds("1.5"), [number(1.5)]);
        assert_eq!(kinds("1.x"), [number(1.0), Dot, Identifier("x".into())]);
        assert_eq!(kinds("m.0.1"), [Identifier("m".into()), Dot, number(0.1)]);
    }

    #[test]
    fn exponents() {
        assert_eq!(kinds("2e3 1E-2"), [number(2000.0), number(0.01)]);
        assert_eq!(kinds("1e"), [TokenKind::Number(None)]);
        assert_eq!(
            kinds("1ex"),
            [TokenKind::Number(None), TokenKind::Identifier("x".into())]
        );
    }

    #[test]
    fn single_ampersand_and_bar_are_logical_operators() {
        use TokenKind::*;
        assert_eq!(
            kinds("a & b"),
            [Identifier("a".into()), And, Identifier("b".into())]
        );
        assert_eq!(
            kinds("a | b || c && d")[2..],
            [
                Identifier("b".into()),
                Or,
                Identifier("c".into()),
                And,
                Identifier("d".into())
            ]
        );
        assert_eq!(kinds("|")[0], Or);
    }

    #[test]
    fn unknown_characters_are_skipped() {
        use TokenKind::*;
        assert_eq!(
            kinds("a;b"),
            [Identifier("a".into()), Identifier("b".into())]
        );
        assert_eq!(kinds("é$ @ 😀x"), [Identifier("x".into())]);
    }

    #[test]
    fn names_and_keywords() {
        use TokenKind::*;
        assert_eq!(
            kinds("$count @Each Card _x true false null"),
            [
                State("$count".into()),
                Function("Each".into()),
                Identifier("Card".into()),
                Identifier("_x".into()),
                True,
                False,
                Null
            ]
        );
    }

    #[test]
    fn operators() {
        use TokenKind::*;
        assert_eq!(
            kinds("= == != ! > >= < <= ? : + * / %"),
            [
                Assign,
                Equal,
                NotEqual,
                Not,
                Greater,
                GreaterOrEqual,
                Less,
                LessOrEqual,
                Question,
                Colon,
                Plus,
                Star,
                Slash,
                Percent
            ]
        );
        assert_eq!(kinds("\r\n"), [Newline]);
    }

    #[test]
    fn string_escapes() {
        let string = |value: &str| TokenKind::String(value.into());
        let u = "\\u";
        assert_eq!(
            kinds(&format!(r#""q\"d\\b\tt{u}0041""#)),
            [string("q\"d\\b\ttA")]
        );
        assert_eq!(
            kinds(&format!(r#""{u}D83D{u}DE00 {u}00e9 {u}D83D""#)),
            [string("\u{1F600} \u{e9} \u{FFFD}")]
        );
        assert_eq!(kinds(r#""\x""#), [string("\\x")]);
        assert_eq!(kinds(r"'it\'s \n \t \\ \q'"), [string("it's \n \t \\ q")]);
        assert_eq!(kinds("\"line\nnext\""), [string("line\nnext")]);
    }

    #[test]
    fn unterminated_strings_run_to_the_end() {
        let string = |value: &str| TokenKind::String(value.into());
        assert_eq!(kinds("\"abc"), [string("abc")]);
        assert_eq!(kinds("\"a\\"), [string("a\\")]);
        assert_eq!(kinds("\"\\u00"), [string("\\u00")]);
        assert_eq!(kinds("'ab\n"), [string("ab\n")]);
    }

    #[test]
    fn spans_are_byte_ranges() {
        let tokens = tokenize("é = \"ü\"");
        assert_eq!(tokens[0].span, 3..4);
        assert_eq!(tokens[1].span, 5..9);
    }
}
