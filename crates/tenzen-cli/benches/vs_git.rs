//! End-to-end benchmarks comparing `tz` against system `git`.
//!
//! These measure CLI invocation latency (fork + exec + work), not the
//! efficiency of `tenzen-core` algorithms in isolation. That is exactly
//! what end users experience, so it is the honest comparison.
//!
//! Each function tries to find a system `git` binary; when missing, the
//! `git` arm of the comparison is silently skipped (we still run the
//! `tz` arm so the bench file is useful in CI containers without git).
//!
//! Run with `cargo bench -p tenzen-cli --bench vs_git`.

#![allow(missing_docs)] // criterion macros expand to undocumented items.

use std::process::Command;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use tempfile::TempDir;

const TZ: &str = env!("CARGO_BIN_EXE_tz");

fn git_available() -> bool {
    Command::new("git").arg("--version").output().is_ok()
}

fn tz_env(cmd: &mut Command) {
    cmd.env("TENZEN_AUTHOR_NAME", "Alice")
        .env("TENZEN_AUTHOR_EMAIL", "alice@example.com")
        .env_remove("XDG_CONFIG_HOME");
}

fn git_env(cmd: &mut Command) {
    cmd.env("GIT_AUTHOR_NAME", "Alice")
        .env("GIT_AUTHOR_EMAIL", "alice@example.com")
        .env("GIT_COMMITTER_NAME", "Alice")
        .env("GIT_COMMITTER_EMAIL", "alice@example.com")
        .env("HOME", "/dev/null")
        .env("XDG_CONFIG_HOME", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
}

fn bench_init(c: &mut Criterion) {
    let mut group = c.benchmark_group("init");
    group.sample_size(20);

    group.bench_function("tz", |b| {
        b.iter_batched(
            || TempDir::new().unwrap(),
            |tmp| {
                let mut cmd = Command::new(TZ);
                tz_env(&mut cmd);
                cmd.arg("init").arg(".").current_dir(tmp.path());
                cmd.output().unwrap();
            },
            BatchSize::SmallInput,
        );
    });

    if git_available() {
        group.bench_function("git", |b| {
            b.iter_batched(
                || TempDir::new().unwrap(),
                |tmp| {
                    let mut cmd = Command::new("git");
                    git_env(&mut cmd);
                    cmd.args(["init", "-q", "."]).current_dir(tmp.path());
                    cmd.output().unwrap();
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Build a fresh repo seeded with N files plus an initial commit.
fn seed_repo(tool: Tool, files: usize) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let mut init = match tool {
        Tool::Tz => {
            let mut c = Command::new(TZ);
            tz_env(&mut c);
            c.arg("init").arg(".").current_dir(tmp.path());
            c
        }
        Tool::Git => {
            let mut c = Command::new("git");
            git_env(&mut c);
            c.args(["init", "-q", "."]).current_dir(tmp.path());
            c
        }
    };
    init.output().unwrap();

    for i in 0..files {
        std::fs::write(tmp.path().join(format!("file_{i}.txt")), b"hello\n").unwrap();
    }

    let mut stage = match tool {
        Tool::Tz => {
            let mut c = Command::new(TZ);
            tz_env(&mut c);
            c.arg("stage").arg(".").current_dir(tmp.path());
            c
        }
        Tool::Git => {
            let mut c = Command::new("git");
            git_env(&mut c);
            c.args(["add", "."]).current_dir(tmp.path());
            c
        }
    };
    stage.output().unwrap();

    let mut commit = match tool {
        Tool::Tz => {
            let mut c = Command::new(TZ);
            tz_env(&mut c);
            c.args(["commit", "-m", "seed"]).current_dir(tmp.path());
            c
        }
        Tool::Git => {
            let mut c = Command::new("git");
            git_env(&mut c);
            c.args(["commit", "-q", "-m", "seed"])
                .current_dir(tmp.path());
            c
        }
    };
    commit.output().unwrap();
    tmp
}

#[derive(Copy, Clone)]
enum Tool {
    Tz,
    Git,
}

fn bench_status_clean(c: &mut Criterion) {
    let mut group = c.benchmark_group("status_clean_50");
    group.sample_size(20);

    let tz_repo = seed_repo(Tool::Tz, 50);
    group.bench_function("tz", |b| {
        b.iter(|| {
            let mut cmd = Command::new(TZ);
            tz_env(&mut cmd);
            cmd.arg("status").current_dir(tz_repo.path());
            cmd.output().unwrap();
        });
    });

    if git_available() {
        let git_repo = seed_repo(Tool::Git, 50);
        group.bench_function("git", |b| {
            b.iter(|| {
                let mut cmd = Command::new("git");
                git_env(&mut cmd);
                cmd.arg("status").current_dir(git_repo.path());
                cmd.output().unwrap();
            });
        });
    }

    group.finish();
}

fn bench_stage_one(c: &mut Criterion) {
    let mut group = c.benchmark_group("stage_one_file");
    group.sample_size(20);

    group.bench_function("tz", |b| {
        b.iter_batched(
            || {
                let tmp = seed_repo(Tool::Tz, 0);
                std::fs::write(tmp.path().join("new.txt"), b"new\n").unwrap();
                tmp
            },
            |tmp| {
                let mut cmd = Command::new(TZ);
                tz_env(&mut cmd);
                cmd.arg("stage").arg("new.txt").current_dir(tmp.path());
                cmd.output().unwrap();
            },
            BatchSize::SmallInput,
        );
    });

    if git_available() {
        group.bench_function("git", |b| {
            b.iter_batched(
                || {
                    let tmp = seed_repo(Tool::Git, 0);
                    std::fs::write(tmp.path().join("new.txt"), b"new\n").unwrap();
                    tmp
                },
                |tmp| {
                    let mut cmd = Command::new("git");
                    git_env(&mut cmd);
                    cmd.args(["add", "new.txt"]).current_dir(tmp.path());
                    cmd.output().unwrap();
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

fn bench_commit_one(c: &mut Criterion) {
    let mut group = c.benchmark_group("commit_one_file");
    group.sample_size(20);

    group.bench_function("tz", |b| {
        b.iter_batched(
            || {
                let tmp = seed_repo(Tool::Tz, 0);
                std::fs::write(tmp.path().join("new.txt"), b"new\n").unwrap();
                let mut stage = Command::new(TZ);
                tz_env(&mut stage);
                stage.arg("stage").arg("new.txt").current_dir(tmp.path());
                stage.output().unwrap();
                tmp
            },
            |tmp| {
                let mut cmd = Command::new(TZ);
                tz_env(&mut cmd);
                cmd.args(["commit", "-m", "another"])
                    .current_dir(tmp.path());
                cmd.output().unwrap();
            },
            BatchSize::SmallInput,
        );
    });

    if git_available() {
        group.bench_function("git", |b| {
            b.iter_batched(
                || {
                    let tmp = seed_repo(Tool::Git, 0);
                    std::fs::write(tmp.path().join("new.txt"), b"new\n").unwrap();
                    let mut stage = Command::new("git");
                    git_env(&mut stage);
                    stage.args(["add", "new.txt"]).current_dir(tmp.path());
                    stage.output().unwrap();
                    tmp
                },
                |tmp| {
                    let mut cmd = Command::new("git");
                    git_env(&mut cmd);
                    cmd.args(["commit", "-q", "-m", "another"])
                        .current_dir(tmp.path());
                    cmd.output().unwrap();
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

criterion_group!(
    benches,
    bench_init,
    bench_status_clean,
    bench_stage_one,
    bench_commit_one,
);
criterion_main!(benches);
