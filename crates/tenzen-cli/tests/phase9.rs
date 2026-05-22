//! Phase 9 integration tests — `--output json` envelopes,
//! "did you mean" suggestions, and the `--output json` × `--ui`
//! incompatibility.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

fn tz_in(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

fn tz_in_no_identity(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env_remove("TENZEN_AUTHOR_NAME")
        .env_remove("TENZEN_AUTHOR_EMAIL")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

fn parse_stdout(out: &assert_cmd::assert::Assert) -> Value {
    let bytes = out.get_output().stdout.clone();
    serde_json::from_slice(&bytes).expect("stdout must be valid JSON")
}

fn parse_stderr(out: &assert_cmd::assert::Assert) -> Value {
    let bytes = out.get_output().stderr.clone();
    serde_json::from_slice(&bytes).expect("stderr must be valid JSON")
}

#[test]
fn init_json_emits_envelope() {
    let tmp = TempDir::new().unwrap();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "init", "."])
        .assert()
        .success();
    let v = parse_stdout(&out);
    assert_eq!(v["command"], "tz init");
    assert_eq!(v["ok"], true);
    assert!(v["data"]["tenzen_dir"].is_string());
    assert!(v["data"]["root"].is_string());
}

#[test]
fn status_json_returns_branch_and_empty_lists() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "status"])
        .assert()
        .success();
    let v = parse_stdout(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["data"]["branch"], "main");
    assert!(v["data"]["staged"].as_array().unwrap().is_empty());
    assert!(v["data"]["modified"].as_array().unwrap().is_empty());
    assert!(v["data"]["untracked"].as_array().unwrap().is_empty());
}

#[test]
fn stage_json_lists_staged_paths() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "stage", "a.txt"])
        .assert()
        .success();
    let v = parse_stdout(&out);
    assert_eq!(v["data"]["staged"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"]["staged"][0], "a.txt");
}

#[test]
fn commit_json_returns_oid_and_branch() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "commit", "-m", "hello"])
        .assert()
        .success();
    let v = parse_stdout(&out);
    assert_eq!(v["data"]["branch"], "main");
    assert_eq!(v["data"]["subject"], "hello");
    let oid = v["data"]["oid"].as_str().unwrap();
    assert_eq!(oid.len(), 64, "SHA-256 hex is 64 chars: {oid}");
}

#[test]
fn branch_list_json_returns_array_with_current() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "branch", "list"])
        .assert()
        .success();
    let v = parse_stdout(&out);
    assert_eq!(v["data"]["current"], "main");
    let branches = v["data"]["branches"].as_array().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0]["name"], "main");
    assert_eq!(branches[0]["current"], true);
}

#[test]
fn oplog_json_returns_entries() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "oplog"])
        .assert()
        .success();
    let v = parse_stdout(&out);
    let entries = v["data"]["entries"].as_array().unwrap();
    assert!(entries.len() >= 2, "expected stage + commit entries");
    // Newest first: the commit should be index 0.
    assert_eq!(entries[0]["kind"], "commit");
}

#[test]
fn diff_json_returns_changes_array() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "diff", "--staged"])
        .assert()
        .success();
    let v = parse_stdout(&out);
    let changes = v["data"]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["path"], "a.txt");
    assert_eq!(changes[0]["kind"], "added");
}

#[test]
fn missing_identity_json_returns_error_envelope() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    let out = tz_in_no_identity(tmp.path())
        .args(["--output", "json", "commit", "-m", "x"])
        .assert()
        .failure();
    let v = parse_stderr(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["command"], "tz commit");
    assert_eq!(v["error"]["code"], "tenzen::cli::missing_identity");
    assert!(v["error"]["help"].is_string());
}

#[test]
fn repo_not_found_json_error_envelope() {
    let tmp = TempDir::new().unwrap();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "status"])
        .assert()
        .failure();
    let v = parse_stderr(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "tenzen::cli::repo_not_found");
}

#[test]
fn branch_switch_to_typo_suggests_existing_branch_in_text() {
    let tmp = TempDir::new().unwrap();
    seed_repo_with_branches(tmp.path(), &["main", "feature"]);
    let out = tz_in(tmp.path())
        .args(["branch", "switch", "mian"])
        .assert()
        .failure();
    let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
    assert!(
        stderr.contains("did you mean"),
        "expected suggestion, got: {stderr}"
    );
    assert!(
        stderr.contains("`main`"),
        "expected `main` as suggestion, got: {stderr}"
    );
}

#[test]
fn branch_switch_to_typo_carries_suggestion_in_json() {
    let tmp = TempDir::new().unwrap();
    seed_repo_with_branches(tmp.path(), &["main", "feature"]);
    let out = tz_in(tmp.path())
        .args(["--output", "json", "branch", "switch", "mian"])
        .assert()
        .failure();
    let v = parse_stderr(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "tenzen::cli::branch_not_found");
    assert_eq!(v["error"]["suggestion"], "main");
}

#[test]
fn branch_switch_to_unrelated_omits_suggestion() {
    let tmp = TempDir::new().unwrap();
    seed_repo_with_branches(tmp.path(), &["main"]);
    let out = tz_in(tmp.path())
        .args(["--output", "json", "branch", "switch", "xyz"])
        .assert()
        .failure();
    let v = parse_stderr(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "tenzen::cli::branch_not_found");
    assert!(
        v["error"].get("suggestion").is_none(),
        "no close match → no suggestion key, got: {v}"
    );
}

#[test]
fn status_ui_with_json_returns_interactive_only_error() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    let out = tz_in(tmp.path())
        .args(["--output", "json", "status", "--ui"])
        .assert()
        .failure();
    let v = parse_stderr(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "tenzen::cli::interactive_only");
}

/// Helper: init repo, create a commit, and create extra branches at HEAD.
fn seed_repo_with_branches(dir: &Path, branches: &[&str]) {
    tz_in(dir).args(["init", "."]).assert().success();
    fs::write(dir.join("a.txt"), b"a\n").unwrap();
    tz_in(dir).args(["stage", "a.txt"]).assert().success();
    tz_in(dir).args(["commit", "-m", "init"]).assert().success();
    for b in branches {
        if *b == "main" {
            continue;
        }
        tz_in(dir).args(["branch", "create", b]).assert().success();
    }
}
