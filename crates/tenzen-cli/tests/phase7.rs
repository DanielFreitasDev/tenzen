//! Phase 7 integration tests — SHA-256 commits, signing, and versioned
//! dependencies.
//!
//! Driven through `tz` as a subprocess; mirrors the harness style of
//! `phase{1..6}.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Stdcmd;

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

fn write(path: &Path, body: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn init(tmp: &TempDir) {
    tz_in(tmp.path()).args(["init", "."]).assert().success();
}

// ---------- `tz config signing` ----------

#[test]
fn config_signing_on_writes_table_and_oplog() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);

    tz_in(tmp.path())
        .args(["config", "signing", "on"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Signing enabled"));

    let cfg = fs::read_to_string(tmp.path().join(".tenzen/config")).unwrap();
    assert!(cfg.contains("[signing]"));
    assert!(cfg.contains("enabled = true"));

    tz_in(tmp.path())
        .args(["oplog"])
        .assert()
        .success()
        .stdout(predicate::str::contains("config-signing-toggled"));
}

#[test]
fn config_signing_undo_reverts_table() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);

    tz_in(tmp.path())
        .args(["config", "signing", "on"])
        .assert()
        .success();
    let cfg_after = fs::read_to_string(tmp.path().join(".tenzen/config")).unwrap();
    assert!(cfg_after.contains("enabled = true"));

    tz_in(tmp.path()).args(["undo"]).assert().success();

    let cfg_reverted = fs::read_to_string(tmp.path().join(".tenzen/config")).unwrap_or_default();
    assert!(
        !cfg_reverted.contains("enabled = true"),
        "expected [signing] table to be gone after undo, got: {cfg_reverted}"
    );
}

// ---------- commit signing ----------

/// Generates a passphrase-less Ed25519 keypair via `ssh-keygen`.
fn make_ed25519_key(dir: &Path, name: &str) -> PathBuf {
    let key_path = dir.join(name);
    let status = Stdcmd::new("ssh-keygen")
        .args(["-t", "ed25519", "-N", ""])
        .arg("-f")
        .arg(&key_path)
        .arg("-q")
        .status()
        .expect("ssh-keygen must be available on PATH");
    assert!(status.success(), "ssh-keygen failed");
    key_path
}

fn enable_signing_with_key(repo_root: &Path, key_path: &Path) {
    use std::fmt::Write as _;

    let cfg_path = repo_root.join(".tenzen/config");
    let mut body = fs::read_to_string(&cfg_path).unwrap_or_default();
    // Append a `[signing]` block. The lib tolerates duplicate sections
    // because `RawConfig` only sees the first occurrence, but in fresh
    // tests the file has no `[signing]` block yet.
    let _ = write!(
        body,
        "\n[signing]\nenabled = true\nkey_path = \"{}\"\n",
        key_path.display()
    );
    fs::write(&cfg_path, body).unwrap();
}

#[test]
fn commit_without_signing_omits_gpgsig() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    write(&tmp.path().join("a.txt"), b"hi\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();

    let objects_root = tmp.path().join(".tenzen/objects");
    let commit_bytes = read_only_commit_object(&objects_root);
    let body = std::str::from_utf8(&commit_bytes).unwrap();
    assert!(!body.contains("gpgsig"), "unexpected gpgsig: {body}");
}

#[test]
fn commit_with_signing_embeds_gpgsig() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    let key = make_ed25519_key(tmp.path(), "id_tz");
    enable_signing_with_key(tmp.path(), &key);

    write(&tmp.path().join("a.txt"), b"hello\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "signed init"])
        .assert()
        .success();

    let objects_root = tmp.path().join(".tenzen/objects");
    let commit_bytes = read_only_commit_object(&objects_root);
    let body = std::str::from_utf8(&commit_bytes).unwrap();
    assert!(
        body.contains("gpgsig -----BEGIN SSH SIGNATURE-----"),
        "expected SSH gpgsig header; got: {body}"
    );
    assert!(body.contains("-----END SSH SIGNATURE-----"));
}

#[test]
fn commit_with_signing_missing_key_errors() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    // Enable signing but point at a non-existent key path.
    let bogus = tmp.path().join("does-not-exist");
    enable_signing_with_key(tmp.path(), &bogus);
    write(&tmp.path().join("a.txt"), b"x\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();

    tz_in(tmp.path())
        .args(["commit", "-m", "should fail"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("signing key not found"));
}

// ---------- `tz dependency` ----------

mod git_fixture {
    //! Minimal helpers for building a Git source repo via `gix`.

    use std::path::Path;

    pub fn make_signature() -> gix::actor::Signature {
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

    pub fn write_blob(repo: &gix::Repository, body: &[u8]) -> gix::ObjectId {
        repo.write_blob(body).unwrap().detach()
    }

    pub fn write_tree_one(
        repo: &gix::Repository,
        name: &str,
        blob: gix::ObjectId,
    ) -> gix::ObjectId {
        use gix::objs::tree::{Entry, EntryKind};
        let mut tree = gix::objs::Tree::default();
        tree.entries.push(Entry {
            mode: EntryKind::Blob.into(),
            filename: name.as_bytes().into(),
            oid: blob,
        });
        repo.write_object(&tree).unwrap().detach()
    }

    pub fn write_commit(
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

    pub fn set_head(repo: &gix::Repository, branch: &str, commit: gix::ObjectId) {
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

    pub fn init_source(path: &Path, file: &str, body: &[u8]) -> gix::ObjectId {
        let repo = gix::init_bare(path).unwrap();
        let blob = write_blob(&repo, body);
        let tree = write_tree_one(&repo, file, blob);
        let commit = write_commit(&repo, tree, vec![], "init");
        set_head(&repo, "main", commit);
        commit
    }

    pub fn add_commit(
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

    pub fn source_url(source_dir: &Path) -> String {
        format!("file://{}", source_dir.display())
    }
}

#[test]
fn dependency_add_clones_and_writes_lock() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    git_fixture::init_source(&source, "a.txt", b"hi\n");

    let parent = workspace.path().join("parent");
    fs::create_dir(&parent).unwrap();
    tz_in(&parent).args(["init", "."]).assert().success();

    let url = git_fixture::source_url(&source);
    tz_in(&parent)
        .args(["dependency", "add", "libs/parser", &url, "--ref", "main"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Added dependency libs/parser"));

    assert!(parent.join("libs/parser/.tenzen").is_dir());
    let manifest = fs::read_to_string(parent.join(".tenzen/dependencies.toml")).unwrap();
    assert!(manifest.contains("libs/parser"));
    assert!(manifest.contains(&url));

    let lock = fs::read_to_string(parent.join("tenzen.lock")).unwrap();
    assert!(lock.contains("libs/parser"));
    assert!(lock.contains("resolved_commit"));

    tz_in(&parent)
        .args(["oplog"])
        .assert()
        .success()
        .stdout(predicate::str::contains("dependency-add"));
}

#[test]
fn dependency_add_duplicate_path_errors() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    git_fixture::init_source(&source, "a.txt", b"hi\n");

    let parent = workspace.path().join("parent");
    fs::create_dir(&parent).unwrap();
    tz_in(&parent).args(["init", "."]).assert().success();

    let url = git_fixture::source_url(&source);
    tz_in(&parent)
        .args(["dependency", "add", "libs/x", &url, "--ref", "main"])
        .assert()
        .success();
    tz_in(&parent)
        .args(["dependency", "add", "libs/x", &url, "--ref", "main"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("already").or(predicate::str::contains("already tracked")),
        );
}

#[test]
fn dependency_lock_is_deterministic() {
    let workspace = TempDir::new().unwrap();
    let source_a = workspace.path().join("a.git");
    let source_z = workspace.path().join("z.git");
    git_fixture::init_source(&source_a, "a.txt", b"a\n");
    git_fixture::init_source(&source_z, "z.txt", b"z\n");

    let url_a = git_fixture::source_url(&source_a);
    let url_z = git_fixture::source_url(&source_z);

    // Repo 1: add in order a, z.
    let r1 = workspace.path().join("r1");
    fs::create_dir(&r1).unwrap();
    tz_in(&r1).args(["init", "."]).assert().success();
    tz_in(&r1)
        .args(["dependency", "add", "a", &url_a, "--ref", "main"])
        .assert()
        .success();
    tz_in(&r1)
        .args(["dependency", "add", "z", &url_z, "--ref", "main"])
        .assert()
        .success();
    tz_in(&r1).args(["dependency", "lock"]).assert().success();
    let bytes1 = fs::read(r1.join("tenzen.lock")).unwrap();

    // Repo 2: add in order z, a.
    let r2 = workspace.path().join("r2");
    fs::create_dir(&r2).unwrap();
    tz_in(&r2).args(["init", "."]).assert().success();
    tz_in(&r2)
        .args(["dependency", "add", "z", &url_z, "--ref", "main"])
        .assert()
        .success();
    tz_in(&r2)
        .args(["dependency", "add", "a", &url_a, "--ref", "main"])
        .assert()
        .success();
    tz_in(&r2).args(["dependency", "lock"]).assert().success();
    let bytes2 = fs::read(r2.join("tenzen.lock")).unwrap();

    assert_eq!(bytes1, bytes2, "tenzen.lock must be order-independent");
}

#[test]
fn dependency_undo_reverts_manifest_and_lock() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    git_fixture::init_source(&source, "a.txt", b"hi\n");

    let parent = workspace.path().join("parent");
    fs::create_dir(&parent).unwrap();
    tz_in(&parent).args(["init", "."]).assert().success();

    let url = git_fixture::source_url(&source);
    tz_in(&parent)
        .args(["dependency", "add", "libs/x", &url, "--ref", "main"])
        .assert()
        .success();
    assert!(parent.join(".tenzen/dependencies.toml").is_file());
    assert!(parent.join("tenzen.lock").is_file());

    tz_in(&parent).args(["undo"]).assert().success();

    assert!(
        !parent.join(".tenzen/dependencies.toml").is_file(),
        ".tenzen/dependencies.toml should be removed by undo"
    );
    assert!(
        !parent.join("tenzen.lock").is_file(),
        "tenzen.lock should be removed by undo"
    );
    // The cloned working tree at libs/x/ is intentionally NOT torn down
    // — undo only versions the manifest + lockfile.
    assert!(parent.join("libs/x/.tenzen").is_dir());
}

#[test]
fn dependency_update_advances_lockfile_when_branch_moves() {
    let workspace = TempDir::new().unwrap();
    let source = workspace.path().join("source.git");
    let c1 = git_fixture::init_source(&source, "a.txt", b"v1\n");

    let parent = workspace.path().join("parent");
    fs::create_dir(&parent).unwrap();
    tz_in(&parent).args(["init", "."]).assert().success();

    let url = git_fixture::source_url(&source);
    tz_in(&parent)
        .args(["dependency", "add", "libs/x", &url, "--ref", "main"])
        .assert()
        .success();

    let lock_before = fs::read_to_string(parent.join("tenzen.lock")).unwrap();
    let resolved_before = extract_resolved_commit(&lock_before);

    // Advance the upstream by one commit on `main`.
    git_fixture::add_commit(&source, c1, "a.txt", b"v2\n", "second", "main");

    tz_in(&parent)
        .args(["dependency", "update"])
        .assert()
        .success();

    let lock_after = fs::read_to_string(parent.join("tenzen.lock")).unwrap();
    let resolved_after = extract_resolved_commit(&lock_after);
    assert_ne!(
        resolved_before, resolved_after,
        "lockfile resolved_commit should advance after upstream moves"
    );
}

// ---------- helpers ----------

/// Returns the bytes of the single loose commit object on disk.
///
/// Walks `.tenzen/objects/` and returns the *commit* loose object body.
/// Used by the gpgsig assertions to decode the on-disk commit envelope.
fn read_only_commit_object(objects_root: &Path) -> Vec<u8> {
    // Object layout is `<prefix>/<suffix>` of the hex OID. We don't need
    // to be efficient — just walk and find the commit whose body starts
    // with "tree ".
    let mut found = None;
    for shard in fs::read_dir(objects_root).unwrap() {
        let shard = shard.unwrap();
        if !shard.file_type().unwrap().is_dir() {
            continue;
        }
        for entry in fs::read_dir(shard.path()).unwrap() {
            let entry = entry.unwrap();
            let bytes = fs::read(entry.path()).unwrap();
            // Each object is stored as `<kind> <size>\0<body>` per
            // `Object::encode` in tenzen-core.
            if let Some(nul) = bytes.iter().position(|&b| b == 0) {
                let header = std::str::from_utf8(&bytes[..nul]).unwrap();
                if header.starts_with("commit ") {
                    found = Some(bytes[nul + 1..].to_vec());
                    break;
                }
            }
        }
        if found.is_some() {
            break;
        }
    }
    found.expect("no commit object found under .tenzen/objects/")
}

/// Pulls the first `resolved_commit = "<hex>"` value out of a TOML
/// lockfile body. Returns the 64-char hex.
fn extract_resolved_commit(toml: &str) -> String {
    for line in toml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("resolved_commit") {
            // Shape: `resolved_commit = "<hex>"`
            if let Some(eq) = rest.find('=') {
                let val = rest[eq + 1..].trim().trim_matches('"');
                return val.to_string();
            }
        }
    }
    panic!("no resolved_commit field found in lockfile:\n{toml}")
}
