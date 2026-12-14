//! Runs every level 1 conformance case under `tests/fixtures/` with the
//! comparison rules of `tests/fixtures/README.md`. Follows the reference runner
//! `packages/lang-core/src/__tests__/conformance.test.ts`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use openui_lang::edit::merge;
use openui_lang::evaluate::{CustomFunction, CustomFunctions, evaluate};
use openui_lang::library::Library;
use openui_lang::parser::parse;
use openui_lang::source::prepare;
use openui_lang::streaming::StreamParser;
use openui_lang::summary::summarize;
use openui_lang::{Program, Value};
use serde_json::Value as Json;

/// Cases with no level 1 check this crate can run, by name.
const SKIPPED: &[(&str, &str)] = &[(
    "state/005-validation-rules",
    "checks validation rules (section 5.4), which the form runtime applies",
)];

/// `*-roundtrip-*` cases also serialize the tree and parse it again (README,
/// "Comparison"). The crate has no serializer (section 9.2), so that step is
/// skipped and the rest of the case runs.
const ROUNDTRIP_SKIP_REASON: &str = "no tree serializer (section 9.2)";

/// Keys compared only when `expected.json` lists them.
const OPTIONAL_KEYS: &[&str] = &["state", "statements", "errorObjects"];

#[test]
fn conformance() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let library_text = fs::read_to_string(fixtures.join("library.json"))
        .unwrap_or_else(|error| panic!("library.json: {error}"));
    let library = Library::from_json(&library_text).unwrap_or_else(|error| panic!("{error}"));
    let functions = custom_functions();

    let mut cases = Vec::new();
    case_directories(&fixtures, &mut cases);
    cases.sort();

    let mut passed = Vec::new();
    let mut failed = Vec::new();
    let mut skipped = Vec::new();
    let mut skipped_steps = Vec::new();
    for case in &cases {
        let name = case.strip_prefix(&fixtures).map_or_else(
            |_| case.display().to_string(),
            |name| name.display().to_string(),
        );
        if let Some((_, reason)) = SKIPPED.iter().find(|(skipped, _)| *skipped == name) {
            skipped.push(format!("{name}: {reason}"));
            continue;
        }
        if name.contains("-roundtrip-") {
            skipped_steps.push(format!("{name}, roundtrip step: {ROUNDTRIP_SKIP_REASON}"));
        }
        let differences = run_case(case, &library, &functions);
        if differences.is_empty() {
            passed.push(name);
        } else {
            failed.push(format!("{name}\n    {}", differences.join("\n    ")));
        }
    }

    println!(
        "conformance: {} passed, {} failed, {} skipped",
        passed.len(),
        failed.len(),
        skipped.len()
    );
    for skip in skipped.iter().chain(&skipped_steps) {
        println!("  skipped {skip}");
    }
    for failure in &failed {
        println!("FAILED {failure}");
    }
    assert!(
        passed.len() > 40,
        "found only {} passing cases",
        passed.len()
    );
    assert!(
        failed.is_empty(),
        "{} conformance cases failed",
        failed.len()
    );
    for (name, _) in SKIPPED {
        assert!(
            cases.iter().any(|case| case.ends_with(name)),
            "skipped case {name} no longer exists"
        );
    }
}

/// The test library's `@Upper(text)` (README, "The test library").
fn custom_functions() -> CustomFunctions {
    let upper: CustomFunction = Box::new(|args| match args.get("text") {
        Some(Value::String(text)) => Ok(Value::String(text.to_uppercase())),
        Some(Value::Null) | None => Ok(Value::String(String::new())),
        Some(other) => Err(format!("not a string: {other:?}")),
    });
    CustomFunctions::from([("Upper".to_string(), upper)])
}

fn case_directories(directory: &Path, cases: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.join("expected.json").exists() || path.join("validation.json").exists() {
                cases.push(path.clone());
            }
            case_directories(&path, cases);
        }
    }
}

fn read_json(path: &Path) -> Json {
    let text = fs::read_to_string(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path:?}: {error}"))
}

/// Every difference from `expected.json`, prefixed with how the program was
/// read when there is more than one way.
fn run_case(case: &Path, library: &Library, functions: &CustomFunctions) -> Vec<String> {
    let expected = read_json(&case.join("expected.json"));
    let check = |program: &Program, prepared: &str, statements: Option<Vec<String>>| {
        let mut summary = summarize(&evaluate(program, library, functions));
        if let (Some(statements), Some(object)) = (statements, summary.as_object_mut()) {
            object.insert("statements".into(), Json::from(statements));
        }
        let mut differences = compare(&expected, &summary);
        differences.extend(check_source_ranges(program, prepared));
        differences
    };

    if case.join("chunks.json").exists() {
        let chunks: Vec<String> = read_json(&case.join("chunks.json"))
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|chunk| chunk.as_str().map(str::to_string))
            .collect();
        let text = chunks.concat();
        let prepared = prepare(&text);
        let mut parser = StreamParser::new();
        for chunk in &chunks {
            parser.push(chunk);
        }
        let streamed = parser.end();
        let batch = parse(&prepared);
        let mut differences: Vec<String> = check(&streamed, &prepared, None)
            .into_iter()
            .map(|difference| format!("streamed {difference}"))
            .collect();
        differences.extend(
            check(&batch, &prepared, None)
                .into_iter()
                .map(|difference| format!("batch {difference}")),
        );
        if streamed != batch {
            differences.push(format!("streamed program {streamed:?} != batch {batch:?}"));
        }
        let mut by_character = StreamParser::new();
        for character in text.chars() {
            by_character.push(character.encode_utf8(&mut [0; 4]));
        }
        if by_character.end() != batch {
            differences.push("program streamed by character != batch".into());
        }
        return differences;
    }

    let input = fs::read_to_string(case.join("input.oui")).unwrap_or_default();
    match fs::read_to_string(case.join("patch.oui")) {
        Ok(patch) => {
            let merged = merge(&input, &patch);
            // README, "Editing cases": a line starting `name =` at column 0
            // starts a statement.
            let statements = merged.lines().filter_map(statement_name).collect();
            let prepared = prepare(&merged);
            check(&parse(&prepared), &prepared, Some(statements))
        }
        Err(_) => {
            let prepared = prepare(&input);
            check(&parse(&prepared), &prepared, None)
        }
    }
}

/// `^(\$?\w+)\s*=(?!=)` in the reference runner.
fn statement_name(line: &str) -> Option<String> {
    let name_length = line
        .char_indices()
        .find(|(index, character)| {
            !(character.is_alphanumeric()
                || *character == '_'
                || (*index == 0 && *character == '$'))
        })
        .map_or(line.len(), |(index, _)| index);
    let (name, rest) = line.split_at(name_length);
    let rest = rest.trim_start();
    let is_assignment = rest.starts_with('=') && !rest.starts_with("==");
    (!name.trim_start_matches('$').is_empty() && is_assignment).then(|| name.to_string())
}

fn check_source_ranges(program: &Program, prepared: &str) -> Vec<String> {
    program
        .statements
        .iter()
        .filter(|statement| {
            !prepared
                .get(statement.source.clone())
                .is_some_and(|source| source.starts_with(&statement.name))
        })
        .map(|statement| format!("source range {:?} of {}", statement.source, statement.name))
        .collect()
}

fn compare(expected: &Json, actual: &Json) -> Vec<String> {
    let keys = ["root", "errors", "unresolved", "orphans", "incomplete"]
        .into_iter()
        .chain(OPTIONAL_KEYS.iter().copied())
        .filter(|key| expected.get(key).is_some() || !OPTIONAL_KEYS.contains(key));
    keys.filter_map(|key| {
        let want = expected.get(key).unwrap_or(&Json::Null);
        let got = actual.get(key).unwrap_or(&Json::Null);
        let matches = match key {
            "errors" => list(want).len() == list(got).len() && claims(list(want), list(got)),
            "errorObjects" => claims(list(want), list(got)),
            "unresolved" | "orphans" => as_set(want) == as_set(got),
            _ => want == got,
        };
        (!matches).then(|| format!("{key}: expected {want}, got {got}"))
    })
    .collect()
}

fn list(value: &Json) -> &[Json] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn as_set(value: &Json) -> BTreeSet<String> {
    list(value).iter().map(Json::to_string).collect()
}

/// Each expected entry claims its own actual entry that agrees on the keys it
/// lists, so an entry without `statementId` matches any statement. Entries
/// listing more keys claim first.
fn claims(expected: &[Json], actual: &[Json]) -> bool {
    let mut pool: Vec<&Json> = actual.iter().collect();
    let mut expected: Vec<&Json> = expected.iter().collect();
    expected
        .sort_by_key(|entry| std::cmp::Reverse(entry.as_object().map_or(0, |entry| entry.len())));
    expected.into_iter().all(|entry| {
        let fields = entry.as_object().into_iter().flatten();
        let position = pool.iter().position(|candidate| {
            fields
                .clone()
                .all(|(field, value)| candidate.get(field).unwrap_or(&Json::Null) == value)
        });
        position.map(|position| pool.remove(position)).is_some()
    })
}
