---
id: "0008"
title: "Gherkin scenarios as name-matched Rust tests, not a cucumber runner"
status: accepted
date: 2026-11-22
deciders: [owner]
consulted: []
supersedes: []
superseded_by: null
tags: [testing, gherkin, fork]
links:
  - https://gitea.xetk.co.uk/xetk/zed/issues/72
  - https://gitea.xetk.co.uk/xetk/zed/issues/73
---

# Gherkin scenarios as name-matched Rust tests, not a cucumber runner

## Context

The standards ask for Gherkin scenarios with tests for every behaviour change. Decision 0005 records that this repo has no Gherkin setup yet. The A2UI preview (#72) is the first fork-only crate large enough to need it, and it will be built in eleven packages, most of them by a smaller model, so the approach must be simple and checked by a machine.

A cucumber runner (the `cucumber` crate) would add a new test framework, an async runtime choice and step-definition glue to a crate whose tests are otherwise plain `#[test]` and `#[gpui::test]` functions. GPUI tests need `TestAppContext`, which does not fit cucumber's world model easily.

## Decision

Fork-only crates keep their scenarios in `features/*.feature` files, written in Gherkin. Each `Scenario:` is implemented by an ordinary Rust test named `scenario_<title in snake_case>`. A test in the crate, `tests/features_have_tests.rs`, fails when a scenario has no test with that name.

The `.feature` files are the readable specification; the Rust tests are the executable one. Step text is not parsed.

## Consequences

- No new framework or dependency, and GPUI tests work as they are.
- Scenarios and tests cannot drift apart silently: a renamed or deleted test fails the check.
- The check only proves a test exists, not that it follows the steps. Reviewers still compare the test body with the scenario.
- If a cucumber runner is wanted later, the `.feature` files can be reused as they are.
- Applies to `crates/a2ui_preview` first. Other fork-only crates can adopt it by copying `tests/features_have_tests.rs`.
