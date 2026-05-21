//! Phase 4 integration tests — merge and first-class conflicts.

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

fn make_diverged_with_conflict(tmp: &TempDir) {
    // base commit: f.txt with three lines.
    stage_commit(tmp, "f.txt", "line1\nline2\nline3\n", "base");
    // feat branch: change line 2.
    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feat"])
        .assert()
        .success();
    stage_commit(tmp, "f.txt", "line1\nFEAT\nline3\n", "feat edit");
    // back to main: change the same line differently.
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    stage_commit(tmp, "f.txt", "line1\nMAIN\nline3\n", "main edit");
}

#[test]
fn merge_already_up_to_date() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "first");
    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["merge", "feat"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Already up-to-date"));
}

#[test]
fn merge_fast_forward_moves_branch() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "base");
    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feat"])
        .assert()
        .success();
    stage_commit(&tmp, "b.txt", "b\n", "feat extra");
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["merge", "feat"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Fast-forward"));
    assert!(tmp.path().join("b.txt").exists());
}

#[test]
fn merge_three_way_clean_creates_two_parent_commit() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "shared.txt", "shared\n", "base");
    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feat"])
        .assert()
        .success();
    stage_commit(&tmp, "feat.txt", "feat\n", "feat side");
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    stage_commit(&tmp, "main.txt", "main\n", "main side");
    tz_in(tmp.path())
        .args(["merge", "feat"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Merge made"));
    assert!(tmp.path().join("feat.txt").exists());
    assert!(tmp.path().join("main.txt").exists());
}

#[test]
fn merge_with_conflict_writes_markers_and_lists() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    tz_in(tmp.path())
        .args(["merge", "feat"])
        .assert()
        .success()
        .stderr(predicate::str::contains("CONFLICT in f.txt"));

    let f = fs::read_to_string(tmp.path().join("f.txt")).unwrap();
    assert!(f.contains("<<<<<<<"));
    assert!(f.contains("|||||||"));
    assert!(f.contains("======="));
    assert!(f.contains(">>>>>>>"));

    // MERGE_HEAD should be set.
    assert!(tmp.path().join(".tenzen").join("MERGE_HEAD").exists());

    // `tz status` reports the conflict.
    tz_in(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Conflicted"))
        .stdout(predicate::str::contains("f.txt"))
        .stdout(predicate::str::contains("Merge in progress"));

    // `tz conflicts` lists f.txt.
    tz_in(tmp.path())
        .arg("conflicts")
        .assert()
        .success()
        .stdout(predicate::str::contains("f.txt"));
}

#[test]
fn resolve_then_commit_clears_merge_state() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    tz_in(tmp.path()).args(["merge", "feat"]).assert().success();

    // Resolve by writing a clean version.
    write(&tmp.path().join("f.txt"), "line1\nRESOLVED\nline3\n");
    tz_in(tmp.path())
        .args(["resolve", "f.txt"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Resolved f.txt"));

    // Commit creates the merge commit.
    tz_in(tmp.path())
        .args(["commit", "-m", "merge feat"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Merge commit created"));

    // MERGE_HEAD should be gone, conflicts cleared.
    assert!(!tmp.path().join(".tenzen").join("MERGE_HEAD").exists());
    tz_in(tmp.path())
        .arg("conflicts")
        .assert()
        .success()
        .stdout(predicate::str::contains("no conflicts"));
}

#[test]
fn commit_with_pending_conflicts_warns_but_succeeds() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    tz_in(tmp.path()).args(["merge", "feat"]).assert().success();

    // Commit WITHOUT resolving: should succeed with warning + Tenzen-Conflicts trailer.
    tz_in(tmp.path())
        .args(["commit", "-m", "force-merge"])
        .assert()
        .success()
        .stderr(predicate::str::contains("unresolved conflict"));
}

#[test]
fn undo_after_conflicted_merge_restores_state() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    let before = fs::read_to_string(tmp.path().join("f.txt")).unwrap();
    tz_in(tmp.path()).args(["merge", "feat"]).assert().success();
    // After merge, the file has markers.
    let after_merge = fs::read_to_string(tmp.path().join("f.txt")).unwrap();
    assert!(after_merge.contains("<<<<<<<"));
    assert!(tmp.path().join(".tenzen").join("MERGE_HEAD").exists());

    tz_in(tmp.path())
        .arg("undo")
        .assert()
        .success()
        .stdout(predicate::str::contains("Undid"));

    // MERGE_HEAD gone, working tree restored, no conflicts.
    assert!(!tmp.path().join(".tenzen").join("MERGE_HEAD").exists());
    let restored = fs::read_to_string(tmp.path().join("f.txt")).unwrap();
    assert_eq!(restored, before);
    tz_in(tmp.path())
        .arg("conflicts")
        .assert()
        .success()
        .stdout(predicate::str::contains("no conflicts"));
}

#[test]
fn merge_refused_when_merge_in_progress() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    tz_in(tmp.path()).args(["merge", "feat"]).assert().success();
    // Second merge attempt should fail with MergeInProgress.
    tz_in(tmp.path())
        .args(["merge", "feat"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("merge_in_progress"));
}

#[test]
fn resolve_errors_on_non_conflicted_path() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "init");
    tz_in(tmp.path())
        .args(["resolve", "a.txt"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("path_not_conflicted"));
}

#[test]
fn merge_unrelated_refused_by_default() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "a\n", "init");
    // Manually create a branch ref pointing at a hash that doesn't
    // exist (simulating unrelated history). merge_base returns None,
    // so merge dispatches to the Unrelated arm.
    let phantom_hex = "00".repeat(32);
    let ref_path = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("ghost");
    write(&ref_path, &format!("{phantom_hex}\n"));
    tz_in(tmp.path())
        .args(["merge", "ghost"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("merge_unrelated"));
}

#[test]
fn oplog_records_merge_and_resolve() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    tz_in(tmp.path()).args(["merge", "feat"]).assert().success();
    write(&tmp.path().join("f.txt"), "line1\nRESOLVED\nline3\n");
    tz_in(tmp.path())
        .args(["resolve", "f.txt"])
        .assert()
        .success();

    let out = tz_in(tmp.path())
        .arg("oplog")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("merge"),
        "oplog should list a merge entry:\n{text}"
    );
    assert!(
        text.contains("resolve"),
        "oplog should list a resolve entry:\n{text}"
    );
}

#[test]
fn merge_exit_on_conflict_returns_non_zero() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    make_diverged_with_conflict(&tmp);
    tz_in(tmp.path())
        .args(["merge", "feat", "--exit-on-conflict"])
        .assert()
        .failure();
}
