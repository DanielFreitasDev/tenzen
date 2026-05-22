//! `tz push` — write local Tenzen branches back to a Git remote.
//!
//! Push is the inverse of [`crate::fetch`]: instead of decoding Git
//! objects into Tenzen objects, it re-encodes Tenzen objects (blobs,
//! trees, commits) into Git's wire format and writes them to the
//! remote's object database. The translator records every (Tenzen,
//! Git) OID pair it produces so subsequent pushes and fetches share
//! the same mapping (and so SHA-1↔SHA-256 stays consistent).
//!
//! Phase 5 only ships push against a `gix::Repository` we can write
//! to directly (a local bare or non-bare repo). Pushing over HTTP/SSH
//! requires the smart-push wire protocol and is out of scope for this
//! milestone.

use std::collections::HashSet;

use serde::Serialize;
use smallvec::SmallVec;
use tenzen_core::{HeadState, Object, ObjectId, Repository, TenzenError, TreeEntryMode};
use tenzen_oplog::BranchUpdate;

use crate::remote::LocalRemoteSource;
use crate::translate::HashMapStore;
use crate::url::RemoteUrl;

/// Outcome of [`push`].
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PushOutcome {
    /// The remote already pointed at the same Tenzen OID — nothing
    /// changed.
    AlreadyUpToDate,
    /// The remote ref was created (no prior value) or fast-forwarded
    /// to the new tip.
    Updated(BranchUpdate),
    /// The remote ref existed and pointed at a commit that is not an
    /// ancestor of the local tip; `--force` is required to overwrite.
    NonFastForward {
        /// Local branch name we tried to push.
        branch: String,
        /// Git OID the remote currently points at.
        remote_git_oid: String,
    },
}

/// Summary of a successful push.
#[derive(Clone, Debug, Serialize)]
pub struct PushReport {
    /// Remote name (e.g. `"origin"`).
    pub remote: String,
    /// Branch we pushed.
    pub branch: String,
    /// Outcome of the ref update.
    pub outcome: PushOutcome,
    /// Tenzen OID at the tip of the pushed branch.
    pub local_oid: ObjectId,
    /// Number of Git objects newly written to the remote in this push.
    pub objects_written: usize,
}

/// Pushes the local branch indicated by HEAD to the remote named
/// `remote_name`. `force` allows overwriting a ref that isn't a strict
/// ancestor of the local tip.
pub fn push(
    repo: &Repository,
    remote_name: &str,
    branch: Option<&str>,
    force: bool,
) -> Result<PushReport, TenzenError> {
    let (branch_name, local_oid) = resolve_branch_to_push(repo, branch)?;
    let url = lookup_remote_url(repo, remote_name)?;
    let source = LocalRemoteSource::open_url(&url)?;
    let git = crate::remote::RemoteSource::gix(&source);

    let mut hash_map = HashMapStore::load(repo.root())?;
    let mut written = 0usize;
    let git_local_oid = {
        let mut visited = HashSet::new();
        encode_tenzen_commit(
            repo,
            git,
            &mut hash_map,
            &mut written,
            &mut visited,
            local_oid,
        )?
    };

    let ref_name = format!("refs/heads/{branch_name}");
    let existing_remote_oid = read_existing_remote_oid(git, &ref_name);

    if let Some(short_circuit) =
        short_circuit_outcome(&mut hash_map, existing_remote_oid.as_ref(), git_local_oid)?
    {
        return Ok(make_report(
            remote_name,
            &branch_name,
            short_circuit,
            local_oid,
            written,
        ));
    }
    if let Some(existing) = existing_remote_oid {
        if !force && !is_git_ancestor(git, existing, git_local_oid) {
            return Ok(make_report(
                remote_name,
                &branch_name,
                PushOutcome::NonFastForward {
                    branch: ref_name,
                    remote_git_oid: existing.to_string(),
                },
                local_oid,
                written,
            ));
        }
    }

    write_remote_ref(git, &ref_name, existing_remote_oid, git_local_oid)?;
    hash_map.save()?;

    let from = existing_remote_oid
        .and_then(|id| hash_map.tenzen_oid_for(id))
        .unwrap_or_else(|| ObjectId::from_bytes([0u8; 32]));
    Ok(make_report(
        remote_name,
        &branch_name,
        PushOutcome::Updated(BranchUpdate {
            branch: branch_name.clone(),
            from,
            to: local_oid,
        }),
        local_oid,
        written,
    ))
}

fn resolve_branch_to_push(
    repo: &Repository,
    branch: Option<&str>,
) -> Result<(String, ObjectId), TenzenError> {
    match branch {
        Some(name) => {
            let oid =
                repo.refs()
                    .read_branch(name)?
                    .ok_or_else(|| TenzenError::BranchNotFound {
                        name: name.to_string(),
                    })?;
            Ok((name.to_string(), oid))
        }
        None => match repo.refs().read_head()? {
            HeadState::Symref {
                branch,
                target: Some(oid),
            } => Ok((branch, oid)),
            HeadState::Symref { target: None, .. } => Err(TenzenError::UnbornHead),
            HeadState::Detached(_) => Err(TenzenError::NetworkError {
                reason: "cannot push from detached HEAD — pass a branch name explicitly"
                    .to_string(),
            }),
        },
    }
}

fn lookup_remote_url(repo: &Repository, remote_name: &str) -> Result<RemoteUrl, TenzenError> {
    let cfg = tenzen_core::RepoConfig::load(repo.root())?;
    let entry = cfg
        .remotes
        .get(remote_name)
        .ok_or_else(|| TenzenError::RemoteNotFound {
            name: remote_name.to_string(),
        })?;
    RemoteUrl::parse(&entry.url)
}

fn read_existing_remote_oid(git: &gix::Repository, ref_name: &str) -> Option<gix::ObjectId> {
    git.find_reference(ref_name)
        .ok()
        .and_then(|r| r.clone().peel_to_id_in_place().ok().map(gix::Id::detach))
}

fn short_circuit_outcome(
    hash_map: &mut HashMapStore,
    existing_remote_oid: Option<&gix::ObjectId>,
    git_local_oid: gix::ObjectId,
) -> Result<Option<PushOutcome>, TenzenError> {
    if let Some(existing) = existing_remote_oid {
        if *existing == git_local_oid {
            hash_map.save()?;
            return Ok(Some(PushOutcome::AlreadyUpToDate));
        }
    }
    Ok(None)
}

fn write_remote_ref(
    git: &gix::Repository,
    ref_name: &str,
    existing_remote_oid: Option<gix::ObjectId>,
    git_local_oid: gix::ObjectId,
) -> Result<(), TenzenError> {
    let prev = existing_remote_oid.map_or_else(
        || gix::refs::Target::Object(gix::hash::ObjectId::null(gix::hash::Kind::Sha1)),
        gix::refs::Target::Object,
    );
    let new = gix::refs::Target::Object(git_local_oid);
    let edit = gix::refs::transaction::RefEdit {
        change: gix::refs::transaction::Change::Update {
            log: gix::refs::transaction::LogChange::default(),
            expected: if existing_remote_oid.is_some() {
                gix::refs::transaction::PreviousValue::MustExistAndMatch(prev)
            } else {
                gix::refs::transaction::PreviousValue::MustNotExist
            },
            new,
        },
        name: ref_name.try_into().map_err(|e: gix::refs::name::Error| {
            TenzenError::NetworkError {
                reason: format!("invalid ref name {ref_name:?}: {e}"),
            }
        })?,
        deref: false,
    };
    git.edit_reference(edit)
        .map_err(|e| TenzenError::NetworkError {
            reason: format!("write ref {ref_name}: {e}"),
        })?;
    Ok(())
}

fn make_report(
    remote: &str,
    branch: &str,
    outcome: PushOutcome,
    local_oid: ObjectId,
    objects_written: usize,
) -> PushReport {
    PushReport {
        remote: remote.to_string(),
        branch: branch.to_string(),
        outcome,
        local_oid,
        objects_written,
    }
}

/// Recursively encodes a Tenzen commit (and everything reachable from
/// it) into Git's object database. Returns the Git OID of the commit.
fn encode_tenzen_commit(
    repo: &Repository,
    git: &gix::Repository,
    map: &mut HashMapStore,
    written: &mut usize,
    visited: &mut HashSet<ObjectId>,
    tenzen_oid: ObjectId,
) -> Result<gix::ObjectId, TenzenError> {
    if let Some(cached) = map.git_oid_for(tenzen_oid) {
        return Ok(cached);
    }
    if !visited.insert(tenzen_oid) {
        return Err(TenzenError::CommitGraphCycle {
            oid: tenzen_oid.to_hex(),
        });
    }
    let commit = match repo.store().read(tenzen_oid)? {
        Object::Commit(c) => c,
        other => {
            return Err(TenzenError::InvalidObject {
                context: "push: encode commit".to_string(),
                reason: format!("expected commit at {tenzen_oid}, got {:?}", other.kind()),
            });
        }
    };
    let parent_git_oids: Vec<gix::ObjectId> = commit
        .parents
        .iter()
        .map(|p| encode_tenzen_commit(repo, git, map, written, visited, *p))
        .collect::<Result<_, _>>()?;
    let tree_git_oid = encode_tenzen_tree(repo, git, map, written, commit.tree)?;

    let author = author_to_git(&commit.author);
    let committer = author_to_git(&commit.committer);
    let extra_headers = commit
        .signature
        .as_ref()
        .map(|sig| vec![("gpgsig".into(), sig.clone().into())])
        .unwrap_or_default();
    let commit_obj = gix::objs::Commit {
        tree: tree_git_oid,
        parents: parent_git_oids.into_iter().collect::<SmallVec<_>>(),
        author,
        committer,
        encoding: None,
        message: commit.message.as_bytes().into(),
        extra_headers,
    };
    let git_oid = git
        .write_object(&commit_obj)
        .map_err(|e| TenzenError::NetworkError {
            reason: format!("write commit to remote: {e}"),
        })?
        .detach();
    map.insert_pair(git_oid, tenzen_oid);
    *written += 1;
    Ok(git_oid)
}

fn encode_tenzen_tree(
    repo: &Repository,
    git: &gix::Repository,
    map: &mut HashMapStore,
    written: &mut usize,
    tenzen_oid: ObjectId,
) -> Result<gix::ObjectId, TenzenError> {
    if let Some(cached) = map.git_oid_for(tenzen_oid) {
        return Ok(cached);
    }
    let tree = match repo.store().read(tenzen_oid)? {
        Object::Tree(t) => t,
        other => {
            return Err(TenzenError::InvalidObject {
                context: "push: encode tree".to_string(),
                reason: format!("expected tree at {tenzen_oid}, got {:?}", other.kind()),
            });
        }
    };
    let mut entries = Vec::with_capacity(tree.entries.len());
    for entry in &tree.entries {
        let (mode, child_git) = match entry.mode {
            TreeEntryMode::File => {
                let oid = encode_tenzen_blob(repo, git, map, written, entry.oid)?;
                (gix::object::tree::EntryKind::Blob.into(), oid)
            }
            TreeEntryMode::Executable => {
                let oid = encode_tenzen_blob(repo, git, map, written, entry.oid)?;
                (gix::object::tree::EntryKind::BlobExecutable.into(), oid)
            }
            TreeEntryMode::Tree => {
                let oid = encode_tenzen_tree(repo, git, map, written, entry.oid)?;
                (gix::object::tree::EntryKind::Tree.into(), oid)
            }
        };
        entries.push(gix::objs::tree::Entry {
            mode,
            filename: entry.name.as_bytes().into(),
            oid: child_git,
        });
    }
    // Git requires tree entries sorted by name (with directories
    // treated as if their name ends in `/`). Tenzen trees come in a
    // BTreeMap-like order from `Tree::new`, but normalise anyway.
    entries.sort_by(gix::objs::tree::Entry::cmp);
    let tree_obj = gix::objs::Tree { entries };
    let git_oid = git
        .write_object(&tree_obj)
        .map_err(|e| TenzenError::NetworkError {
            reason: format!("write tree to remote: {e}"),
        })?
        .detach();
    map.insert_pair(git_oid, tenzen_oid);
    *written += 1;
    Ok(git_oid)
}

fn encode_tenzen_blob(
    repo: &Repository,
    git: &gix::Repository,
    map: &mut HashMapStore,
    written: &mut usize,
    tenzen_oid: ObjectId,
) -> Result<gix::ObjectId, TenzenError> {
    if let Some(cached) = map.git_oid_for(tenzen_oid) {
        return Ok(cached);
    }
    let blob = match repo.store().read(tenzen_oid)? {
        Object::Blob(b) => b,
        other => {
            return Err(TenzenError::InvalidObject {
                context: "push: encode blob".to_string(),
                reason: format!("expected blob at {tenzen_oid}, got {:?}", other.kind()),
            });
        }
    };
    let git_oid = git
        .write_blob(&blob.data)
        .map_err(|e| TenzenError::NetworkError {
            reason: format!("write blob to remote: {e}"),
        })?
        .detach();
    map.insert_pair(git_oid, tenzen_oid);
    *written += 1;
    Ok(git_oid)
}

fn author_to_git(author: &tenzen_core::CommitAuthor) -> gix::actor::Signature {
    let (sign, offset) = if author.tz_offset_minutes < 0 {
        (gix::date::time::Sign::Minus, -author.tz_offset_minutes)
    } else {
        (gix::date::time::Sign::Plus, author.tz_offset_minutes)
    };
    gix::actor::Signature {
        name: author.name.clone().into(),
        email: author.email.clone().into(),
        time: gix::date::Time {
            seconds: author.unix_seconds,
            offset: offset * 60,
            sign,
        },
    }
}

fn is_git_ancestor(
    git: &gix::Repository,
    ancestor: gix::ObjectId,
    descendant: gix::ObjectId,
) -> bool {
    if ancestor == descendant {
        return true;
    }
    let mut seen = HashSet::new();
    let mut stack = vec![descendant];
    while let Some(oid) = stack.pop() {
        if !seen.insert(oid) {
            continue;
        }
        let Ok(obj) = git.find_object(oid) else {
            // Missing object: treat as no-ancestor.
            continue;
        };
        let Ok(commit) = obj.try_into_commit() else {
            continue;
        };
        let Ok(decoded) = commit.decode() else {
            continue;
        };
        for parent in decoded.parents() {
            if parent == ancestor {
                return true;
            }
            stack.push(parent);
        }
    }
    false
}
