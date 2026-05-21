//! Phase 1 integration tests — the end-to-end flow:
//! `init` → `stage` → `status` → `commit` → `status`, plus the relevant
//! error cases and the `gix` read-only fallback.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

/// Builds a fresh `tz` Command configured to run inside `dir`, with the
/// two identity env vars set to a predictable value.
fn tz_in(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        // Make sure no surrounding HOME-based config leaks in.
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

/// Like [`tz_in`] but with the identity env vars stripped — for tests
/// that need to provoke `missing_identity`.
fn tz_in_no_identity(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env_remove("TENZEN_AUTHOR_NAME")
        .env_remove("TENZEN_AUTHOR_EMAIL");
    cmd
}

fn write(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

#[test]
fn init_creates_expected_layout() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path())
        .arg("init")
        .arg(".")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Initialized empty Tenzen repository",
        ));
    let tenzen = tmp.path().join(".tenzen");
    assert!(tenzen.join("HEAD").is_file());
    assert!(tenzen.join("objects").is_dir());
    assert!(tenzen.join("objects").join("tmp").is_dir());
    assert!(tenzen.join("refs").join("heads").is_dir());
}

#[test]
fn init_in_existing_repo_errors() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    tz_in(tmp.path())
        .args(["init", "."])
        .assert()
        .failure()
        .stderr(predicate::str::contains("repo_already_exists"));
}

#[test]
fn stage_and_status_show_staged_file() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    write(&tmp.path().join("foo.txt"), "hello\n");
    tz_in(tmp.path())
        .args(["stage", "foo.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Staged"))
        .stdout(predicate::str::contains("foo.txt"));
}

#[test]
fn commit_creates_main_branch() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    write(&tmp.path().join("hello.txt"), "hi\n");
    tz_in(tmp.path())
        .args(["stage", "hello.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "initial commit"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[main "));
    let main_ref = tmp
        .path()
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main");
    assert!(main_ref.is_file());
    let oid_line = fs::read_to_string(&main_ref).unwrap();
    assert_eq!(oid_line.trim().len(), 64, "oid should be 64-hex chars");

    tz_in(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("nothing to commit"));
}

#[test]
fn commit_without_identity_errors() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    write(&tmp.path().join("a.txt"), "a\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in_no_identity(tmp.path())
        .args(["commit", "-m", "msg"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("missing_identity"));
}

#[test]
fn commit_with_empty_index_errors() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    tz_in(tmp.path())
        .args(["commit", "-m", "msg"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("empty_commit"));
}

#[test]
fn stage_path_outside_repo_errors() {
    let repo_tmp = TempDir::new().unwrap();
    let other_tmp = TempDir::new().unwrap();
    tz_in(repo_tmp.path())
        .args(["init", "."])
        .assert()
        .success();
    let outside = other_tmp.path().join("foo.txt");
    fs::write(&outside, "x").unwrap();
    tz_in(repo_tmp.path())
        .args(["stage"])
        .arg(&outside)
        .assert()
        .failure()
        .stderr(predicate::str::contains("path_outside_repo"));
}

#[test]
fn modify_after_commit_shows_modified() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    let file = tmp.path().join("hello.txt");
    write(&file, "v1\n");
    tz_in(tmp.path())
        .args(["stage", "hello.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    write(&file, "v2 changed\n");
    tz_in(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Changes not staged"));
}

#[test]
fn unstage_removes_entry_from_index() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    write(&tmp.path().join("a.txt"), "a\n");
    write(&tmp.path().join("b.txt"), "b\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["unstage", "a.txt"])
        .assert()
        .success();
    let stdout = tz_in(tmp.path())
        .arg("status")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("b.txt"),
        "status should still mention b.txt: {text}"
    );
    // a.txt should now be untracked, but NOT in the Staged section.
    let staged_block = text.split("Untracked files:").next().unwrap_or("");
    assert!(
        !staged_block.contains("a.txt"),
        "a.txt should no longer be staged: {text}"
    );
}

#[test]
fn status_in_gix_init_repo() {
    let tmp = TempDir::new().unwrap();
    gix::init(tmp.path()).unwrap();
    tz_in(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Git repository detected"));
}

#[test]
fn stage_in_gix_init_repo_errors() {
    let tmp = TempDir::new().unwrap();
    gix::init(tmp.path()).unwrap();
    write(&tmp.path().join("foo.txt"), "x\n");
    tz_in(tmp.path())
        .args(["stage", "foo.txt"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("git_repo_read_only"));
}

#[test]
fn commit_reads_identity_from_tenzen_config() {
    let tmp = TempDir::new().unwrap();
    tz_in(tmp.path()).args(["init", "."]).assert().success();
    let config = tmp.path().join(".tenzen").join("config");
    write(
        &config,
        "[user]\nname = \"Bob\"\nemail = \"bob@example.com\"\n",
    );
    write(&tmp.path().join("a.txt"), "a\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    // No env vars in this run — config has to supply both fields.
    tz_in_no_identity(tmp.path())
        .args(["commit", "-m", "cfg"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[main "));
}

/// `tz status` invoked outside any repo (neither `.tenzen/` nor `.git/`)
/// errors with `repo_not_found`. This exercises the discover fallthrough.
#[test]
fn status_outside_any_repo_errors() {
    let tmp = TempDir::new().unwrap();
    // Make sure there's no surrounding repo by creating a deeply-nested
    // dir inside the tempdir — `tempfile` uses /tmp on Linux, which is
    // not inside any git/tenzen repo.
    let nested: PathBuf = tmp.path().join("really").join("isolated");
    fs::create_dir_all(&nested).unwrap();
    tz_in(&nested)
        .arg("status")
        .assert()
        .failure()
        .stderr(predicate::str::contains("repo_not_found"));
}
