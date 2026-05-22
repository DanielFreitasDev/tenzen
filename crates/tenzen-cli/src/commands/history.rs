//! `tz history` — show commit history, or rewrite it with `tz history rewrite`.

use clap::{Args as ClapArgs, Subcommand};
use miette::{IntoDiagnostic, Result};
use tenzen_core::{CommitAuthor, HeadState, ObjectId};

use crate::commands::open_writable;
use crate::error::{report, InteractiveOnly};

/// Arguments accepted by `tz history`.
#[derive(ClapArgs, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Args {
    /// Open the interactive history TUI instead of printing.
    #[arg(long)]
    pub ui: bool,

    /// Limit the number of commits shown.
    #[arg(short = 'n', long)]
    pub limit: Option<usize>,

    /// Print one commit per line (`<oid7> <subject>`) instead of the
    /// multi-line block format.
    #[arg(long)]
    pub oneline: bool,

    /// Subcommand of `tz history` (currently only `rewrite`).
    #[command(subcommand)]
    pub action: Option<Action>,
}

/// Subcommands accepted under `tz history`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Rewrite recent history (interactive rebase, with an honest name).
    Rewrite,
}

/// Entry point for `tz history`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    if let Some(Action::Rewrite) = &args.action {
        return crate::error::not_implemented("tz history rewrite");
    }
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    if args.ui {
        if crate::output::is_json() {
            return Err(InteractiveOnly {
                command: "tz history",
            }
            .into());
        }
        return tenzen_tui::run_history(&repo);
    }

    let head_oid = match repo.refs().read_head().map_err(report)? {
        HeadState::Symref { target, .. } => target,
        HeadState::Detached(oid) => Some(oid),
    };

    let Some(start) = head_oid else {
        if crate::output::is_json() {
            crate::output::emit_data("tz history", &HistoryPayload { commits: vec![] });
        } else {
            println!("no commits yet");
        }
        return Ok(());
    };

    let limit = args.limit.unwrap_or(usize::MAX);

    if crate::output::is_json() {
        return emit_history_json(&repo, start, limit);
    }

    for (i, item) in repo.walk_history(start).enumerate() {
        if i >= limit {
            break;
        }
        let (oid, commit) = item.map_err(report)?;
        if args.oneline {
            print_oneline(oid, &commit.message);
        } else {
            if i > 0 {
                println!();
            }
            print_block(oid, &commit.author, &commit.message);
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct HistoryEntry {
    oid: String,
    author_name: String,
    author_email: String,
    unix_seconds: i64,
    tz_offset_minutes: i32,
    message: String,
    parents: Vec<String>,
}

#[derive(serde::Serialize)]
struct HistoryPayload {
    commits: Vec<HistoryEntry>,
}

fn emit_history_json(repo: &tenzen_core::Repository, start: ObjectId, limit: usize) -> Result<()> {
    let mut entries = Vec::new();
    for (i, item) in repo.walk_history(start).enumerate() {
        if i >= limit {
            break;
        }
        let (oid, commit) = item.map_err(report)?;
        entries.push(HistoryEntry {
            oid: oid.to_hex(),
            author_name: commit.author.name.clone(),
            author_email: commit.author.email.clone(),
            unix_seconds: commit.author.unix_seconds,
            tz_offset_minutes: commit.author.tz_offset_minutes,
            message: commit.message.clone(),
            parents: commit.parents.iter().map(ObjectId::to_hex).collect(),
        });
    }
    crate::output::emit_data("tz history", &HistoryPayload { commits: entries });
    Ok(())
}

fn print_oneline(oid: ObjectId, message: &str) {
    let subject = message.lines().next().unwrap_or("");
    let hex = oid.to_hex();
    println!("{} {}", &hex[..7], subject);
}

fn print_block(oid: ObjectId, author: &CommitAuthor, message: &str) {
    println!("commit {}", oid.to_hex());
    println!("Author: {} <{}>", author.name, author.email);
    println!(
        "Date:   {}",
        format_time(author.unix_seconds, author.tz_offset_minutes)
    );
    println!();
    for line in message.lines() {
        println!("    {line}");
    }
}

/// Formats a Unix timestamp + tz offset into `YYYY-MM-DD HH:MM:SS +HHMM`.
///
/// Hand-rolled to avoid pulling in `chrono`/`time` for Phase 2.
fn format_time(unix_seconds: i64, tz_offset_minutes: i32) -> String {
    let total_secs = unix_seconds + i64::from(tz_offset_minutes) * 60;
    let (year, mo, d, h, mi, s) = civil_from_unix(total_secs);
    let sign = if tz_offset_minutes < 0 { '-' } else { '+' };
    let abs = tz_offset_minutes.unsigned_abs();
    let off_h = abs / 60;
    let off_m = abs % 60;
    format!("{year:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} {sign}{off_h:02}{off_m:02}")
}

/// Converts a Unix timestamp to a civil `(year, month, day, hour, min, sec)`.
/// Reference: Howard Hinnant's `date.h` algorithm
/// (<http://howardhinnant.github.io/date_algorithms.html>).
///
/// Inputs in the timestamps Tenzen commits carry (post-1970 Unix seconds in
/// `i64`) sit well inside the ranges these casts can hold.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]
fn civil_from_unix(unix_secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let secs_per_day: i64 = 86_400;
    let days = unix_secs.div_euclid(secs_per_day);
    let secs = unix_secs.rem_euclid(secs_per_day);
    let h = (secs / 3600) as u32;
    let mi = ((secs % 3600) / 60) as u32;
    let s = (secs % 60) as u32;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(m <= 2);
    (year as i32, m, d, h, mi, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_zero_renders_as_unix_epoch() {
        assert_eq!(format_time(0, 0), "1970-01-01 00:00:00 +0000");
    }

    #[test]
    fn applies_positive_offset() {
        // Unix 0 in +0100 → 1970-01-01 01:00:00 +0100.
        assert_eq!(format_time(0, 60), "1970-01-01 01:00:00 +0100");
    }

    #[test]
    fn applies_negative_offset() {
        // Unix 0 in -0500 → 1969-12-31 19:00:00 -0500.
        assert_eq!(format_time(0, -300), "1969-12-31 19:00:00 -0500");
    }
}
