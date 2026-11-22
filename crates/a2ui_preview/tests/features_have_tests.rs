//! Every `Scenario:` in `features/*.feature` must have a test named
//! `scenario_<title in snake_case>` in this crate. See `features/README.md`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn scenario_test_name(title: &str) -> String {
    let mut name = String::from("scenario_");
    let mut previous_was_separator = true;
    for character in title.trim().chars() {
        if character.is_ascii_alphanumeric() {
            name.push(character.to_ascii_lowercase());
            previous_was_separator = false;
        } else if !previous_was_separator {
            name.push('_');
            previous_was_separator = true;
        }
    }
    name.trim_end_matches('_').to_string()
}

fn files_with_extension(directory: &Path, extension: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(directory) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(files_with_extension(&path, extension));
        } else if path.extension().is_some_and(|found| found == extension) {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn scenario_test_names_are_snake_case() {
    assert_eq!(
        scenario_test_name("An unsupported version is rejected"),
        "scenario_an_unsupported_version_is_rejected"
    );
    assert_eq!(
        scenario_test_name("  Errors (with \"quotes\") - and dashes!  "),
        "scenario_errors_with_quotes_and_dashes"
    );
}

#[test]
fn features_have_tests() {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let feature_files = files_with_extension(&crate_root.join("features"), "feature");
    assert!(!feature_files.is_empty(), "no feature files found");

    let mut sources = String::new();
    for directory in ["src", "tests"] {
        for path in files_with_extension(&crate_root.join(directory), "rs") {
            sources.push_str(&fs::read_to_string(&path).unwrap_or_default());
        }
    }

    let mut missing = BTreeSet::new();
    for feature_file in feature_files {
        let text = fs::read_to_string(&feature_file).unwrap_or_default();
        for line in text.lines() {
            let Some(title) = line.trim().strip_prefix("Scenario:") else {
                continue;
            };
            let test_name = scenario_test_name(title);
            if !sources.contains(&format!("fn {test_name}(")) {
                let file_name = feature_file
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                missing.insert(format!("{file_name}: {} -> fn {test_name}", title.trim()));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "scenarios without a matching test:\n{}",
        missing.into_iter().collect::<Vec<_>>().join("\n")
    );
}
