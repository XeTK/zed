//! Parses every fixture program. Exact trees are checked with the evaluator,
//! since `expected.json` holds evaluated trees.

use std::fs;
use std::path::{Path, PathBuf};

use openui_lang::parser::parse;
use openui_lang::source::prepare;

fn case_directories(directory: &Path, cases: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.join("expected.json").exists() {
                cases.push(path.clone());
            }
            case_directories(&path, cases);
        }
    }
}

fn read_json(path: &Path) -> serde_json::Value {
    let text = fs::read_to_string(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path:?}: {error}"))
}

/// The program text of a case: `input.oui`, or the chunks of `chunks.json`
/// joined.
fn program_text(case: &Path) -> Option<String> {
    if let Ok(text) = fs::read_to_string(case.join("input.oui")) {
        return Some(text);
    }
    let chunks = read_json(&case.join("chunks.json"));
    let chunks = chunks.as_array()?;
    Some(chunks.iter().filter_map(|chunk| chunk.as_str()).collect())
}

#[test]
fn every_fixture_program_parses() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut cases = Vec::new();
    case_directories(&root, &mut cases);
    cases.sort();

    let mut programs = 0;
    for case in &cases {
        let mut texts = Vec::new();
        texts.extend(program_text(case));
        texts.extend(fs::read_to_string(case.join("patch.oui")).ok());
        for text in texts {
            let prepared = prepare(&text);
            let program = parse(&prepared);
            assert!(!program.statements.is_empty(), "{case:?}: no statements");
            for statement in &program.statements {
                let source = prepared.get(statement.source.clone());
                assert!(
                    source.is_some_and(|source| source.starts_with(&statement.name)),
                    "{case:?}: bad source range for {}",
                    statement.name
                );
            }
            programs += 1;
        }

        // `incomplete` is a parse result, so it can be checked before the
        // evaluator exists. Editing cases expect it of the merged program.
        let is_editing_case = case.join("patch.oui").exists();
        let expected = read_json(&case.join("expected.json"));
        if let (false, Some(incomplete), Some(text)) = (
            is_editing_case,
            expected["incomplete"].as_bool(),
            program_text(case),
        ) {
            assert_eq!(
                parse(&prepare(&text)).incomplete,
                incomplete,
                "{case:?}: incomplete"
            );
        }
    }
    assert!(programs > 40, "found only {programs} fixture programs");
}
