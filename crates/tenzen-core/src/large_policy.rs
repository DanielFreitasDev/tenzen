//! Versioned large-file and sparse-checkout policy — `.tenzen/large.toml`.
//!
//! One TOML file carries two related concerns:
//!
//! * `[large].patterns` — globs that select which paths get pointer-blob
//!   treatment at stage time. The actual file bytes go to the
//!   [`LargeFileStore`](crate::large_store::LargeFileStore); the tree
//!   carries a small pointer blob in their place.
//! * `[sparse].patterns` — globs that select which paths actually get
//!   materialised into the working tree on checkout. An empty list means
//!   "no sparse filter; include everything"; otherwise only paths matching
//!   at least one glob are written.
//!
//! Both lists are versioned with the repository, so an oplog snapshot can
//! roll them back the way it does refs and the index.

use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::io_ctx;

/// Current on-disk version of `.tenzen/large.toml`.
pub const LARGE_POLICY_VERSION: u32 = 1;

/// Parsed shape of `.tenzen/large.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargePolicyConfig {
    /// Format version. Currently always [`LARGE_POLICY_VERSION`].
    #[serde(default = "default_version")]
    pub version: u32,
    /// Large-file rules.
    #[serde(default)]
    pub large: LargeRules,
    /// Sparse-checkout rules.
    #[serde(default)]
    pub sparse: SparseRules,
}

/// Patterns that route files into the large-file store at stage time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeRules {
    /// Glob patterns. Match semantics follow [`globset`]: `*` does not
    /// cross `/`, `**` crosses path segments, and patterns are checked
    /// against the repo-relative path with `/` as the separator.
    #[serde(default)]
    pub patterns: Vec<String>,
    /// Files whose on-disk byte size meets or exceeds this threshold get
    /// large-file treatment even if they don't match any glob. `None`
    /// disables the size-based rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_size_bytes: Option<u64>,
}

/// Patterns that restrict which paths get materialised into the working
/// tree on checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseRules {
    /// Glob patterns. An empty list disables the filter (everything is
    /// included). A non-empty list includes only paths matching at
    /// least one glob.
    #[serde(default)]
    pub patterns: Vec<String>,
}

fn default_version() -> u32 {
    LARGE_POLICY_VERSION
}

impl LargePolicyConfig {
    /// Path the policy is read from inside a repository.
    pub fn path_in(repo_root: &Path) -> PathBuf {
        repo_root.join(".tenzen").join("large.toml")
    }

    /// Loads the policy. Returns [`LargePolicyConfig::default`] if the
    /// file is missing or empty.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = Self::path_in(repo_root);
        if !io_ctx::try_exists(&path)? {
            return Ok(Self::default());
        }
        let text = io_ctx::read_to_string(&path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(&text).map_err(|e| TenzenError::InvalidObject {
            context: "large.toml".to_string(),
            reason: e.to_string(),
        })
    }

    /// Writes the policy as TOML. The `.tenzen/` directory must exist
    /// (typically `Repository::init` is what creates it).
    pub fn save(&self, repo_root: &Path) -> Result<(), TenzenError> {
        let mut to_write = self.clone();
        to_write.version = LARGE_POLICY_VERSION;
        let text = toml::to_string(&to_write).map_err(|e| TenzenError::InvalidObject {
            context: "large.toml".to_string(),
            reason: e.to_string(),
        })?;
        io_ctx::write(&Self::path_in(repo_root), text.as_bytes())
    }

    /// Compiles the glob sets for fast repeated matching.
    ///
    /// This walks both pattern lists, builds [`GlobSet`]s, and returns a
    /// [`CompiledLargePolicy`] that callers like `stage`, `status`, and
    /// `apply_tree_to_worktree` use once per operation.
    pub fn compile(&self) -> Result<CompiledLargePolicy, TenzenError> {
        let large = build_globset(&self.large.patterns, "large")?;
        let sparse_enabled = !self.sparse.patterns.is_empty();
        let sparse = build_globset(&self.sparse.patterns, "sparse")?;
        Ok(CompiledLargePolicy {
            large,
            sparse,
            sparse_enabled,
            min_size_bytes: self.large.min_size_bytes,
        })
    }
}

/// Compiled view of [`LargePolicyConfig`] for fast repeated matching.
#[derive(Clone, Debug)]
pub struct CompiledLargePolicy {
    /// Glob set for `[large].patterns`.
    large: GlobSet,
    /// Glob set for `[sparse].patterns`. Meaningful only when
    /// `sparse_enabled` is `true`.
    sparse: GlobSet,
    /// `true` iff `[sparse].patterns` was non-empty.
    sparse_enabled: bool,
    /// Size threshold from [`LargeRules::min_size_bytes`].
    min_size_bytes: Option<u64>,
}

impl CompiledLargePolicy {
    /// Returns `true` when the repo-relative `path` matches any
    /// `[large].patterns` glob.
    pub fn is_large(&self, path: &str) -> bool {
        self.large.is_match(path)
    }

    /// Returns `true` when `bytes` meets or exceeds the configured size
    /// threshold (used by `stage` to auto-route arbitrary big files to
    /// the large store without an explicit glob).
    pub fn is_large_by_size(&self, bytes: u64) -> bool {
        self.min_size_bytes.is_some_and(|t| bytes >= t)
    }

    /// Effective auto-large threshold in bytes, if configured.
    pub fn min_size_bytes(&self) -> Option<u64> {
        self.min_size_bytes
    }

    /// Returns `true` when `path` should be materialised under the
    /// current sparse rules. With sparse disabled (empty patterns) this
    /// is always `true`; otherwise the path must match at least one
    /// sparse glob.
    pub fn is_included(&self, path: &str) -> bool {
        if !self.sparse_enabled {
            return true;
        }
        self.sparse.is_match(path)
    }

    /// Whether any sparse rules are active. `false` means everything is
    /// included.
    pub fn sparse_enabled(&self) -> bool {
        self.sparse_enabled
    }
}

fn build_globset(patterns: &[String], context: &'static str) -> Result<GlobSet, TenzenError> {
    // `literal_separator(true)` gives Git-style semantics: `*` matches
    // within a path segment but does not cross `/`. `**` is still the
    // explicit way to cross segments.
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let glob = GlobBuilder::new(pat)
            .literal_separator(true)
            .build()
            .map_err(|e| TenzenError::InvalidObject {
                context: format!("large.toml [{context}]"),
                reason: format!("invalid glob {pat:?}: {e}"),
            })?;
        builder.add(glob);
    }
    builder.build().map_err(|e| TenzenError::InvalidObject {
        context: format!("large.toml [{context}]"),
        reason: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_repo() -> tempfile::TempDir {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        tmp
    }

    #[test]
    fn load_missing_returns_default() {
        let tmp = fresh_repo();
        let cfg = LargePolicyConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg, LargePolicyConfig::default());
    }

    #[test]
    fn load_empty_returns_default() {
        let tmp = fresh_repo();
        std::fs::write(tmp.path().join(".tenzen").join("large.toml"), "").unwrap();
        let cfg = LargePolicyConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg, LargePolicyConfig::default());
    }

    #[test]
    fn load_with_large_patterns() {
        let tmp = fresh_repo();
        let body = r#"
            version = 1
            [large]
            patterns = ["*.psd", "videos/*.mp4"]
        "#;
        std::fs::write(tmp.path().join(".tenzen").join("large.toml"), body).unwrap();
        let cfg = LargePolicyConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg.large.patterns, vec!["*.psd", "videos/*.mp4"]);
        assert!(cfg.sparse.patterns.is_empty());
    }

    #[test]
    fn round_trip_through_save_then_load() {
        let tmp = fresh_repo();
        let cfg = LargePolicyConfig {
            version: LARGE_POLICY_VERSION,
            large: LargeRules {
                patterns: vec!["**/*.zip".to_string()],
                min_size_bytes: None,
            },
            sparse: SparseRules {
                patterns: vec!["src/**".to_string(), "docs/**".to_string()],
            },
        };
        cfg.save(tmp.path()).unwrap();
        let round = LargePolicyConfig::load(tmp.path()).unwrap();
        assert_eq!(round, cfg);
    }

    #[test]
    fn malformed_toml_errors() {
        let tmp = fresh_repo();
        std::fs::write(
            tmp.path().join(".tenzen").join("large.toml"),
            "not = valid = toml",
        )
        .unwrap();
        assert!(LargePolicyConfig::load(tmp.path()).is_err());
    }

    #[test]
    fn invalid_glob_errors_on_compile() {
        let cfg = LargePolicyConfig {
            version: LARGE_POLICY_VERSION,
            large: LargeRules {
                patterns: vec!["[unterminated".to_string()],
                min_size_bytes: None,
            },
            sparse: SparseRules::default(),
        };
        assert!(cfg.compile().is_err());
    }

    #[test]
    fn large_matching_uses_globset_semantics() {
        let cfg = LargePolicyConfig {
            version: LARGE_POLICY_VERSION,
            large: LargeRules {
                patterns: vec!["assets/*.psd".to_string(), "**/*.zip".to_string()],
                min_size_bytes: None,
            },
            sparse: SparseRules::default(),
        };
        let compiled = cfg.compile().unwrap();
        assert!(compiled.is_large("assets/photo.psd"));
        assert!(compiled.is_large("data/archive.zip"));
        assert!(compiled.is_large("deep/nested/archive.zip"));
        assert!(
            !compiled.is_large("assets/deep/photo.psd"),
            "* must not cross /"
        );
        assert!(!compiled.is_large("photo.psd"));
        assert!(!compiled.is_large("readme.txt"));
    }

    #[test]
    fn sparse_empty_includes_everything() {
        let cfg = LargePolicyConfig::default();
        let compiled = cfg.compile().unwrap();
        assert!(!compiled.sparse_enabled());
        assert!(compiled.is_included("anything"));
        assert!(compiled.is_included("deep/nested/path.bin"));
    }

    #[test]
    fn sparse_active_includes_only_matching() {
        let cfg = LargePolicyConfig {
            version: LARGE_POLICY_VERSION,
            large: LargeRules::default(),
            sparse: SparseRules {
                patterns: vec!["src/**".to_string()],
            },
        };
        let compiled = cfg.compile().unwrap();
        assert!(compiled.sparse_enabled());
        assert!(compiled.is_included("src/main.rs"));
        assert!(compiled.is_included("src/lib/inner.rs"));
        assert!(!compiled.is_included("docs/readme.md"));
        assert!(!compiled.is_included("Cargo.toml"));
    }

    #[test]
    fn unknown_sections_are_tolerated() {
        let tmp = fresh_repo();
        let body = r#"
            version = 1
            [random_section]
            something = true
            [large]
            patterns = ["*.bin"]
        "#;
        std::fs::write(tmp.path().join(".tenzen").join("large.toml"), body).unwrap();
        let cfg = LargePolicyConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg.large.patterns, vec!["*.bin"]);
    }
}
