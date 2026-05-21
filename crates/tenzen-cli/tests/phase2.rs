//! Phase 2 integration tests — branches, history, and diff end-to-end.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

fn tz_in(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

fn write(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

/// Builds a repo with one committed file `a.txt`.
fn init_with_one_commit(tmp: &TempDir) {
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    write(&tmp.path().join("a.txt"), "v1\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
}

#[test]
fn branch_list_shows_main_after_initial_commit() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .arg("branch")
        .arg("list")
        .assert()
        .success()
        .stdout(predicate::str::contains("* main"))
        .stdout(predicate::str::contains("init"));
}

#[test]
fn branch_create_creates_ref_file() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Created branch feature"));
    let ref_path = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("feature");
    assert!(ref_path.is_file());
}

#[test]
fn branch_create_rejects_duplicate() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("branch_already_exists"));
}

#[test]
fn branch_create_on_unborn_head_errors() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unborn_head"));
}

#[test]
fn branch_switch_updates_working_tree() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feature"])
        .assert()
        .success();
    write(&tmp.path().join("a.txt"), "v2\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "edit"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    let content = fs::read_to_string(tmp.path().join("a.txt")).unwrap();
    assert_eq!(content, "v1\n");
}

#[test]
fn branch_switch_refuses_with_uncommitted_changes() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    // Modify but don't stage.
    write(&tmp.path().join("a.txt"), "dirty\n");
    tz_in(tmp.path())
        .args(["branch", "switch", "feature"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("uncommitted_changes"));
}

#[test]
fn branch_switch_preserves_untracked_files() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    write(&tmp.path().join("untracked.txt"), "u\n");
    tz_in(tmp.path())
        .args(["branch", "switch", "feature"])
        .assert()
        .success();
    assert!(tmp.path().join("untracked.txt").is_file());
}

#[test]
fn branch_switch_noop_when_already_on_target() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Already on main"));
}

#[test]
fn branch_delete_removes_ref() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "delete", "feature"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Deleted branch feature"));
    let ref_path = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("feature");
    assert!(!ref_path.exists());
}

#[test]
fn branch_delete_refuses_current_branch() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "delete", "main"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot_delete_current_branch"));
}

#[test]
fn branch_delete_refuses_unmerged_branch() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feature"])
        .assert()
        .success();
    write(&tmp.path().join("b.txt"), "b\n");
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "extra"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "delete", "feature"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("branch_not_merged"));
}

#[test]
fn branch_delete_force_succeeds() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    tz_in(tmp.path())
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feature"])
        .assert()
        .success();
    write(&tmp.path().join("b.txt"), "b\n");
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "extra"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "delete", "-f", "feature"])
        .assert()
        .success();
}

#[test]
fn history_shows_commits_newest_first() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    write(&tmp.path().join("b.txt"), "b\n");
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "second"])
        .assert()
        .success();
    let stdout = tz_in(tmp.path())
        .arg("history")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    let pos_second = text.find("second").expect("second commit present");
    let pos_init = text.find("init").expect("init commit present");
    assert!(
        pos_second < pos_init,
        "newest commit must appear before oldest: {text}"
    );
}

#[test]
fn history_respects_limit() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    write(&tmp.path().join("b.txt"), "b\n");
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "second"])
        .assert()
        .success();
    let stdout = tz_in(tmp.path())
        .args(["history", "-n", "1"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("second"));
    assert!(!text.contains("init"));
}

#[test]
fn history_oneline_format() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    let stdout = tz_in(tmp.path())
        .args(["history", "--oneline"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    // First line: 7 hex chars + space + subject.
    let first = text.lines().next().expect("at least one line");
    assert_eq!(&first[7..8], " ");
    assert!(first.ends_with("init"));
}

#[test]
fn history_on_unborn_head_prints_no_commits() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    tz_in(tmp.path())
        .arg("history")
        .assert()
        .success()
        .stdout(predicate::str::contains("no commits yet"));
}

#[test]
fn diff_shows_modified_file_in_unified_format() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    write(&tmp.path().join("a.txt"), "v2\n");
    let stdout = tz_in(tmp.path())
        .arg("diff")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("--- a/a.txt"));
    assert!(text.contains("+++ b/a.txt"));
    assert!(text.contains("-v1"));
    assert!(text.contains("+v2"));
}

#[test]
fn diff_staged_compares_index_to_head() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    write(&tmp.path().join("a.txt"), "v2\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    let stdout = tz_in(tmp.path())
        .args(["diff", "--staged"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("-v1"));
    assert!(text.contains("+v2"));
}

#[test]
fn diff_with_path_filter() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    write(&tmp.path().join("b.txt"), "b\n");
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "add-b"])
        .assert()
        .success();
    write(&tmp.path().join("a.txt"), "changed-a\n");
    write(&tmp.path().join("b.txt"), "changed-b\n");
    let stdout = tz_in(tmp.path())
        .args(["diff", "a.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("a.txt"));
    assert!(
        !text.contains("changed-b"),
        "filter should exclude b.txt: {text}"
    );
}

#[test]
fn diff_rejects_path_outside_repo() {
    let repo_tmp = TempDir::new().unwrap();
    let other_tmp = TempDir::new().unwrap();
    init_with_one_commit(&repo_tmp);
    let outside = other_tmp.path().join("outside.txt");
    fs::write(&outside, "x").unwrap();
    tz_in(repo_tmp.path())
        .arg("diff")
        .arg(&outside)
        .assert()
        .failure()
        .stderr(predicate::str::contains("path_outside_repo"));
}

#[test]
fn diff_handles_file_without_final_newline() {
    let tmp = TempDir::new().unwrap();
    init_with_one_commit(&tmp);
    // No trailing newline.
    write(&tmp.path().join("a.txt"), "v2");
    let stdout = tz_in(tmp.path())
        .arg("diff")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("\\ No newline at end of file"),
        "expected marker in: {text}"
    );
}
