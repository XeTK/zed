//! Source text preparation (spec section 1.2): fence extraction, comment
//! stripping and trimming. Follows `stripFences` and `stripComments` in the
//! reference `packages/lang-core/src/parser/parser.ts`.

/// Prepares model output for parsing. Statement source ranges index into the
/// returned text.
pub fn prepare(text: &str) -> String {
    strip_comments(&extract_fences(text.trim()))
        .trim()
        .to_string()
}

/// `^\s*\$?[A-Za-z_]\w*\s*=(?!=)` in the reference parser.
fn starts_statement(text: &str) -> bool {
    let rest = text.trim_start();
    let rest = rest.strip_prefix('$').unwrap_or(rest);
    if !rest.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_') {
        return false;
    }
    let rest = rest.trim_start_matches(|character: char| {
        character.is_ascii_alphanumeric() || character == '_'
    });
    let rest = rest.trim_start();
    rest.starts_with('=') && !rest.starts_with("==")
}

struct FenceLine<'a> {
    tag: &'a str,
    rest: &'a str,
}

/// `^[ \t]*```[ \t]*([\w.+-]*)[ \t]*(.*?)[ \t]*\r?$` in the reference parser.
fn fence_line(line: &str) -> Option<FenceLine<'_>> {
    let is_blank = |character: char| character == ' ' || character == '\t';
    let after_fence = line.trim_start_matches(is_blank).strip_prefix("```")?;
    let after_fence = after_fence.trim_start_matches(is_blank);
    let tag_length = after_fence
        .find(|character: char| {
            !(character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '+' | '-'))
        })
        .unwrap_or(after_fence.len());
    let (tag, rest) = after_fence.split_at(tag_length);
    let rest = rest.strip_suffix('\r').unwrap_or(rest);
    Some(FenceLine {
        tag,
        rest: rest.trim_matches(is_blank),
    })
}

/// Code on a fence opener's line (```` ```openui root = ... ```` or
/// ```` ```root = ... ````).
fn opener_code(fence: &FenceLine) -> Option<String> {
    if starts_statement(fence.rest) {
        Some(fence.rest.to_string())
    } else if !fence.tag.is_empty() && fence.rest.starts_with('=') && !fence.rest.starts_with("==")
    {
        Some(format!("{} {}", fence.tag, fence.rest))
    } else {
        None
    }
}

/// Whether a double-quoted string is open, and the bracket depth, after the
/// code lines scanned so far.
#[derive(Default)]
struct CodeScan {
    in_string: bool,
    depth: usize,
}

impl CodeScan {
    fn scan(&mut self, line: &str) {
        let mut characters = line.chars();
        while let Some(character) = characters.next() {
            if self.in_string {
                if character == '\\' {
                    characters.next();
                } else if character == '"' {
                    self.in_string = false;
                }
            } else {
                match character {
                    '"' => self.in_string = true,
                    '(' | '[' | '{' => self.depth += 1,
                    ')' | ']' | '}' => self.depth = self.depth.saturating_sub(1),
                    _ => {}
                }
            }
        }
    }
}

/// Whether a block's first code line, after blank and comment lines, starts a
/// statement.
fn block_starts_program(block: &str) -> bool {
    block
        .split('\n')
        .find(|line| {
            let line = line.trim();
            !(line.is_empty() || line.starts_with("//") || line.starts_with('#'))
        })
        .is_some_and(starts_statement)
}

fn extract_fences(input: &str) -> String {
    if !input.contains("```") {
        return input.to_string();
    }
    let mut blocks: Vec<String> = Vec::new();
    let mut outside: Vec<&str> = Vec::new();
    let mut body: Option<Vec<String>> = None;
    let mut script = false;
    let mut scan = CodeScan::default();
    for line in input.split('\n') {
        let fence = if scan.in_string {
            None
        } else {
            fence_line(line)
        };
        let Some(fence) = fence else {
            if script {
                continue;
            }
            // Outside a block, only a statement and its continuation lines are scanned
            // for strings, so a quote in prose like `5"` cannot hide a fence.
            let is_code =
                scan.in_string || scan.depth > 0 || body.is_some() || starts_statement(line);
            match &mut body {
                Some(body) => body.push(line.to_string()),
                None => outside.push(line),
            }
            if is_code {
                scan.scan(line);
            }
            continue;
        };
        scan.depth = 0;
        if let Some(finished) = body.take() {
            if !script {
                blocks.push(finished.join("\n"));
            }
            script = false;
            continue;
        }
        if fence.rest.contains("```") {
            continue;
        }
        script = fence.tag.eq_ignore_ascii_case("openui-js");
        body = Some(opener_code(&fence).into_iter().collect());
    }
    if let Some(unterminated) = body
        && !script
    {
        blocks.push(unterminated.join("\n"));
    }
    if blocks.iter().any(|block| block_starts_program(block)) {
        return blocks.join("\n");
    }
    let unfenced_program = outside.iter().any(|line| starts_statement(line));
    if unfenced_program || blocks.iter().all(|block| block.trim().is_empty()) {
        outside.join("\n")
    } else {
        blocks.join("\n")
    }
}

/// Removes `//` and `#` comments outside strings. Strings of either quote may
/// span lines.
fn strip_comments(input: &str) -> String {
    let mut open_quote: Option<char> = None;
    let mut lines: Vec<&str> = Vec::new();
    for line in input.split('\n') {
        let mut kept = line;
        let mut characters = line.char_indices().peekable();
        while let Some((index, character)) = characters.next() {
            if let Some(quote) = open_quote {
                if character == '\\' {
                    characters.next();
                } else if character == quote {
                    open_quote = None;
                }
                continue;
            }
            match character {
                '"' | '\'' => open_quote = Some(character),
                '#' => {
                    kept = line[..index].trim_end();
                    break;
                }
                '/' if characters.peek().is_some_and(|(_, next)| *next == '/') => {
                    kept = line[..index].trim_end();
                    break;
                }
                _ => {}
            }
        }
        lines.push(kept);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfenced_text_is_only_trimmed() {
        assert_eq!(prepare("  root = Stack([])\n\n"), "root = Stack([])");
    }

    #[test]
    fn fenced_blocks_are_joined_and_prose_dropped() {
        let text = "Intro:\n```openui\na = 1\n```\nmiddle\n```\nb = 2\n```\nbye";
        assert_eq!(prepare(text), "a = 1\nb = 2");
    }

    #[test]
    fn unterminated_block_runs_to_the_end() {
        assert_eq!(prepare("```openui\na = 1\nb = 2"), "a = 1\nb = 2");
    }

    #[test]
    fn inline_code_is_not_a_fence() {
        // The reference parser drops such a line outside blocks, as here.
        assert_eq!(prepare("a = 1\n```x``` is inline\nb = 2"), "a = 1\nb = 2");
        assert_eq!(
            prepare("```openui\na = \"```x```\"\n```"),
            "a = \"```x```\""
        );
    }

    #[test]
    fn code_may_follow_the_tag() {
        assert_eq!(
            prepare("```openui root = Stack([\n])\n```"),
            "root = Stack([\n])"
        );
        assert_eq!(prepare("```root = Stack([])\n```"), "root = Stack([])");
    }

    #[test]
    fn script_blocks_are_skipped() {
        let text = "```openui-js\nx = 1\n```\n```openui\na = 2\n```";
        assert_eq!(prepare(text), "a = 2");
    }

    #[test]
    fn unfenced_program_wins_over_helper_blocks() {
        let text = "a = 1\n```js\nconsole.log(1)\n```";
        assert_eq!(prepare(text), "a = 1");
        // A stray closing fence after the program.
        assert_eq!(prepare("a = 1\nb = 2\n```"), "a = 1\nb = 2");
    }

    #[test]
    fn first_block_line_may_follow_comments() {
        let text = "prose a = 1\n```openui\n// header\na = 2\n```";
        assert_eq!(prepare(text), "a = 2");
    }

    #[test]
    fn fence_inside_a_string_is_part_of_it() {
        let text = "```openui\na = Text(\"x\n```\ny\")\n```\nprose";
        assert_eq!(prepare(text), "a = Text(\"x\n```\ny\")");
        // In prose, a quote does not open a string.
        let text = "it is 5\" long\n```openui\na = 1\n```";
        assert_eq!(prepare(text), "a = 1");
    }

    #[test]
    fn comments_are_stripped_outside_strings() {
        let text = "a = 1 // one\n# note\nb = \"x // y\"\nc = 'p # q'\nd = \"multi\n// line\"";
        assert_eq!(
            prepare(text),
            "a = 1\n\nb = \"x // y\"\nc = 'p # q'\nd = \"multi\n// line\""
        );
    }
}
