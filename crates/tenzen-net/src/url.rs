//! Remote URL parsing.
//!
//! Phase 5 only honours local filesystem URLs — `file:///path` or a plain
//! path — but every other scheme parses so the CLI can return a typed
//! [`Error::NetworkUnsupportedScheme`] instead of a generic "not
//! implemented" message.

use std::path::PathBuf;

use tenzen_core::TenzenError;

/// Recognised URL schemes. Only [`UrlScheme::Local`] is wired in Phase 5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlScheme {
    /// A local filesystem path (`file://` or a plain path).
    Local,
    /// `http://` or `https://`.
    Http,
    /// `ssh://` or `git@host:path` shorthand.
    Ssh,
    /// `git://` (the unauthenticated Git wire protocol).
    Git,
}

impl UrlScheme {
    /// Returns the canonical name printed in error messages.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "file",
            Self::Http => "http",
            Self::Ssh => "ssh",
            Self::Git => "git",
        }
    }
}

/// A parsed remote URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteUrl {
    /// Original input as provided by the caller (kept for logging /
    /// oplog entries / error messages).
    pub original: String,
    /// Resolved scheme.
    pub scheme: UrlScheme,
    /// For [`UrlScheme::Local`], the filesystem path it points at.
    pub local_path: Option<PathBuf>,
}

impl RemoteUrl {
    /// Parses an input string into a [`RemoteUrl`].
    ///
    /// Recognised forms:
    ///   * `file:///absolute/path`
    ///   * `https://host/path` (parsed but use yields `NetworkUnsupportedScheme`)
    ///   * `ssh://user@host/path` and `user@host:path` (parsed but unsupported)
    ///   * `git://host/path` (parsed but unsupported)
    ///   * any other input is treated as a local filesystem path.
    pub fn parse(input: &str) -> Result<Self, TenzenError> {
        if input.is_empty() {
            return Err(TenzenError::NetworkError {
                reason: "URL is empty".to_string(),
            });
        }
        if let Some(rest) = input.strip_prefix("file://") {
            return Ok(Self {
                original: input.to_string(),
                scheme: UrlScheme::Local,
                local_path: Some(PathBuf::from(rest)),
            });
        }
        if input.starts_with("http://") || input.starts_with("https://") {
            return Ok(Self {
                original: input.to_string(),
                scheme: UrlScheme::Http,
                local_path: None,
            });
        }
        if input.starts_with("ssh://") {
            return Ok(Self {
                original: input.to_string(),
                scheme: UrlScheme::Ssh,
                local_path: None,
            });
        }
        if input.starts_with("git://") {
            return Ok(Self {
                original: input.to_string(),
                scheme: UrlScheme::Git,
                local_path: None,
            });
        }
        // Git's `user@host:path` shorthand — disambiguated from
        // `C:\path` on Windows by requiring a `@` before the colon.
        if let Some(colon) = input.find(':') {
            let head = &input[..colon];
            if head.contains('@') && !head.contains('/') {
                return Ok(Self {
                    original: input.to_string(),
                    scheme: UrlScheme::Ssh,
                    local_path: None,
                });
            }
        }
        // Fall through: treat as a local filesystem path.
        Ok(Self {
            original: input.to_string(),
            scheme: UrlScheme::Local,
            local_path: Some(PathBuf::from(input)),
        })
    }

    /// Returns the local path if the URL resolves to a local filesystem
    /// location, otherwise errors with [`TenzenError::NetworkUnsupportedScheme`].
    pub fn require_local(&self) -> Result<&PathBuf, TenzenError> {
        match &self.local_path {
            Some(path) => Ok(path),
            None => Err(TenzenError::NetworkUnsupportedScheme {
                scheme: self.scheme.as_str().to_string(),
            }),
        }
    }

    /// Returns a best-effort directory basename for the URL. Used by
    /// `tz clone` when the user doesn't pass an explicit destination.
    pub fn default_directory_name(&self) -> String {
        let raw = if let Some(path) = &self.local_path {
            path.file_name().map_or_else(
                || self.original.clone(),
                |s| s.to_string_lossy().to_string(),
            )
        } else {
            self.original
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or(&self.original)
                .to_string()
        };
        raw.strip_suffix(".git").unwrap_or(&raw).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_file_url() {
        let url = RemoteUrl::parse("file:///tmp/source.git").unwrap();
        assert_eq!(url.scheme, UrlScheme::Local);
        assert_eq!(
            url.local_path.as_deref(),
            Some(std::path::Path::new("/tmp/source.git"))
        );
    }

    #[test]
    fn parses_plain_local_path() {
        let url = RemoteUrl::parse("/tmp/source.git").unwrap();
        assert_eq!(url.scheme, UrlScheme::Local);
        assert!(url.local_path.is_some());
    }

    #[test]
    fn parses_https_url() {
        let url = RemoteUrl::parse("https://example.com/x/y.git").unwrap();
        assert_eq!(url.scheme, UrlScheme::Http);
        assert!(url.require_local().is_err());
    }

    #[test]
    fn parses_ssh_shorthand() {
        let url = RemoteUrl::parse("git@github.com:owner/repo.git").unwrap();
        assert_eq!(url.scheme, UrlScheme::Ssh);
    }

    #[test]
    fn empty_url_errors() {
        assert!(RemoteUrl::parse("").is_err());
    }

    #[test]
    fn default_directory_strips_git_suffix() {
        let url = RemoteUrl::parse("file:///tmp/source.git").unwrap();
        assert_eq!(url.default_directory_name(), "source");
    }

    #[test]
    fn default_directory_for_https() {
        let url = RemoteUrl::parse("https://example.com/owner/awesome.git/").unwrap();
        assert_eq!(url.default_directory_name(), "awesome");
    }
}
