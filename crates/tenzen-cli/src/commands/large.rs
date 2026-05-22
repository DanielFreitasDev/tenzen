//! `tz large` — manage large-file tracking.

use clap::Subcommand;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, LargePolicyConfig};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Subcommands accepted under `tz large`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Add glob patterns to the large-file tracker.
    Track {
        /// Glob patterns to mark as large (e.g. `assets/*.psd`).
        #[arg(required = true)]
        patterns: Vec<String>,
    },
    /// List the current large-file glob patterns.
    List,
    /// Show how many objects the large-file store holds.
    Status,
}

/// Entry point for `tz large`.
pub fn run(action: Action) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    match action {
        Action::Track { patterns } => track(&repo, patterns),
        Action::List => list(&repo),
        Action::Status => status(&repo),
    }
}

fn track(repo: &tenzen_core::Repository, patterns: Vec<String>) -> Result<()> {
    let mut oplog = Oplog::open(repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let mut policy = LargePolicyConfig::load(repo.root()).map_err(report)?;
    // Append in order, deduplicating against the existing list so
    // repeated `tz large track "*.bin"` doesn't fill the config with
    // duplicates.
    let mut added: Vec<String> = Vec::new();
    for p in &patterns {
        if !policy.large.patterns.iter().any(|existing| existing == p) {
            policy.large.patterns.push(p.clone());
            added.push(p.clone());
        }
    }
    policy.save(repo.root()).map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;

    let description = if added.is_empty() {
        "tracked nothing new (all patterns already present)".to_string()
    } else {
        format!("tracked {} large-file pattern(s)", added.len())
    };
    oplog
        .record(
            OpKind::LargeTrack {
                patterns: added.clone(),
            },
            description,
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct TrackPayload {
            added: Vec<String>,
            already_tracked: usize,
        }
        crate::output::emit_data(
            "tz large",
            &TrackPayload {
                added: added.clone(),
                already_tracked: patterns.len() - added.len(),
            },
        );
        return Ok(());
    }
    if added.is_empty() {
        println!(
            "No new patterns added; all {} were already tracked.",
            patterns.len()
        );
    } else {
        println!("Tracking {} new large-file pattern(s):", added.len());
        for p in &added {
            println!("  + {p}");
        }
    }
    Ok(())
}

fn list(repo: &tenzen_core::Repository) -> Result<()> {
    let policy = LargePolicyConfig::load(repo.root()).map_err(report)?;
    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct ListPayload<'a> {
            patterns: &'a [String],
        }
        crate::output::emit_data(
            "tz large",
            &ListPayload {
                patterns: &policy.large.patterns,
            },
        );
        return Ok(());
    }
    if policy.large.patterns.is_empty() {
        println!("No large-file patterns configured.");
        return Ok(());
    }
    println!("Large-file patterns ({}):", policy.large.patterns.len());
    for p in &policy.large.patterns {
        println!("  {p}");
    }
    Ok(())
}

fn status(repo: &tenzen_core::Repository) -> Result<()> {
    let policy = LargePolicyConfig::load(repo.root()).map_err(report)?;
    let mut object_count: u64 = 0;
    let mut total_bytes: u64 = 0;
    for oid in repo.large_store().iter_oids() {
        let oid = oid.map_err(report)?;
        object_count += 1;
        if let Some(bytes) = repo.large_store().size_on_disk(oid).map_err(report)? {
            total_bytes = total_bytes.saturating_add(bytes);
        }
    }
    let missing = repo.read_large_missing().map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct MissingEntry {
            path: String,
            oid: String,
        }
        #[derive(serde::Serialize)]
        struct StatusPayload {
            tracked_patterns: usize,
            local_large_objects: u64,
            local_large_bytes: u64,
            missing: Vec<MissingEntry>,
        }
        crate::output::emit_data(
            "tz large",
            &StatusPayload {
                tracked_patterns: policy.large.patterns.len(),
                local_large_objects: object_count,
                local_large_bytes: total_bytes,
                missing: missing
                    .iter()
                    .map(|(path, oid)| MissingEntry {
                        path: path.clone(),
                        oid: oid.to_hex(),
                    })
                    .collect(),
            },
        );
        return Ok(());
    }

    println!("Large-file status:");
    println!("  tracked patterns: {}", policy.large.patterns.len());
    println!("  local large objects: {object_count}");
    println!("  local large bytes:   {total_bytes}");
    println!("  missing locally:     {}", missing.len());
    for (path, oid) in &missing {
        println!("    - {path}  (content {})", short_oid(oid));
    }
    Ok(())
}

fn short_oid(oid: &tenzen_core::ObjectId) -> String {
    let hex = oid.to_hex();
    hex[..7].to_string()
}
