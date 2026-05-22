//! Phase 6 integration tests — large files, sparse checkout, maintenance.
//!
//! Driven through `tz` as a subprocess; mirrors the harness style of
//! `phase{1..5}.rs`.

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

fn write(path: &Path, body: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn init(tmp: &TempDir) {
    tz_in(tmp.path()).args(["init", "."]).assert().success();
}

fn random_bytes(n: usize, seed: u32) -> Vec<u8> {
    // Deterministic pseudo-random sequence so test failures are
    // reproducible. Cheap LCG; not cryptographic.
    let mut state: u32 = seed.wrapping_add(0x9E37_79B9);
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        out.push((state >> 24) as u8);
    }
    out
}

// ---------- tz large ----------

#[test]
fn large_track_writes_config_and_oplog() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);

    tz_in(tmp.path())
        .args(["large", "track", "*.bin", "videos/*.mp4"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Tracking 2 new"));

    let toml = fs::read_to_string(tmp.path().join(".tenzen/large.toml")).unwrap();
    assert!(toml.contains("*.bin"));
    assert!(toml.contains("videos/*.mp4"));

    tz_in(tmp.path())
        .args(["oplog"])
        .assert()
        .success()
        .stdout(predicate::str::contains("large-track"));
}

#[test]
fn large_track_then_stage_creates_pointer_blob() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .args(["large", "track", "*.bin"])
        .assert()
        .success();

    let body = random_bytes(50_000, 1);
    write(&tmp.path().join("data.bin"), &body);
    tz_in(tmp.path())
        .args(["stage", "data.bin"])
        .assert()
        .success();

    // Loose object that ended up in .tenzen/objects/ should be small
    // (just the pointer-blob envelope).
    let objects_root = tmp.path().join(".tenzen/objects");
    let pointer_blob = find_only_loose_object(&objects_root);
    let blob_meta = fs::metadata(&pointer_blob).unwrap();
    assert!(
        blob_meta.len() < 300,
        "pointer blob should be tiny; got {} bytes",
        blob_meta.len()
    );

    // Large-objects store contains the actual content (50 KiB body).
    let large_root = tmp.path().join(".tenzen/large-objects");
    let large_blob = find_only_large_object(&large_root);
    assert_eq!(fs::read(&large_blob).unwrap(), body);
}

#[test]
fn large_stage_then_commit_then_checkout_round_trips_bytes() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .args(["large", "track", "*.bin"])
        .assert()
        .success();

    let body = random_bytes(20_000, 2);
    write(&tmp.path().join("data.bin"), &body);
    tz_in(tmp.path())
        .args(["stage", "data.bin"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "large"])
        .assert()
        .success();

    // Diverge on a feat branch and come back.
    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feat"])
        .assert()
        .success();
    write(&tmp.path().join("note.txt"), b"feat note\n");
    tz_in(tmp.path())
        .args(["stage", "note.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();

    assert_eq!(fs::read(tmp.path().join("data.bin")).unwrap(), body);
}

#[test]
fn large_status_prints_counts() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .args(["large", "track", "*.bin"])
        .assert()
        .success();
    write(&tmp.path().join("a.bin"), &random_bytes(100, 3));
    write(&tmp.path().join("b.bin"), &random_bytes(200, 4));
    tz_in(tmp.path())
        .args(["stage", "a.bin", "b.bin"])
        .assert()
        .success();

    tz_in(tmp.path())
        .args(["large", "status"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("tracked patterns: 1")
                .and(predicate::str::contains("local large objects: 2")),
        );
}

#[test]
fn large_undo_reverts_track_config() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .args(["large", "track", "*.bin"])
        .assert()
        .success();
    assert!(tmp.path().join(".tenzen/large.toml").is_file());

    tz_in(tmp.path()).args(["undo"]).assert().success();

    // After undo the policy file should be gone (the snapshot before
    // the track had no policy file).
    assert!(
        !tmp.path().join(".tenzen/large.toml").is_file(),
        "undo should have removed the .tenzen/large.toml created by track"
    );
}

// ---------- tz sparse ----------

#[test]
fn sparse_set_materialises_only_matching_paths() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    write(&tmp.path().join("src/main.rs"), b"fn main() {}\n");
    write(&tmp.path().join("docs/readme.md"), b"docs\n");
    tz_in(tmp.path())
        .args(["stage", "src", "docs"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();

    tz_in(tmp.path())
        .args(["sparse", "set", "src/**"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Sparse patterns updated"));

    assert!(tmp.path().join("src/main.rs").is_file());
    assert!(
        !tmp.path().join("docs/readme.md").is_file(),
        "docs/readme.md must be excluded by sparse rules"
    );
}

#[test]
fn sparse_clear_restores_full_worktree() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    write(&tmp.path().join("src/main.rs"), b"fn main() {}\n");
    write(&tmp.path().join("docs/readme.md"), b"docs\n");
    tz_in(tmp.path())
        .args(["stage", "src", "docs"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["sparse", "set", "src/**"])
        .assert()
        .success();
    assert!(!tmp.path().join("docs/readme.md").is_file());

    tz_in(tmp.path())
        .args(["sparse", "clear"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Sparse mode disabled"));

    assert!(tmp.path().join("docs/readme.md").is_file());
}

#[test]
fn sparse_does_not_flag_excluded_files_as_modified() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    write(&tmp.path().join("src/main.rs"), b"fn main() {}\n");
    write(&tmp.path().join("docs/readme.md"), b"docs\n");
    tz_in(tmp.path())
        .args(["stage", "src", "docs"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["sparse", "set", "src/**"])
        .assert()
        .success();

    tz_in(tmp.path())
        .args(["status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("docs/readme.md").not());
}

#[test]
fn sparse_undo_reverts_pattern_and_worktree() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    write(&tmp.path().join("src/main.rs"), b"fn main() {}\n");
    write(&tmp.path().join("docs/readme.md"), b"docs\n");
    tz_in(tmp.path())
        .args(["stage", "src", "docs"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["sparse", "set", "src/**"])
        .assert()
        .success();
    assert!(!tmp.path().join("docs/readme.md").is_file());

    tz_in(tmp.path()).args(["undo"]).assert().success();

    assert!(tmp.path().join("docs/readme.md").is_file());
    let toml = fs::read_to_string(tmp.path().join(".tenzen/large.toml")).unwrap_or_default();
    assert!(
        !toml.contains("src/**"),
        "undo should remove the sparse pattern; got: {toml}"
    );
}

// ---------- maintenance ----------

#[test]
fn maintenance_prunes_unreferenced_large_content() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);

    let large_dir = tmp.path().join(".tenzen/large-objects");
    let orphan_oid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    write(&large_dir.join("aa").join(&orphan_oid[2..]), b"orphan\n");
    let count_before = count_files_under(&large_dir);
    assert_eq!(count_before, 1, "expected one manual orphan");

    tz_in(tmp.path())
        .args(["maintenance"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("large objects pruned: 1")
                .and(predicate::str::contains("Maintenance complete")),
        );

    let count_after = count_files_under(&large_dir);
    assert_eq!(count_after, 0);
}

#[test]
fn maintenance_keeps_reachable_objects() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path())
        .args(["large", "track", "*.bin"])
        .assert()
        .success();
    let body = random_bytes(1_000, 6);
    write(&tmp.path().join("kept.bin"), &body);
    tz_in(tmp.path())
        .args(["stage", "kept.bin"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "keep"])
        .assert()
        .success();

    tz_in(tmp.path())
        .args(["maintenance"])
        .assert()
        .success()
        .stdout(predicate::str::contains("large objects pruned: 0"));
}

#[test]
fn maintenance_preserves_objects_referenced_by_oplog_snapshots() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);

    write(&tmp.path().join("a.txt"), b"v1\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "initial"])
        .assert()
        .success();

    tz_in(tmp.path())
        .args(["branch", "create", "feat"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "feat"])
        .assert()
        .success();
    write(&tmp.path().join("a.txt"), b"v2\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "feature"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["branch", "switch", "main"])
        .assert()
        .success();
    tz_in(tmp.path()).args(["merge", "feat"]).assert().success();

    tz_in(tmp.path())
        .args(["restore", "op-2"])
        .assert()
        .success();
    tz_in(tmp.path()).args(["maintenance"]).assert().success();
    tz_in(tmp.path())
        .args(["restore", "op-8"])
        .assert()
        .success();

    assert_eq!(fs::read(tmp.path().join("a.txt")).unwrap(), b"v2\n");
}

#[test]
fn maintenance_run_records_oplog_entry_with_counts() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    tz_in(tmp.path()).args(["maintenance"]).assert().success();
    tz_in(tmp.path())
        .args(["oplog"])
        .assert()
        .success()
        .stdout(predicate::str::contains("maintenance"));
}

// ---------- status fast-path ----------

#[test]
fn status_clean_after_commit_with_unchanged_files() {
    // Behavioural test: after a commit the mtime/size match what the
    // index recorded, so the fast-path applies and reports nothing.
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    write(&tmp.path().join("a.txt"), b"hello\n");
    tz_in(tmp.path())
        .args(["stage", "a.txt"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    tz_in(tmp.path())
        .args(["status"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("modified")
                .not()
                .and(predicate::str::contains("staged").not()),
        );
}

// ---------- helpers ----------

fn find_only_loose_object(root: &Path) -> std::path::PathBuf {
    let mut hits = Vec::new();
    for fanout in fs::read_dir(root).unwrap() {
        let fanout = fanout.unwrap();
        let name = fanout.file_name();
        if name == "tmp" || !fanout.file_type().unwrap().is_dir() {
            continue;
        }
        for inner in fs::read_dir(fanout.path()).unwrap() {
            hits.push(inner.unwrap().path());
        }
    }
    assert_eq!(
        hits.len(),
        1,
        "expected exactly one loose object, found {hits:?}"
    );
    hits.into_iter().next().unwrap()
}

fn find_only_large_object(root: &Path) -> std::path::PathBuf {
    let mut hits = Vec::new();
    for fanout in fs::read_dir(root).unwrap() {
        let fanout = fanout.unwrap();
        let name = fanout.file_name();
        if name == "tmp" || !fanout.file_type().unwrap().is_dir() {
            continue;
        }
        for inner in fs::read_dir(fanout.path()).unwrap() {
            hits.push(inner.unwrap().path());
        }
    }
    assert_eq!(
        hits.len(),
        1,
        "expected exactly one large object, found {hits:?}"
    );
    hits.into_iter().next().unwrap()
}

fn count_files_under(root: &Path) -> usize {
    if !root.is_dir() {
        return 0;
    }
    let mut total = 0;
    for fanout in fs::read_dir(root).unwrap() {
        let fanout = fanout.unwrap();
        let name = fanout.file_name();
        if name == "tmp" || !fanout.file_type().unwrap().is_dir() {
            continue;
        }
        for inner in fs::read_dir(fanout.path()).unwrap() {
            if inner.unwrap().file_type().unwrap().is_file() {
                total += 1;
            }
        }
    }
    total
}
