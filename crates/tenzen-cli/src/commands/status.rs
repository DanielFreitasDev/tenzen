//! `tz status` — show working-tree and stage status.

use std::path::Path;

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{DiscoverResult, GitRepoView, Index, Repository, StatusReport};

use crate::error::report;

/// Arguments accepted by `tz status`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Open the interactive status TUI instead of printing.
    #[arg(long)]
    pub ui: bool,
}

/// Entry point for `tz status`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    if args.ui {
        let repo = crate::commands::open_writable(&cwd)?;
        return tenzen_tui::run_status(&repo);
    }
    match Repository::discover(&cwd).map_err(report)? {
        DiscoverResult::Tenzen(repo) => {
            let report_out = repo.status().map_err(report)?;
            let index = Index::load(repo.root()).map_err(report)?;
            let merge_head = repo.read_merge_head().map_err(report)?;
            print_tenzen_status(&report_out, &index, merge_head.is_some());
        }
        DiscoverResult::GitFallback { path } => {
            print_git_status(&path)?;
        }
    }
    Ok(())
}

fn print_tenzen_status(s: &StatusReport, index: &Index, merge_in_progress: bool) {
    if let Some(branch) = &s.branch {
        println!("On branch {branch}");
    } else if let Some(head) = s.head {
        println!("HEAD detached at {head}");
    }
    if merge_in_progress {
        println!("Merge in progress.");
    }

    let has_anything = !s.staged.is_empty()
        || !s.modified.is_empty()
        || !s.untracked.is_empty()
        || index.has_conflicts();
    if !has_anything {
        println!("nothing to commit, working tree clean");
        return;
    }

    if index.has_conflicts() {
        println!();
        println!("Conflicted paths (use `tz resolve <path>` to mark resolved):");
        for path in index.conflicted_paths() {
            println!("  {path}");
        }
    }
    if !s.staged.is_empty() {
        println!();
        println!("Staged changes (to be committed):");
        for p in &s.staged {
            println!("  {}", p.as_str());
        }
    }
    if !s.modified.is_empty() {
        println!();
        println!("Changes not staged for commit:");
        for p in &s.modified {
            println!("  {}", p.as_str());
        }
    }
    if !s.untracked.is_empty() {
        println!();
        println!("Untracked files:");
        for p in &s.untracked {
            println!("  {}", p.as_str());
        }
    }
}

fn print_git_status(path: &Path) -> Result<()> {
    let view = GitRepoView::open(path).map_err(report)?;
    let summary = view.head_summary().map_err(report)?;
    println!("Git repository detected (Tenzen read-only interop)");
    if let Some(branch) = &summary.branch_short {
        println!("HEAD: refs/heads/{branch}");
    } else if let Some(name) = &summary.ref_name {
        println!("HEAD: {name}");
    }
    match summary.oid {
        Some(oid) => {
            if let Some(msg) = summary.message_first_line {
                println!("OID:  {oid}  {msg}");
            } else {
                println!("OID:  {oid}");
            }
        }
        None => println!("OID:  (no commits yet)"),
    }
    Ok(())
}
