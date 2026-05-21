//! Phase 3 integration tests — operation log, undo, redo, and restore.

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

fn init(tmp: &TempDir) {
    tz_in(tmp.path()).args(["init", "."]).assert().success();
}

fn stage_commit(tmp: &TempDir, path: &str, body: &str, message: &str) {
    write(&tmp.path().join(path), body);
    tz_in(tmp.path()).args(["stage", path]).assert().success();
    tz_in(tmp.path())
        .args(["commit", "-m", message])
        .assert()
        .success();
}

#[test]
fn oplog_shows_stage_and_commit_entries() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "hi\n", "first");

    let stdout = tz_in(tmp.path())
        .arg("oplog")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    // Newest entry (commit) appears before the older stage entry.
    let pos_commit = text.find("commit").expect("commit entry");
    let pos_stage = text.find("stage").expect("stage entry");
    assert!(
        pos_commit < pos_stage,
        "expected commit before stage:\n{text}"
    );
    assert!(text.contains("first"));
}

#[test]
fn oplog_on_empty_repo_says_no_operations() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .arg("oplog")
        .assert()
        .success()
        .stdout(predicate::str::contains("no operations yet"));
}

#[test]
fn undo_after_commit_removes_branch_ref() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "hi\n", "first");
    tz_in(tmp.path())
        .arg("undo")
        .assert()
        .success()
        .stdout(predicate::str::contains("Undid"));
    // The `main` ref should be gone after undoing the only commit.
    let main_ref = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main");
    assert!(!main_ref.exists(), "main ref should be gone after undo");
}

#[test]
fn undo_then_redo_restores_state() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "hi\n", "first");
    let main_ref_path = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main");
    let original = fs::read_to_string(&main_ref_path).unwrap();

    tz_in(tmp.path()).arg("undo").assert().success();
    assert!(!main_ref_path.exists());

    tz_in(tmp.path())
        .arg("redo")
        .assert()
        .success()
        .stdout(predicate::str::contains("Redid"));
    let after_redo = fs::read_to_string(&main_ref_path).unwrap();
    assert_eq!(after_redo, original);
}

#[test]
fn undo_twice_walks_back_two_steps() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    stage_commit(&tmp, "b.txt", "b\n", "second");

    // Undo the second commit.
    tz_in(tmp.path()).arg("undo").assert().success();
    // Undo the second stage (b.txt now leaves the index).
    tz_in(tmp.path()).arg("undo").assert().success();
    // Undo the first commit.
    tz_in(tmp.path()).arg("undo").assert().success();
    // Undo the first stage.
    tz_in(tmp.path()).arg("undo").assert().success();

    let main_ref = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main");
    assert!(!main_ref.exists());
}

#[test]
fn new_mutation_clears_redo_queue() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");

    tz_in(tmp.path()).arg("undo").assert().success();
    // A new stage clears the redo queue.
    write(&tmp.path().join("c.txt"), "c\n");
    tz_in(tmp.path())
        .args(["stage", "c.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .arg("redo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing_to_redo"));
}

#[test]
fn undo_on_empty_oplog_errors() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .arg("undo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing_to_undo"));
}

#[test]
fn restore_jumps_to_specific_op() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    stage_commit(&tmp, "b.txt", "b\n", "second");
    // Order in log: op-1 stage a, op-2 commit first, op-3 stage b, op-4 commit second.
    // Restoring to op-2 should remove b.txt from the worktree.
    tz_in(tmp.path())
        .args(["restore", "op-2"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Restored to op-2"));
    assert!(!tmp.path().join("b.txt").exists());
    assert!(tmp.path().join("a.txt").exists());
}

#[test]
fn restore_rejects_unknown_id() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    tz_in(tmp.path())
        .args(["restore", "op-99"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("op_id_not_found"));
}

#[test]
fn restore_rejects_garbage_id() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    tz_in(tmp.path())
        .args(["restore", "garbage"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("op_id_not_found"));
}

#[test]
fn undo_branch_switch_restores_worktree() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "main-v1\n", "first");
    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feat"])
        .assert()
        .success();
    stage_commit(&tmp, "a.txt", "feat-content\n", "feat-edit");
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(tmp.path().join("a.txt")).unwrap(),
        "main-v1\n"
    );
    // Undo the switch-to-main: should switch back to feat with feat-content.
    tz_in(tmp.path()).arg("undo").assert().success();
    assert_eq!(
        fs::read_to_string(tmp.path().join("a.txt")).unwrap(),
        "feat-content\n"
    );
}

#[test]
fn undo_overwrites_dirty_tracked_file() {
    // The Phase 3 "undo always works" guarantee: dirty content of a
    // tracked file is overwritten when undo wants to put a different
    // version there. Compare with `undo_preserves_untracked_files`
    // below.
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "v1\n", "first");
    write(&tmp.path().join("a.txt"), "dirty\n");
    tz_in(tmp.path()).arg("undo").assert().success();
    // After undo of commit: index still has a.txt at v1, so the
    // worktree gets restored to v1.
    assert_eq!(
        fs::read_to_string(tmp.path().join("a.txt")).unwrap(),
        "v1\n"
    );
}

#[test]
fn undo_preserves_untracked_files() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "v1\n", "first");
    write(&tmp.path().join("keep.txt"), "untracked\n");
    tz_in(tmp.path()).arg("undo").assert().success();
    assert!(tmp.path().join("keep.txt").exists());
}

#[test]
fn oplog_respects_limit_flag() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    stage_commit(&tmp, "b.txt", "b\n", "second");
    let stdout = tz_in(tmp.path())
        .args(["oplog", "-n", "1"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "expected one line of output, got: {text}");
    assert!(text.contains("second"));
}

#[test]
fn oplog_marks_undone_entries() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    tz_in(tmp.path()).arg("undo").assert().success();
    let stdout = tz_in(tmp.path())
        .arg("oplog")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("(undone)"),
        "expected `(undone)` marker for undone commit:\n{text}"
    );
}
