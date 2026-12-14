//! The edit merge (spec section 7). Follows `mergeStatements` in the reference
//! `packages/lang-core/src/parser/merge.ts`, except that queries and mutations
//! are kept like state declarations, as section 2.3 says they are never orphans.

use std::collections::HashSet;

use crate::ast::{Expr, Statement};
use crate::evaluate::children;
use crate::parser::parse;
use crate::source::prepare;

/// Merges a finished patch into the current program by statement name and
/// returns the merged program text, one statement after another.
pub fn merge(program: &str, patch: &str) -> String {
    let mut merged: Vec<(String, Statement)> = Vec::new();
    let existing = read(program).into_iter().map(|entry| (entry, false));
    let patch = read(patch).into_iter().map(|entry| (entry, true));
    for ((text, statement), from_patch) in existing.chain(patch) {
        let position = merged
            .iter()
            .position(|(_, kept)| kept.name == statement.name);
        if from_patch && statement.value == Expr::Null {
            if let Some(position) = position {
                merged.remove(position);
            }
            continue;
        }
        match position {
            Some(position) => merged[position] = (text, statement),
            None => merged.push((text, statement)),
        }
    }

    if merged.iter().any(|(_, statement)| statement.name == "root") {
        let reachable = reachable(&merged);
        merged.retain(|(_, statement)| {
            statement.name.starts_with('$') || reachable.contains(statement.name.as_str())
        });
    }
    merged
        .into_iter()
        .map(|(text, _)| text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each statement with its text, read with sections 1.2 and 1.4.
fn read(text: &str) -> Vec<(String, Statement)> {
    let prepared = prepare(text);
    parse(&prepared)
        .statements
        .into_iter()
        .filter_map(|statement| {
            let text = prepared.get(statement.source.clone())?.to_string();
            Some((text, statement))
        })
        .collect()
}

/// The names reachable from `root` and from queries and mutations, which run
/// whether or not `root` reaches them (spec section 2.3).
fn reachable(merged: &[(String, Statement)]) -> HashSet<String> {
    let mut pending: Vec<&Statement> = merged
        .iter()
        .map(|(_, statement)| statement)
        .filter(|statement| {
            statement.name == "root"
                || matches!(&statement.value, Expr::Component { name, .. } if name == "Query" || name == "Mutation")
        })
        .collect();
    let mut reachable: HashSet<String> = pending
        .iter()
        .map(|statement| statement.name.clone())
        .collect();
    while let Some(statement) = pending.pop() {
        let mut references = Vec::new();
        collect_references(&statement.value, &mut references);
        for name in references {
            if reachable.contains(name) {
                continue;
            }
            if let Some((_, target)) = merged.iter().find(|(_, target)| target.name == name) {
                reachable.insert(target.name.clone());
                pending.push(target);
            }
        }
    }
    reachable
}

fn collect_references<'a>(expr: &'a Expr, references: &mut Vec<&'a str>) {
    if let Expr::Reference(name) = expr {
        references.push(name);
    }
    for child in children(expr) {
        collect_references(child, references);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_replace_append_and_delete_by_name() {
        let program = "root = Stack([a, b])\n$x = 1\na = Text(\"A\")\nb = Text(\"B\")";
        let patch = "a = Text(\"A2\")\nc = Text(\"C\")\nb = null\nroot = Stack([a, c])";
        assert_eq!(
            merge(program, patch),
            "root = Stack([a, c])\n$x = 1\na = Text(\"A2\")\nc = Text(\"C\")"
        );
    }

    #[test]
    fn unreachable_statements_are_removed_unless_there_is_no_root() {
        let program = "root = Stack([a])\na = Text(\"A\")\nold = Text(\"Old\")\n\
            rows = Query(\"list\", {filter: f}, [])\nf = \"open\"\nstatus = $n > 0\n  ? \"yes\"\n  : \"no\"";
        assert_eq!(
            merge(program, "a = Text(status)"),
            "root = Stack([a])\na = Text(status)\nrows = Query(\"list\", {filter: f}, [])\n\
             f = \"open\"\nstatus = $n > 0\n  ? \"yes\"\n  : \"no\""
        );
        assert_eq!(
            merge("page = Stack([])\nx = 1", "x = 2"),
            "page = Stack([])\nx = 2"
        );
    }

    #[test]
    fn only_the_fenced_part_of_a_reply_is_merged() {
        let patch = "Sure, here you go:\n```openui\na = Text(\"A2\") // new\n```\nAnything else?";
        assert_eq!(
            merge("root = Stack([a])\na = Text(\"A\")", patch),
            "root = Stack([a])\na = Text(\"A2\")"
        );
    }
}
