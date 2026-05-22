//! Phase 9 / Milestone F — snapshot tests via `insta`.
//!
//! These tests pin user-visible output structures so that any future
//! tweak to formatting becomes a deliberate review step (run
//! `cargo insta review`) rather than an invisible regression.
//!
//! OIDs and timestamps are replaced by deterministic placeholders before
//! handing the buffer to `insta::assert_snapshot!`.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use tempfile::TempDir;

fn tz_in(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("tz").unwrap();
    cmd.current_dir(dir)
        .env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

fn init(tmp: &TempDir) {
    tz_in(tmp.path()).arg("init").assert().success();
}

fn write(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn stage_commit(tmp: &TempDir, path: &str, body: &str, message: &str) {
    let abs = tmp.path().join(path);
    write(&abs, body);
    tz_in(tmp.path()).args(["stage", path]).assert().success();
    tz_in(tmp.path())
        .args(["commit", "-m", message])
        .assert()
        .success();
}

/// Replaces hex OIDs (64 chars) with `<OID>` and short OIDs (7 chars
/// surrounded by non-hex) with `<SHORT>`, plus ISO timestamps with
/// `<TIME>`, so snapshot output stays stable across runs.
fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        // Try the ISO timestamp pattern before treating leading digits
        // as a hex run, since dates start with digits that are also hex.
        if c.is_ascii_digit() && i + 19 <= bytes.len() && looks_like_iso(&bytes[i..i + 19]) {
            // Skip optional fractional + zone suffix (`.NNN`, `Z`, `+HH:MM`).
            let mut j = i + 19;
            if j < bytes.len() && (bytes[j] as char) == '.' {
                j += 1;
                while j < bytes.len() && (bytes[j] as char).is_ascii_digit() {
                    j += 1;
                }
            }
            if j < bytes.len() {
                let nx = bytes[j] as char;
                if nx == 'Z' {
                    j += 1;
                } else if nx == '+' || nx == '-' {
                    j += 1;
                    while j < bytes.len()
                        && ((bytes[j] as char).is_ascii_digit() || (bytes[j] as char) == ':')
                    {
                        j += 1;
                    }
                }
            }
            out.push_str("<TIME>");
            i = j;
            continue;
        }
        // 64-char hex run → <OID>, 7..8 → <SHORT>, otherwise pass-through.
        if c.is_ascii_hexdigit() {
            let mut j = i;
            while j < bytes.len() && (bytes[j] as char).is_ascii_hexdigit() {
                j += 1;
            }
            let run = j - i;
            if run >= 64 {
                out.push_str("<OID>");
                i += run;
                continue;
            }
            if (7..=8).contains(&run) {
                let before_ok = i == 0 || !(bytes[i - 1] as char).is_ascii_hexdigit();
                let after_ok = j >= bytes.len() || !(bytes[j] as char).is_ascii_hexdigit();
                if before_ok && after_ok {
                    out.push_str("<SHORT>");
                    i = j;
                    continue;
                }
            }
            out.push_str(&text[i..j]);
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn looks_like_iso(b: &[u8]) -> bool {
    // YYYY-MM-DDTHH:MM:SS
    b.len() == 19
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4] == b'-'
        && b[5].is_ascii_digit()
        && b[6].is_ascii_digit()
        && b[7] == b'-'
        && b[8].is_ascii_digit()
        && b[9].is_ascii_digit()
        && (b[10] == b'T' || b[10] == b' ')
        && b[11].is_ascii_digit()
        && b[12].is_ascii_digit()
        && b[13] == b':'
        && b[14].is_ascii_digit()
        && b[15].is_ascii_digit()
        && b[16] == b':'
        && b[17].is_ascii_digit()
        && b[18].is_ascii_digit()
}

#[test]
fn status_clean_repo_snapshot() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "hello.txt", "world\n", "first commit");

    let output = tz_in(tmp.path()).arg("status").assert().success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    insta::assert_snapshot!("status_clean", redact(&stdout));
}

#[test]
fn status_with_staged_and_modified_snapshot() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "tracked.txt", "v1\n", "first");
    // Stage a new file.
    write(&tmp.path().join("new.txt"), "added\n");
    tz_in(tmp.path())
        .args(["stage", "new.txt"])
        .assert()
        .success();
    // Modify the tracked one.
    write(&tmp.path().join("tracked.txt"), "v2\n");
    // Drop an untracked file.
    write(&tmp.path().join("loose.txt"), "wild\n");

    let output = tz_in(tmp.path()).arg("status").assert().success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    insta::assert_snapshot!("status_mixed", redact(&stdout));
}

#[test]
fn oplog_after_two_commits_snapshot() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "a.txt", "1\n", "add a");
    stage_commit(&tmp, "b.txt", "2\n", "add b");

    let output = tz_in(tmp.path()).arg("oplog").assert().success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    insta::assert_snapshot!("oplog_two_commits", redact(&stdout));
}

#[test]
fn diff_unstaged_snapshot() {
    let tmp = TempDir::new().unwrap();
    init(&tmp);
    stage_commit(&tmp, "f.txt", "line1\nline2\nline3\n", "v1");
    write(&tmp.path().join("f.txt"), "line1\nLINE2\nline3\n");

    let output = tz_in(tmp.path()).arg("diff").assert().success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    insta::assert_snapshot!("diff_unstaged_one_line_change", redact(&stdout));
}

#[test]
fn redact_handles_oid_and_time() {
    let sample = "commit 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef at 2025-04-01T12:00:00Z";
    let red = redact(sample);
    assert!(red.contains("<OID>"));
    assert!(red.contains("<TIME>"));
    assert!(!red.contains("0123456789abcdef"));
}

#[test]
fn redact_handles_short_oid() {
    let sample = "[main abc1234] hello";
    let red = redact(sample);
    assert_eq!(red, "[main <SHORT>] hello");
}
