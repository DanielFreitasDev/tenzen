//! Phase 5 integration tests — clone + sync against local Git source repos.
//!
//! Each test builds a Git "source" repo via `gix` (no `git` binary
//! required), then drives `tz clone` / `tz sync` against it as a child
//! process via `assert_cmd`.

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
fn clone_local_path_creates_working_tree() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    init_source_with_commit(&source, "a.txt", b"hello\n");

    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");
    assert!(dest.join(".tenzen").is_dir());
    assert!(dest.join("a.txt").is_file());
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"hello\n");
    assert!(dest
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main")
        .is_file());
    assert!(dest
        .join(".tenzen")
        .join("refs")
        .join("remotes")
        .join("origin")
        .join("main")
        .is_file());
    assert!(dest.join(".tenzen").join("git-map.json").is_file());
    // The config has the origin URL.
    let cfg = fs::read_to_string(dest.join(".tenzen").join("config")).unwrap();
    assert!(cfg.contains("origin"));
    assert!(cfg.contains("file://"));
}

#[test]
fn clone_translates_three_commit_chain() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let c2 = add_commit(&source, c1, "a.txt", b"v2\n", "second", "main");
    let _c3 = add_commit(&source, c2, "a.txt", b"v3\n", "third", "main");

    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");
    let out = tz_in(&dest)
        .arg("history")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("init"), "history missing init:\n{text}");
    assert!(text.contains("second"), "history missing second:\n{text}");
    assert!(text.contains("third"), "history missing third:\n{text}");
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"v3\n");
}

#[test]
fn clone_records_oplog_entry() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    init_source_with_commit(&source, "a.txt", b"x\n");
    let url = source_url(&source);
    let dest = clone_into(workspace.path(), &url, "cloned");
    let out = tz_in(&dest)
        .arg("oplog")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("clone"), "oplog missing clone kind:\n{text}");
    assert!(text.contains(&url), "oplog missing url:\n{text}");
}

#[test]
fn clone_undo_rewinds_to_empty_repo() {
    // Undo of a clone reverts both refs (local + remote-tracking) AND
    // the working tree, since the cloned files were tracked by the
    // clone's snapshot (they're in the index). The user is left with a
    // bare `.tenzen/` and no content.
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    init_source_with_commit(&source, "a.txt", b"hello\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");
    assert!(dest.join("a.txt").is_file());

    tz_in(&dest).arg("undo").assert().success();

    // Refs and working-tree file are all gone.
    assert!(!dest
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main")
        .is_file());
    let remotes_main = dest
        .join(".tenzen")
        .join("refs")
        .join("remotes")
        .join("origin")
        .join("main");
    assert!(!remotes_main.is_file());
    assert!(!dest.join("a.txt").is_file());

    // `.tenzen/` itself stays; redo brings the clone back.
    assert!(dest.join(".tenzen").is_dir());
    tz_in(&dest).arg("redo").assert().success();
    assert!(dest.join("a.txt").is_file());
    assert!(dest
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main")
        .is_file());
}

#[test]
fn clone_multiple_branches_only_checks_out_default() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"a\n");
    // Make a `feat` branch pointing at a new commit off of c1.
    let _c2 = add_commit(&source, c1, "b.txt", b"b\n", "feat", "feat");

    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");
    // Default branch checked out.
    assert!(dest
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("main")
        .is_file());
    assert!(!dest
        .join(".tenzen")
        .join("refs")
        .join("heads")
        .join("feat")
        .is_file());
    // Both remote-tracking branches exist.
    let remotes = dest
        .join(".tenzen")
        .join("refs")
        .join("remotes")
        .join("origin");
    assert!(remotes.join("main").is_file());
    assert!(remotes.join("feat").is_file());
}

#[test]
fn sync_fetch_only_advances_remote_tracking() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");
    let local_main_before =
        fs::read_to_string(dest.join(".tenzen").join("refs").join("heads").join("main")).unwrap();

    // Advance source.
    add_commit(&source, c1, "a.txt", b"v2\n", "second", "main");

    tz_in(&dest)
        .args(["sync", "--fetch-only"])
        .assert()
        .success();

    let local_main_after =
        fs::read_to_string(dest.join(".tenzen").join("refs").join("heads").join("main")).unwrap();
    assert_eq!(
        local_main_before, local_main_after,
        "local main should not advance under --fetch-only"
    );

    // Remote-tracking ref should differ from local main now.
    let remote_main = fs::read_to_string(
        dest.join(".tenzen")
            .join("refs")
            .join("remotes")
            .join("origin")
            .join("main"),
    )
    .unwrap();
    assert_ne!(remote_main, local_main_after);
}

#[test]
fn sync_fast_forwards_clean_history() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    // Source advances.
    add_commit(&source, c1, "a.txt", b"v2\n", "second", "main");

    tz_in(&dest)
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Fast-forwarded"));

    // Local main = remote main now; working tree updated.
    let local =
        fs::read_to_string(dest.join(".tenzen").join("refs").join("heads").join("main")).unwrap();
    let remote = fs::read_to_string(
        dest.join(".tenzen")
            .join("refs")
            .join("remotes")
            .join("origin")
            .join("main"),
    )
    .unwrap();
    assert_eq!(local, remote);
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"v2\n");
}

#[test]
fn sync_ff_only_refuses_when_diverged() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = init_source_with_commit(&source, "a.txt", b"v1\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");

    // Local makes its own commit.
    fs::write(dest.join("local.txt"), b"local\n").unwrap();
    tz_in(&dest).args(["stage", "local.txt"]).assert().success();
    tz_in(&dest)
        .args(["commit", "-m", "local"])
        .assert()
        .success();

    // Source advances along a different line.
    add_commit(&source, c1, "a.txt", b"v2\n", "remote", "main");

    // Explicit --ff-only refuses divergence (default --rebase succeeds —
    // see phase10_network tests for that flow).
    tz_in(&dest)
        .args(["sync", "--ff-only"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not_fast_forward"));
}

#[test]
fn https_url_to_unreachable_host_reports_network_error() {
    // Network transport is now wired (gix's reqwest blocking client),
    // so an unreachable host produces a `network_error`, NOT the old
    // `network_unsupported_scheme`. The actual transport failure is
    // OS/DNS-dependent, but the error type is stable.
    let workspace = TempDir::new().unwrap();
    tz_in(workspace.path())
        .args(["clone", "https://example.invalid/repo.git"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("network_error"));
}

#[test]
fn sync_with_unknown_remote_errors() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    init_source_with_commit(&source, "a.txt", b"x\n");
    let dest = clone_into(workspace.path(), &source_url(&source), "cloned");
    tz_in(&dest)
        .args(["sync", "--remote", "noexist"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("remote_not_found"));
}
