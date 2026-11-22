# Feature scenarios

Each `.feature` file describes the crate's behaviour in Gherkin. There is no
cucumber runner; instead every `Scenario:` must have a Rust test named
`scenario_<title in snake_case>` somewhere in this crate. For example,
`Scenario: An unsupported version is rejected` needs
`fn scenario_an_unsupported_version_is_rejected`.

`tests/features_have_tests.rs` fails the build when a scenario has no matching
test, so the feature files cannot drift from the tests. See decision
`docs/decisions/0008-gherkin-as-name-matched-tests.md`.
