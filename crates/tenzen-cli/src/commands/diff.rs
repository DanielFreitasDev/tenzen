//! `tz diff` — show changes between commits, trees, or the working tree.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{
    Object, ObjectId, Repository, TenzenError, TreeChange, TreeChangeKind, WorktreeChange,
};
use tenzen_diff::{diff_text, format_unified, DiffOutput};

use crate::commands::open_writable;
use crate::error::{report, InteractiveOnly};

/// Arguments accepted by `tz diff`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Show the diff of the stage against HEAD.
    #[arg(long)]
    pub staged: bool,

    /// Open the diff TUI instead of printing.
    #[arg(long)]
    pub ui: bool,

    /// Limit the diff to these paths.
    pub paths: Vec<PathBuf>,
}

const CONTEXT_LINES: usize = 3;

/// Entry point for `tz diff`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    if args.ui {
        if crate::output::is_json() {
            return Err(InteractiveOnly { command: "tz diff" }.into());
        }
        return tenzen_tui::run_diff(&repo, args.staged, &args.paths);
    }

    let path_filter = resolve_path_filter(&repo, &args.paths)?;

    if args.staged {
        let changes = repo.diff_staged().map_err(report)?;
        if crate::output::is_json() {
            emit_tree_diff_json(&changes, path_filter.as_ref(), args.staged);
        } else {
            emit_tree_diff(&repo, &changes, path_filter.as_ref())?;
        }
    } else {
        let changes = repo.diff_unstaged().map_err(report)?;
        if crate::output::is_json() {
            emit_worktree_diff_json(&changes, path_filter.as_ref());
        } else {
            emit_worktree_diff(&repo, &changes, path_filter.as_ref())?;
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct TreeDiffPayload<'a> {
    staged: bool,
    changes: Vec<&'a TreeChange>,
}

#[derive(serde::Serialize)]
struct WorktreeDiffPayload<'a> {
    staged: bool,
    changes: Vec<&'a WorktreeChange>,
}

fn emit_tree_diff_json(
    changes: &[TreeChange],
    path_filter: Option<&BTreeSet<String>>,
    staged: bool,
) {
    let filtered: Vec<&TreeChange> = changes
        .iter()
        .filter(|c| filter_allows(path_filter, &c.path))
        .collect();
    crate::output::emit_data(
        "tz diff",
        &TreeDiffPayload {
            staged,
            changes: filtered,
        },
    );
}

fn emit_worktree_diff_json(changes: &[WorktreeChange], path_filter: Option<&BTreeSet<String>>) {
    let filtered: Vec<&WorktreeChange> = changes
        .iter()
        .filter(|c| filter_allows(path_filter, &c.path))
        .collect();
    crate::output::emit_data(
        "tz diff",
        &WorktreeDiffPayload {
            staged: false,
            changes: filtered,
        },
    );
}

fn emit_tree_diff(
    repo: &Repository,
    changes: &[TreeChange],
    path_filter: Option<&BTreeSet<String>>,
) -> Result<()> {
    for change in changes {
        if !filter_allows(path_filter, &change.path) {
            continue;
        }
        let old_label = label_for(change.old_oid.is_some(), &change.path);
        let new_label = label_for(change.new_oid.is_some(), &change.path);

        println!("diff --tz a/{} b/{}", change.path, change.path);
        if change.kind == TreeChangeKind::ModeChange {
            if let (Some(old_mode), Some(new_mode)) = (change.old_mode, change.new_mode) {
                println!(
                    "mode change {} -> {}",
                    old_mode.as_octal(),
                    new_mode.as_octal()
                );
            }
        }
        let old_bytes = match change.old_oid {
            Some(oid) => read_blob_bytes(repo, oid)?,
            None => Vec::new(),
        };
        let new_bytes = match change.new_oid {
            Some(oid) => read_blob_bytes(repo, oid)?,
            None => Vec::new(),
        };
        let out = diff_text(&old_bytes, &new_bytes, CONTEXT_LINES);
        print!("{}", format_unified(&out, &old_label, &new_label));
    }
    Ok(())
}

fn emit_worktree_diff(
    repo: &Repository,
    changes: &[WorktreeChange],
    path_filter: Option<&BTreeSet<String>>,
) -> Result<()> {
    for change in changes {
        if !filter_allows(path_filter, &change.path) {
            continue;
        }
        let old_label = label_for(change.index_oid.is_some(), &change.path);
        let new_label = label_for(change.working_bytes.is_some(), &change.path);

        println!("diff --tz a/{} b/{}", change.path, change.path);
        let old_bytes = match change.index_oid {
            Some(oid) => read_blob_bytes(repo, oid)?,
            None => Vec::new(),
        };
        let new_bytes = change.working_bytes.clone().unwrap_or_default();
        let out: DiffOutput = diff_text(&old_bytes, &new_bytes, CONTEXT_LINES);
        print!("{}", format_unified(&out, &old_label, &new_label));
    }
    Ok(())
}

fn read_blob_bytes(repo: &Repository, oid: ObjectId) -> Result<Vec<u8>> {
    match repo.store().read(oid).map_err(report)? {
        Object::Blob(b) => Ok(b.data),
        other => Err(report(TenzenError::InvalidObject {
            context: "diff: blob lookup".to_string(),
            reason: format!("expected blob, got {:?}", other.kind()),
        })),
    }
}

fn label_for(present: bool, path: &str) -> String {
    if present {
        path.to_string()
    } else {
        "/dev/null".to_string()
    }
}

fn filter_allows(filter: Option<&BTreeSet<String>>, path: &str) -> bool {
    match filter {
        None => true,
        Some(set) => set.iter().any(|prefix| {
            path == prefix || path.starts_with(&format!("{prefix}/")) || prefix.is_empty()
        }),
    }
}

/// Translates the user-supplied paths into repository-relative path
/// prefixes. Returns `None` when no filter was given (the empty list
/// means "everything").
///
/// Errors with `path_outside_repo` if any path lies outside the repo
/// root.
fn resolve_path_filter(repo: &Repository, inputs: &[PathBuf]) -> Result<Option<BTreeSet<String>>> {
    if inputs.is_empty() {
        return Ok(None);
    }
    let canonical_root = repo.root().canonicalize().into_diagnostic()?;
    let mut out = BTreeSet::new();
    for input in inputs {
        let rel = relativize(input, &canonical_root).map_err(report)?;
        out.insert(rel);
    }
    Ok(Some(out))
}

fn relativize(input: &Path, canonical_root: &Path) -> Result<String, TenzenError> {
    let absolute = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| TenzenError::IoAt {
                path: input.to_path_buf(),
                source,
            })?
            .join(input)
    };
    let normalised =
        normalise_lexically(&absolute).ok_or_else(|| TenzenError::PathOutsideRepo {
            path: input.to_path_buf(),
        })?;
    let rel =
        normalised
            .strip_prefix(canonical_root)
            .map_err(|_| TenzenError::PathOutsideRepo {
                path: input.to_path_buf(),
            })?;
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| TenzenError::PathOutsideRepo {
                    path: input.to_path_buf(),
                })?;
                parts.push(s.to_string());
            }
            Component::CurDir => {}
            _ => {
                return Err(TenzenError::PathOutsideRepo {
                    path: input.to_path_buf(),
                });
            }
        }
    }
    Ok(parts.join("/"))
}

fn normalise_lexically(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    Some(out)
}
