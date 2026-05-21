//! Read-only Git interop, via `gix`.
//!
//! Phase 1 demonstrates the interop story: in a directory that has only
//! `.git/` (no `.tenzen/`), Tenzen can still answer "what's HEAD?". Writes
//! are deliberately out of scope until a future `tz import` lands.

use std::path::Path;

use crate::error::TenzenError;

/// Read-only handle to a Git repository at a specific path.
pub struct GitRepoView {
    repo: gix::Repository,
}

impl std::fmt::Debug for GitRepoView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitRepoView")
            .field("path", &self.repo.path())
            .finish()
    }
}

/// Summary of the Git repository's HEAD.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitHeadSummary {
    /// Full ref name HEAD points at (e.g. `"refs/heads/main"`). `None`
    /// when HEAD is detached.
    pub ref_name: Option<String>,
    /// Short branch name (e.g. `"main"`). `None` when HEAD is detached.
    pub branch_short: Option<String>,
    /// Hex of the commit HEAD resolves to. `None` when HEAD is unborn
    /// (a brand-new repo with no commits yet).
    pub oid: Option<String>,
    /// First line of HEAD's commit message, or `None` when HEAD is
    /// unborn or the commit body could not be decoded.
    pub message_first_line: Option<String>,
}

impl GitRepoView {
    /// Opens an existing Git repository at `path`. Errors if `path` is
    /// not a Git repo (no `.git/` and not a bare repo).
    pub fn open(path: &Path) -> Result<Self, TenzenError> {
        let repo = gix::open(path).map_err(|e| TenzenError::InvalidObject {
            context: "gix open".to_string(),
            reason: e.to_string(),
        })?;
        Ok(Self { repo })
    }

    /// Returns a summary of the repository's HEAD.
    pub fn head_summary(&self) -> Result<GitHeadSummary, TenzenError> {
        let head = self.repo.head().map_err(|e| TenzenError::InvalidObject {
            context: "gix head".to_string(),
            reason: e.to_string(),
        })?;

        let mut summary = GitHeadSummary::default();

        // Capture the symbolic ref name (if any) before any peeling.
        if let Some(ref_name) = head.referent_name() {
            let full = ref_name.as_bstr().to_string();
            summary.ref_name = Some(full.clone());
            summary.branch_short = Some(short_branch_name(&full));
        }

        // Try to resolve to a commit. `try_into_peeled_id` returns
        // Ok(Some(id)) for born HEADs, Ok(None) for unborn HEADs, and
        // Err for genuinely broken ref state.
        let mut head_mut = head;
        let peeled =
            head_mut
                .try_peel_to_id_in_place()
                .map_err(|e| TenzenError::InvalidObject {
                    context: "gix head peel".to_string(),
                    reason: e.to_string(),
                })?;
        if let Some(id) = peeled {
            summary.oid = Some(id.to_string());
            // Best-effort commit message lookup. A missing/corrupt
            // commit shouldn't poison the summary — we still want the
            // OID. Hence the `_ = ...` pattern below for failures.
            if let Ok(object) = self.repo.find_object(id) {
                if let Ok(commit) = object.try_into_commit() {
                    if let Ok(message) = commit.message() {
                        let summary_bstr = message.summary();
                        summary.message_first_line = Some(summary_bstr.to_string());
                    }
                }
            }
        }

        Ok(summary)
    }
}

fn short_branch_name(full_ref: &str) -> String {
    full_ref
        .strip_prefix("refs/heads/")
        .unwrap_or(full_ref)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_unborn_repo_reports_no_oid() {
        let tmp = tempfile::TempDir::new().unwrap();
        // Initialise a Git repo via gix itself so the test doesn't depend
        // on a `git` binary being installed.
        gix::init(tmp.path()).unwrap();
        let view = GitRepoView::open(tmp.path()).unwrap();
        let summary = view.head_summary().unwrap();
        // The branch name gix picks for new repos (modern defaults to
        // "main", older to "master"); accept either.
        let branch = summary.branch_short.as_deref().unwrap_or("");
        assert!(
            branch == "main" || branch == "master",
            "unexpected default branch: {branch}"
        );
        assert!(
            summary.oid.is_none(),
            "unborn HEAD should not resolve to an OID; got {:?}",
            summary.oid
        );
    }

    #[test]
    fn open_non_git_directory_errors() {
        let tmp = tempfile::TempDir::new().unwrap();
        // No `gix::init` here — plain empty dir.
        let err = GitRepoView::open(tmp.path()).unwrap_err();
        assert!(
            err.to_string().to_lowercase().contains("invalid object"),
            "unexpected error: {err}"
        );
    }
}
