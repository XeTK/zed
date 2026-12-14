//! The streaming parser (spec section 4). Follows `createStreamParser` in the
//! reference `packages/lang-core/src/parser/parser.ts`.

use crate::ast::{Program, Statement};
use crate::parser::{parse_statement, statement_ranges};
use crate::source::prepare;

/// Push chunks with [`StreamParser::push`], then end the stream with
/// [`StreamParser::end`]. After every chunk, [`StreamParser::program`] is the
/// current program, and at stream end it equals a batch parse of the text.
#[derive(Debug, Default)]
pub struct StreamParser {
    raw: String,
    prepared: String,
    /// The statements of `program` before this index are completed (rule 1):
    /// parsed once and never changed.
    completed_count: usize,
    /// Where the next scan starts in `prepared`: the end of the last completed
    /// statement.
    completed_end: usize,
    /// The prefix of `prepared` the completed statements were decided from,
    /// including the character after the boundary that completed the last one.
    verified_len: usize,
    program: Program,
}

impl StreamParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn program(&self) -> &Program {
        &self.program
    }

    /// Adds a chunk and reparses the pending tail.
    pub fn push(&mut self, chunk: &str) -> &Program {
        self.raw.push_str(chunk);
        self.update(false);
        &self.program
    }

    /// Ends the stream (rule 7): the pending tail is finalized, including a
    /// redefinition of a completed name. Chunks pushed afterwards start a new
    /// stream.
    pub fn end(&mut self) -> Program {
        self.update(true);
        std::mem::take(self).program
    }

    fn update(&mut self, finished: bool) {
        let prepared = prepare(&self.raw);
        let verified = self.prepared.get(..self.verified_len).unwrap_or_default();
        if !prepared.starts_with(verified) {
            // Rule 4: the completed prefix changed, such as when a fence
            // opener arrives, so parse again from the start.
            self.completed_count = 0;
            self.completed_end = 0;
            self.verified_len = 0;
        }
        self.prepared = prepared;
        self.program.statements.truncate(self.completed_count);

        let tail_start = self.completed_end;
        let tail = self.prepared.get(tail_start..).unwrap_or_default();
        let mut pending = Vec::new();
        for range in statement_ranges(tail) {
            let source = range.range.start + tail_start..range.range.end + tail_start;
            let parsed = tail
                .get(range.range.clone())
                .and_then(|text| parse_statement(text, source.clone()));
            if range.complete {
                self.program.statements.extend(parsed);
                self.completed_count = self.program.statements.len();
                self.completed_end = source.end;
                let after = self.prepared.get(source.end..).unwrap_or_default();
                let next = after.trim_start();
                self.verified_len = self.prepared.len() - next.len()
                    + next.chars().next().map_or(0, char::len_utf8);
            } else {
                pending.extend(parsed);
            }
        }

        self.program.incomplete = pending
            .last()
            .is_some_and(|statement| statement.implicitly_closed);
        let completed = &self.program.statements[..self.completed_count];
        let pending: Vec<Statement> = pending
            .into_iter()
            .filter(|statement| {
                // Rule 3, which no longer applies once the stream has ended.
                finished
                    || !statement.implicitly_closed
                    || !completed.iter().any(|done| done.name == statement.name)
            })
            .collect();
        self.program.statements.extend(pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Expr;
    use crate::parser::parse;

    fn names(program: &Program) -> Vec<&str> {
        program
            .statements
            .iter()
            .map(|statement| statement.name.as_str())
            .collect()
    }

    #[test]
    fn every_split_equals_a_batch_parse() {
        let texts = [
            "root = Card([header, kpis])\nheader = Header(\"Tickets\", \"Today\")\nkpis = Stack([open, closed])\n",
            "status = $count > 0\n  ? \"Has items\"\n  : \"Empty\"\nroot = Text(status)",
            "Some prose.\n```openui\nroot = Stack([a]) // note\na = Text(\"x\\\"y\")\n```\nmore",
            "a = 1\n// comment\n? 2",
            "a = 1\nb = [1, (2\n",
        ];
        for text in texts {
            let batch = parse(&prepare(text));
            for (split, _) in text.char_indices() {
                let mut parser = StreamParser::new();
                parser.push(&text[..split]);
                parser.push(&text[split..]);
                assert_eq!(parser.end(), batch, "{text:?} split at {split}");
            }
            let mut parser = StreamParser::new();
            for character in text.chars() {
                parser.push(&character.to_string());
            }
            assert_eq!(parser.end(), batch, "{text:?} pushed by character");
        }
    }

    #[test]
    fn completed_statements_are_parsed_once() {
        let mut parser = StreamParser::new();
        parser.push("root = Card([header])\nheader = Head");
        assert_eq!(names(parser.program()), ["root", "header"]);
        assert_eq!(parser.completed_count, 1);
        let header = &parser.program().statements[1];
        assert_eq!(header.value, Expr::Reference("Head".into()));

        parser.push("er(\"Tickets\")\nkpis = Stack([open");
        assert_eq!(names(parser.program()), ["root", "header", "kpis"]);
        assert_eq!(parser.completed_count, 2);
        assert!(parser.program().incomplete);
    }

    #[test]
    fn pending_does_not_overwrite_completed() {
        let mut parser = StreamParser::new();
        parser.push("title = Text(\"Done\")\nroot = Card([title])\ntitle = Text(\"Dra");
        let titles: Vec<_> = parser
            .program()
            .statements
            .iter()
            .filter(|statement| statement.name == "title")
            .collect();
        assert_eq!(titles.len(), 1);
        assert!(!titles[0].implicitly_closed);

        // Without implicit closing, the pending redefinition wins.
        parser.push("ft\")");
        assert_eq!(names(parser.program()), ["title", "root", "title"]);

        let program = parser.end();
        assert_eq!(names(&program), ["title", "root", "title"]);
        assert!(parser.program().statements.is_empty());
    }

    #[test]
    fn a_late_fence_reconciles() {
        let mut parser = StreamParser::new();
        parser.push("Here it is:\nroot = Stack([])\nx = 1\n");
        parser.push("```openui\nroot = Card([])\n```\n");
        let program = parser.end();
        assert_eq!(
            program,
            parse(&prepare(
                "Here it is:\nroot = Stack([])\nx = 1\n```openui\nroot = Card([])\n```\n"
            ))
        );
    }
}
