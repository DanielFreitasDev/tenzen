//! Phase 13 — rebase: change-ids, `tz commit --amend` with
//! descendant auto-rebase, and `tz history rewrite`.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;
use tenzen_core::{Object, ObjectId, Repository};

fn tz_in(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

fn init_with_commit(repo: &Path, file: &str, body: &[u8], msg: &str) -> ObjectId {
    tz_in(repo).arg("init").assert().success();
    fs::write(repo.join(file), body).unwrap();
    tz_in(repo).args(["stage", file]).assert().success();
    tz_in(repo).args(["commit", "-m", msg]).assert().success();
    let r = Repository::open(repo).unwrap();
    match r.refs().read_head().unwrap() {
        tenzen_core::HeadState::Symref {
            target: Some(oid), ..
        }
        | tenzen_core::HeadState::Detached(oid) => oid,
        tenzen_core::HeadState::Symref { .. } => panic!("HEAD has no target after first commit"),
    }
}

fn head_oid(repo: &Path) -> ObjectId {
    let r = Repository::open(repo).unwrap();
    match r.refs().read_head().unwrap() {
        tenzen_core::HeadState::Symref {
            target: Some(oid), ..
        }
        | tenzen_core::HeadState::Detached(oid) => oid,
        tenzen_core::HeadState::Symref { .. } => panic!("HEAD has no target"),
    }
}

fn change_id_of(repo: &Path, oid: ObjectId) -> Option<ObjectId> {
    let r = Repository::open(repo).unwrap();
    match r.store().read(oid).unwrap() {
        Object::Commit(c) => c.change_id,
        _ => None,
    }
}

#[test]
fn fresh_commits_carry_a_change_id_header() {
    let tmp = TempDir::new().unwrap();
    let oid = init_with_commit(tmp.path(), "a.txt", b"v1\n", "init");
    assert!(change_id_of(tmp.path(), oid).is_some());
}

#[test]
fn linear_chain_inherits_first_parent_change_id() {
    let tmp = TempDir::new().unwrap();
    let c1 = init_with_commit(tmp.path(), "a.txt", b"v1\n", "init");

    fs::write(tmp.path().join("b.txt"), b"v1\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "add b"])
        .assert()
        .success();
    let c2 = head_oid(tmp.path());

    let id1 = change_id_of(tmp.path(), c1).unwrap();
    let id2 = change_id_of(tmp.path(), c2).unwrap();
    assert_eq!(
        id1, id2,
        "linear-chain commits should share their first-parent's change-id"
    );
}

#[test]
fn amend_preserves_change_id_and_creates_new_oid() {
    let tmp = TempDir::new().unwrap();
    let c1 = init_with_commit(tmp.path(), "a.txt", b"v1\n", "init");
    let id1 = change_id_of(tmp.path(), c1).unwrap();

    // Change the working file and amend.
    fs::write(tmp.path().join("a.txt"), b"v1-amended\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "--amend", "-m", "init (amended)"])
        .assert()
        .success();

    let new_head = head_oid(tmp.path());
    assert_ne!(c1, new_head, "amend must produce a different OID");
    let id_new = change_id_of(tmp.path(), new_head).unwrap();
    assert_eq!(id1, id_new, "amend must preserve change-id");
}

#[test]
fn amend_rebases_descendants_via_repository_api() {
    use tenzen_core::Identity;

    let tmp = TempDir::new().unwrap();
    // Use the Repository API directly so we can set up a precise
    // descendant chain without relying on CLI branch positioning.
    let repo = Repository::init(tmp.path()).unwrap();
    let identity = Identity::with_time(
        "Alice".to_string(),
        "alice@example.com".to_string(),
        1_700_000_000,
    );

    // c1 — initial commit
    fs::write(tmp.path().join("a.txt"), b"a\n").unwrap();
    repo.stage(&[&tmp.path().join("a.txt")]).unwrap();
    let c1 = repo.commit("first", &identity).unwrap();

    // c2 — child
    fs::write(tmp.path().join("b.txt"), b"b\n").unwrap();
    repo.stage(&[&tmp.path().join("b.txt")]).unwrap();
    let c2 = repo.commit("second", &identity).unwrap();

    // c3 — grandchild
    fs::write(tmp.path().join("c.txt"), b"c\n").unwrap();
    repo.stage(&[&tmp.path().join("c.txt")]).unwrap();
    let c3 = repo.commit("third", &identity).unwrap();

    // Move main back to c1 so c2/c3 become "descendants of the
    // commit-to-amend" once we reset HEAD to point at c1.
    repo.refs().write_branch("main", c1).unwrap();
    // Track c2 and c3 via a side branch so amend's auto-rebase finds
    // them as descendants.
    repo.refs().write_branch("side", c3).unwrap();

    // Now amend c1 with a new message + a change to a.txt.
    fs::write(tmp.path().join("a.txt"), b"a-amended\n").unwrap();
    repo.stage(&[&tmp.path().join("a.txt")]).unwrap();
    let amend = repo
        .commit_amend(Some("first (amended)"), &identity)
        .unwrap();

    // c1 → new_oid; c2 and c3 should have been re-applied on top.
    let original_change_id = change_id_of(tmp.path(), c1).unwrap();
    let new_change_id = change_id_of(tmp.path(), amend.new_oid).unwrap();
    assert_eq!(
        original_change_id, new_change_id,
        "amend must preserve change-id"
    );
    assert_eq!(
        amend.descendant_rewrites.len(),
        2,
        "expected 2 descendant rewrites (c2, c3), got {}: {:?}",
        amend.descendant_rewrites.len(),
        amend.descendant_rewrites,
    );

    // Each rewritten descendant must carry its original change-id.
    let id_c2 = change_id_of(tmp.path(), c2).unwrap();
    let id_c3 = change_id_of(tmp.path(), c3).unwrap();
    let new_c2 = amend.descendant_rewrites[0].new;
    let new_c3 = amend.descendant_rewrites[1].new;
    assert_eq!(
        change_id_of(tmp.path(), new_c2),
        Some(id_c2),
        "rewritten c2 must preserve its change-id"
    );
    assert_eq!(
        change_id_of(tmp.path(), new_c3),
        Some(id_c3),
        "rewritten c3 must preserve its change-id"
    );
}

#[test]
fn history_rewrite_with_plan_reorders_commits() {
    let tmp = TempDir::new().unwrap();
    let _c1 = init_with_commit(tmp.path(), "a.txt", b"v1\n", "alpha");

    fs::write(tmp.path().join("b.txt"), b"v1\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "b.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "bravo"])
        .assert()
        .success();
    let c2 = head_oid(tmp.path());

    fs::write(tmp.path().join("c.txt"), b"v1\n").unwrap();
    tz_in(tmp.path())
        .args(["stage", "c.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "charlie"])
        .assert()
        .success();
    let c3 = head_oid(tmp.path());

    // Plan file: drop `bravo` (keep alpha and charlie).
    let plan_path = tmp.path().join("rewrite.plan");
    fs::write(
        &plan_path,
        format!("drop {}\npick {}\n", &c2.to_hex()[..7], &c3.to_hex()[..7]),
    )
    .unwrap();

    tz_in(tmp.path())
        .args([
            "history",
            "rewrite",
            "--depth",
            "2",
            "--plan",
            plan_path.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("rewrite"));

    // After: the file from `bravo` should be gone, charlie's still present.
    assert!(!tmp.path().join("b.txt").exists());
    assert!(tmp.path().join("c.txt").is_file());
}
