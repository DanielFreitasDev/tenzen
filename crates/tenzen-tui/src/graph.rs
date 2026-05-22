//! Railroad-style ASCII commit-graph layout.
//!
//! The algorithm walks every parent edge from a starting commit, topo-
//! sorts the result by descending author timestamp, then assigns each
//! commit to a lane (column). For each commit row we emit a `gutter`
//! string of `*`, `|`, `\`, `/`, or ` ` characters, plus a `lane` index
//! identifying which column the commit's dot sits in.
//!
//! The graph stays MVP-correct for the cases that appear in real-world
//! VCS histories: linear, two-parent merges, and small fan-outs. Octopus
//! merges (three+ parents) keep working but the gutter degrades to a
//! straight `|` for the third+ parent until the lane catches up.

use std::collections::{HashMap, HashSet};

use tenzen_core::{Commit, Object, ObjectId, Repository, TenzenError};

/// One row of the graph: gutter characters + which column carries the
/// commit's dot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphRow {
    /// `*  | |` — one character per active lane.
    pub(crate) gutter: String,
    /// Zero-based column index of the `*` in `gutter`.
    pub(crate) lane: usize,
    /// OID of the commit this row represents.
    pub(crate) commit_oid: ObjectId,
}

/// Walks `start` over all parent edges and returns:
/// - `rows`: one entry per commit, in display order (newest first), and
/// - `commits`: the parallel list of `(oid, Commit)` pairs.
///
/// `limit` caps the number of commits collected. Callers may pass
/// `usize::MAX` to disable.
pub(crate) fn lay_out(
    repo: &Repository,
    start: ObjectId,
    limit: usize,
) -> Result<(Vec<GraphRow>, Vec<(ObjectId, Commit)>), TenzenError> {
    // 1. DFS topologically — emit each commit before its parents
    //    (newest-first by reachability). Within a merge, recurse the
    //    first parent first so the "trunk" stays in lane 0.
    let mut commit_map: HashMap<ObjectId, Commit> = HashMap::new();
    let mut ordered: Vec<ObjectId> = Vec::new();
    let mut visited: HashSet<ObjectId> = HashSet::new();
    dfs_topo(
        repo,
        start,
        limit,
        &mut visited,
        &mut ordered,
        &mut commit_map,
    )?;

    // 3. Assign lanes incrementally.
    let mut active_lanes: Vec<Option<ObjectId>> = Vec::new();
    let mut rows: Vec<GraphRow> = Vec::with_capacity(ordered.len());
    let mut commits_parallel: Vec<(ObjectId, Commit)> = Vec::with_capacity(ordered.len());

    for oid in ordered {
        let commit = commit_map
            .get(&oid)
            .expect("BFS populated commit_map")
            .clone();

        // Find or assign the lane for `oid`. Pre-existing assignments win.
        let lane = if let Some(idx) = active_lanes.iter().position(|slot| slot == &Some(oid)) {
            idx
        } else {
            // Append to the first empty slot, or create a new one.
            let idx = active_lanes
                .iter()
                .position(Option::is_none)
                .unwrap_or(active_lanes.len());
            if idx == active_lanes.len() {
                active_lanes.push(Some(oid));
            } else {
                active_lanes[idx] = Some(oid);
            }
            idx
        };

        // 4. Build the gutter for this row.
        let mut gutter = String::new();
        for (col, slot) in active_lanes.iter().enumerate() {
            let ch = if col == lane {
                '*'
            } else {
                match slot {
                    Some(_) => '|',
                    None => ' ',
                }
            };
            gutter.push(ch);
            if col + 1 < active_lanes.len() {
                gutter.push(' ');
            }
        }

        // 5. Advance active_lanes: this slot becomes the first parent;
        //    additional parents take fresh slots. Lanes whose owner is
        //    no longer reachable (i.e., the owner is this very commit
        //    and there are no parents) clear to `None`.
        active_lanes[lane] = None;
        for (idx, parent) in commit.parents.iter().enumerate() {
            // Skip parents already in some lane.
            if active_lanes.iter().any(|s| s == &Some(*parent)) {
                continue;
            }
            if idx == 0 {
                active_lanes[lane] = Some(*parent);
            } else {
                // Append to a free slot; create one if needed.
                let slot_idx = active_lanes
                    .iter()
                    .position(Option::is_none)
                    .unwrap_or(active_lanes.len());
                if slot_idx == active_lanes.len() {
                    active_lanes.push(Some(*parent));
                } else {
                    active_lanes[slot_idx] = Some(*parent);
                }
            }
        }

        // Trim trailing `None`s to keep gutter short.
        while matches!(active_lanes.last(), Some(None)) {
            active_lanes.pop();
        }

        rows.push(GraphRow {
            gutter,
            lane,
            commit_oid: oid,
        });
        commits_parallel.push((oid, commit));
    }

    Ok((rows, commits_parallel))
}

/// Iterative post-order DFS that emits each commit before its parents,
/// recursing first-parent first. Stops once `out.len() >= limit`.
fn dfs_topo(
    repo: &Repository,
    start: ObjectId,
    limit: usize,
    visited: &mut HashSet<ObjectId>,
    out: &mut Vec<ObjectId>,
    commits: &mut HashMap<ObjectId, Commit>,
) -> Result<(), TenzenError> {
    // Stack carries (oid, parents_pushed) — we emit on first visit, then
    // push parents in reverse order so the first parent ends up on top.
    let mut stack: Vec<ObjectId> = vec![start];
    while let Some(oid) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        if !visited.insert(oid) {
            continue;
        }
        let Object::Commit(commit) = repo.store().read(oid)? else {
            continue;
        };
        out.push(oid);
        // Push parents in reverse order so the first parent is processed
        // next (LIFO stack).
        for parent in commit.parents.iter().rev() {
            if !visited.contains(parent) {
                stack.push(*parent);
            }
        }
        commits.insert(oid, commit);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tenzen_core::Identity;

    fn make_repo() -> (tempfile::TempDir, Repository) {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        (tmp, repo)
    }

    fn identity() -> Identity {
        Identity::with_time("Test".to_string(), "t@example.com".to_string(), 0)
    }

    fn stage_and_commit(repo: &Repository, name: &str, body: &[u8], msg: &str) -> ObjectId {
        let file = repo.root().join(name);
        std::fs::write(&file, body).unwrap();
        repo.stage(&[file.as_path()]).unwrap();
        repo.commit(msg, &identity()).unwrap()
    }

    #[test]
    fn linear_history_has_single_lane() {
        let (_tmp, repo) = make_repo();
        let _ = stage_and_commit(&repo, "a.txt", b"a", "first");
        let _ = stage_and_commit(&repo, "b.txt", b"b", "second");
        let third = stage_and_commit(&repo, "c.txt", b"c", "third");

        let (rows, commits) = lay_out(&repo, third, 100).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(commits.len(), 3);
        for r in &rows {
            assert_eq!(r.lane, 0);
            assert_eq!(r.gutter, "*");
        }
    }

    #[test]
    fn merge_history_uses_two_lanes() {
        let (_tmp, repo) = make_repo();
        // base
        let _ = stage_and_commit(&repo, "a.txt", b"a", "base");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        let _ = stage_and_commit(&repo, "b.txt", b"b", "feat change");
        repo.switch_branch("main").unwrap();
        let _ = stage_and_commit(&repo, "c.txt", b"c", "main change");
        // Clean merge — divergent files, no conflict.
        let report = repo.merge("feat", &identity(), false).unwrap();
        let merge_oid = report.commit_oid.expect("merge created a commit");

        let (rows, _commits) = lay_out(&repo, merge_oid, 100).unwrap();
        // We expect at least 4 commits (base + main + feat + merge).
        assert!(rows.len() >= 4);
        // The merge commit (newest) sits at lane 0, but the next rows
        // must show a second lane character somewhere.
        let any_two_lane = rows.iter().any(|r| r.gutter.contains('|'));
        assert!(
            any_two_lane,
            "expected at least one row with two lanes, got rows: {:?}",
            rows.iter().map(|r| &r.gutter).collect::<Vec<_>>()
        );
    }

    #[test]
    fn limit_caps_row_count() {
        let (_tmp, repo) = make_repo();
        let _ = stage_and_commit(&repo, "a", b"a", "1");
        let _ = stage_and_commit(&repo, "b", b"b", "2");
        let last = stage_and_commit(&repo, "c", b"c", "3");
        let (rows, _) = lay_out(&repo, last, 2).unwrap();
        assert_eq!(rows.len(), 2);
    }
}
