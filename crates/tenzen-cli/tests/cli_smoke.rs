//! End-to-end smoke tests for the `tz` binary.
//!
//! These tests prove that:
//! * `tz --version` prints something starting with `"tz "`,
//! * `tz --help` lists every roadmap verb declared in `cli.rs`,
//! * every roadmap verb is wired and bails with the canonical
//!   "not yet implemented" diagnostic.

use assert_cmd::Command;
use predicates::prelude::*;

/// All top-level subcommands the Phase 0 CLI advertises.
const TOP_LEVEL_COMMANDS: &[&str] = &[
    "init",
    "clone",
    "status",
    "stage",
    "unstage",
    "commit",
    "branch",
    "file",
    "history",
    "sync",
    "diff",
    "merge",
    "undo",
    "redo",
    "oplog",
    "restore",
    "conflicts",
    "resolve",
    "large",
    "config",
    "dependency",
    "ui",
];

#[test]
fn version_flag_prints_a_version() {
    Command::cargo_bin("tz")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("tz "));
}

#[test]
fn help_lists_every_planned_command() {
    let output = Command::cargo_bin("tz")
        .unwrap()
        .arg("--help")
        .assert()
        .success();

    // assert_cmd's `Assert` doesn't compose multiple predicates in one
    // call, so capture stdout once and check each verb against it.
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    for verb in TOP_LEVEL_COMMANDS {
        assert!(
            stdout.contains(verb),
            "`tz --help` is missing the `{verb}` subcommand:\n{stdout}"
        );
    }
}

#[test]
fn unimplemented_command_prints_helpful_error() {
    // `tz dependency add` stays a stub until Phase 7, so it's the canary
    // for the `NotImplemented` diagnostic path. Earlier phases used
    // `tz status` (Phase 1), `tz merge` (Phase 4), and `tz clone`
    // (Phase 5); each of those is implemented now.
    Command::cargo_bin("tz")
        .unwrap()
        .args([
            "dependency",
            "add",
            "libs/x",
            "https://example.invalid/repo.git",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not yet implemented"))
        .stderr(predicate::str::contains("tz dependency add"))
        .stderr(predicate::str::contains("tenzen.md"));
}

#[test]
fn commit_undo_renders_its_own_command_path() {
    Command::cargo_bin("tz")
        .unwrap()
        .args(["commit", "undo"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("tz commit undo"));
}

#[test]
fn nested_subcommand_renders_its_own_command_path() {
    // `tz file restore` stays a stub until Phase 3+, so it's a stable
    // probe for the nested-command path of `NotImplemented`.
    Command::cargo_bin("tz")
        .unwrap()
        .args(["file", "restore", "some/path"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("tz file restore"));
}
