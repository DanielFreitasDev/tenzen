//! Phase 10 — network: `tz push`, sync with `--rebase` / `--merge`,
//! HTTP/SSH transport wiring.
//!
//! Tests use local bare Git repos created via `gix` so they don't need
//! a running daemon or external dependencies. The transport features
//! are enabled regardless, so URL parsing of `https://`, `ssh://`, and
//! `git://` succeeds and reaches the transport layer (which then fails
//! with a `network_error` instead of `network_unsupported_scheme`).

use std::fs;
use std::path::{Path, PathBuf};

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

fn make_signature() -> gix::actor::Signature {
    gix::actor::Signature {
        name: "Alice".into(),
        email: "alice@example.com".into(),
        time: gix::date::Time {
            seconds: 1_700_000_000,
            offset: 0,
            sign: gix::date::time::Sign::Plus,
        },
    }
}

fn write_blob(repo: &gix::Repository, body: &[u8]) -> gix::ObjectId {
    repo.write_blob(body).unwrap().detach()
}

fn write_tree_one(repo: &gix::Repository, name: &str, blob: gix::ObjectId) -> gix::ObjectId {
    use gix::objs::tree::{Entry, EntryKind};
    let mut tree = gix::objs::Tree::default();
    tree.entries.push(Entry {
        mode: EntryKind::Blob.into(),
        filename: name.as_bytes().into(),
        oid: blob,
    });
    repo.write_object(&tree).unwrap().detach()
}

fn write_commit(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    parents: Vec<gix::ObjectId>,
    message: &str,
) -> gix::ObjectId {
    let sig = make_signature();
    let c = gix::objs::Commit {
        tree,
        parents: parents.into_iter().collect(),
        author: sig.clone(),
        committer: sig,
        encoding: None,
        message: message.as_bytes().into(),
        extra_headers: vec![],
    };
    repo.write_object(&c).unwrap().detach()
}

fn set_head(repo: &gix::Repository, branch: &str, commit: gix::ObjectId) {
    use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit};
    let full = format!("refs/heads/{branch}");
    let edit = RefEdit {
        change: Change::Update {
            log: LogChange::default(),
            expected: PreviousValue::Any,
            new: gix::refs::Target::Object(commit),
        },
        name: full.try_into().unwrap(),
        deref: false,
    };
    repo.edit_references([edit]).unwrap();
}

fn init_source_with_commit(path: &Path, file: &str, body: &[u8]) -> gix::ObjectId {
    let repo = gix::init_bare(path).unwrap();
    let blob = write_blob(&repo, body);
    let tree = write_tree_one(&repo, file, blob);
    let commit = write_commit(&repo, tree, vec![], "init");
    set_head(&repo, "main", commit);
    commit
}

fn add_commit(
    source_path: &Path,
    parent: gix::ObjectId,
    file: &str,
    body: &[u8],
    message: &str,
    branch: &str,
) -> gix::ObjectId {
    let repo = gix::open(source_path).unwrap();
    let blob = write_blob(&repo, body);
    let tree = write_tree_one(&repo, file, blob);
    let commit = write_commit(&repo, tree, vec![parent], message);
    set_head(&repo, branch, commit);
    commit
}

fn source_url(source_dir: &Path) -> String {
    format!("file://{}", source_dir.display())
}

fn clone_into(parent_dir: &Path, url: &str, dest_name: &str) -> PathBuf {
    tz_in(parent_dir)
        .args(["clone", url, dest_name])
        .assert()
        .success();
    parent_dir.join(dest_name)
}

#[test]
fn push_writes_new_branch_to_local_bare_remote() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    // Add a local commit that the remote doesn't have yet.
    fs::write(dest.join("local.txt"), b"local\n").unwrap();
    tz_in(&dest).args(["stage", "local.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local addition"])
        .assert()
        .success();

    // Push back to origin.
    tz_in(&dest)
        .arg("push")
        .assert()
        .success()
        .stdout(predicate::str::contains("Pushed origin/main"));

    // Open the source and verify it now carries the new commit on main.
    let source_repo = gix::open(&source).unwrap();
    let main_ref = source_repo.find_reference("refs/heads/main").unwrap();
    let head_oid = main_ref.into_fully_peeled_id().unwrap().detach();
    let head_obj = source_repo.find_object(head_oid).unwrap();
    let head_commit = head_obj.try_into_commit().unwrap();
    let decoded = head_commit.decode().unwrap();
    let msg = std::str::from_utf8(decoded.message).unwrap();
    assert!(
        msg.contains("local addition"),
        "remote tip does not carry pushed commit: {msg:?}"
    );
}

#[test]
fn push_already_up_to_date_when_no_new_commits() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    tz_in(&dest)
        .arg("push")
        .assert()
        .success()
        .stdout(predicate::str::contains("already up-to-date"));
}

#[test]
fn push_refuses_non_fast_forward_without_force() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    // Source advances independently.
    add_commit(&source, c1, "a.txt", b"v2-remote\n", "remote tip", "main");

    // Local also makes a different commit.
    fs::write(dest.join("local.txt"), b"local\n").unwrap();
    tz_in(&dest).args(["stage", "local.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local"])
        .assert()
        .success();

    tz_in(&dest)
        .arg("push")
        .assert()
        .success()
        .stdout(predicate::str::contains("not a fast-forward"));
}

#[test]
fn push_force_overwrites_non_fast_forward_tip() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    add_commit(&source, c1, "a.txt", b"v2-remote\n", "remote tip", "main");

    fs::write(dest.join("local.txt"), b"local\n").unwrap();
    tz_in(&dest).args(["stage", "local.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local"])
        .assert()
        .success();

    tz_in(&dest)
        .args(["push", "--force"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Pushed origin/main"));
}

#[test]
fn sync_default_rebases_local_commits_on_top_of_remote() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    // Local commit
    fs::write(dest.join("local.txt"), b"local body\n").unwrap();
    tz_in(&dest).args(["stage", "local.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local"])
        .assert()
        .success();

    // Remote advances independently.
    add_commit(
        &source,
        c1,
        "remote.txt",
        b"remote body\n",
        "remote work",
        "main",
    );

    tz_in(&dest)
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Rebased 1 commits"));

    // After rebase the working tree carries both files.
    assert!(dest.join("local.txt").is_file());
    assert!(dest.join("remote.txt").is_file());
}

#[test]
fn sync_merge_creates_merge_commit_on_divergence() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    fs::write(dest.join("local.txt"), b"local body\n").unwrap();
    tz_in(&dest).args(["stage", "local.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local"])
        .assert()
        .success();

    add_commit(
        &source,
        c1,
        "remote.txt",
        b"remote body\n",
        "remote work",
        "main",
    );

    tz_in(&dest)
        .args(["sync", "--merge"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Merged main"));
    assert!(dest.join("local.txt").is_file());
    assert!(dest.join("remote.txt").is_file());
}

#[test]
fn sync_rebase_with_conflict_leaves_index_conflicted() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    // Both sides change the same file differently.
    fs::write(dest.join("a.txt"), b"v2-local\n").unwrap();
    tz_in(&dest).args(["stage", "a.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local change"])
        .assert()
        .success();

    add_commit(
        &source,
        c1,
        "a.txt",
        b"v2-remote\n",
        "remote change",
        "main",
    );

    tz_in(&dest)
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Conflicts left in main"));
}
