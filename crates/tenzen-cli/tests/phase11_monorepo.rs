//! Phase 11 — monorepo: auto large-file routing, opportunistic
//! maintenance, size-based large-file rules.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use tempfile::TempDir;
use tenzen_core::LargePolicyConfig;

fn tz_in(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

#[test]
fn stage_with_min_size_routes_big_files_to_large_store() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();

    tz_in(repo).arg("init").assert().success();

    // Configure: any file >= 1024 bytes goes to the large-file store.
    let mut policy = LargePolicyConfig::load(repo).unwrap();
    policy.large.min_size_bytes = Some(1024);
    policy.save(repo).unwrap();

    // Small file — stays a regular blob.
    fs::write(repo.join("small.txt"), b"hello\n").unwrap();
    // Large file — routed to large store via the size threshold.
    let big = vec![b'x'; 2048];
    fs::write(repo.join("big.bin"), &big).unwrap();

    tz_in(repo)
        .args(["stage", "small.txt", "big.bin"])
        .assert()
        .success();

    // The large-file store should now contain the big file's content.
    let large_dir = repo.join(".tenzen/large-objects");
    let mut count = 0u32;
    count_files(&large_dir, &mut count);
    assert!(
        count >= 1,
        "expected at least one large-store entry, found {count}"
    );
}

fn count_files(dir: &Path, count: &mut u32) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() {
                *count += 1;
            } else if p.is_dir() {
                count_files(&p, count);
            }
        }
    }
}

#[test]
fn maintenance_state_round_trips_through_disk() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    tz_in(repo).arg("init").assert().success();

    // Initially: no state file
    let state_path = repo.join(".tenzen/maintenance/state.json");
    assert!(!state_path.exists());

    // After a mutating command, the main.rs hook should populate it.
    fs::write(repo.join("a.txt"), b"x\n").unwrap();
    tz_in(repo).args(["stage", "a.txt"]).assert().success();

    // The hook ran with ops_since_last=1; state file should exist.
    assert!(
        state_path.exists(),
        "maintenance/state.json should exist after a mutating command"
    );
    let text = fs::read_to_string(&state_path).unwrap();
    assert!(text.contains("ops_since_last"));
}

#[test]
fn min_size_bytes_persists_through_toml_round_trip() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    fs::create_dir_all(repo.join(".tenzen")).unwrap();
    let mut cfg = LargePolicyConfig::default();
    cfg.large.min_size_bytes = Some(4096);
    cfg.save(repo).unwrap();

    let reloaded = LargePolicyConfig::load(repo).unwrap();
    assert_eq!(reloaded.large.min_size_bytes, Some(4096));
}
