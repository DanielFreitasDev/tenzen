//! Commit signing — SSH, GPG, and Sigstore backends.
//!
//! Each backend is a [`Signer`]: takes the unsigned commit body and
//! returns a PEM/armor envelope to embed as the `gpgsig` header on the
//! [`Commit`](crate::object::Commit). SSH is implemented in-process via
//! the `ssh-key` crate; GPG and Sigstore shell out to the system tools
//! (`gpg`, `cosign`/`gitsign`) — we don't want to pull a full OIDC stack
//! into the binary just to sign a commit.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ssh_key::{HashAlg, LineEnding, PrivateKey};

use crate::config::{SigningBackend, SigningConfig};
use crate::error::TenzenError;

/// Default SSH key location, relative to the user's home directory.
const DEFAULT_KEY_RELATIVE: &str = ".ssh/id_ed25519";

/// SSH-signing namespace mandated by the OpenSSH `sshsig` protocol for
/// commit signatures. Matches what `git config gpg.format ssh` uses.
const SSH_SIG_NAMESPACE: &str = "git";

/// Anything that can produce an armor-encoded signature over a payload.
pub(crate) trait Signer {
    /// Returns the armored signature envelope (PEM-encoded for SSH,
    /// `-----BEGIN PGP SIGNATURE-----...` for GPG, etc.).
    fn sign(&self, payload: &[u8]) -> Result<String, TenzenError>;
}

/// Builds the right signer for the active configuration. Validates
/// preconditions (key file present, external binary on PATH) so the
/// error surfaces as soon as the user toggles signing on, not on the
/// next `tz commit`.
pub(crate) fn make_signer(config: &SigningConfig) -> Result<Box<dyn Signer>, TenzenError> {
    match config.backend {
        SigningBackend::Ssh => {
            let key_path = resolve_key_path(config.key_path.as_deref())?;
            Ok(Box::new(SshSigner { key_path }))
        }
        SigningBackend::Gpg => Ok(Box::new(GpgSigner {
            key_id: config.key_id.clone(),
        })),
        SigningBackend::Sigstore => Ok(Box::new(SigstoreSigner {
            tool: detect_sigstore_tool()?,
            identity: config.identity.clone(),
        })),
    }
}

// ---------- SSH ----------

/// SSH/Ed25519 signer using `ssh-key`.
pub(crate) struct SshSigner {
    pub(crate) key_path: PathBuf,
}

impl Signer for SshSigner {
    fn sign(&self, payload: &[u8]) -> Result<String, TenzenError> {
        sign_payload_ssh(payload, &self.key_path)
    }
}

/// Signs `payload` with the OpenSSH private key at `key_path`, returning
/// the full PEM-armored `-----BEGIN SSH SIGNATURE-----...` envelope.
///
/// Passphrase-protected keys surface as [`TenzenError::SigningFailed`].
pub(crate) fn sign_payload_ssh(payload: &[u8], key_path: &Path) -> Result<String, TenzenError> {
    let key = PrivateKey::read_openssh_file(key_path).map_err(|e| TenzenError::SigningFailed {
        reason: format!("could not read key at {}: {e}", key_path.display()),
    })?;
    let sig = key
        .sign(SSH_SIG_NAMESPACE, HashAlg::Sha512, payload)
        .map_err(|e| TenzenError::SigningFailed {
            reason: e.to_string(),
        })?;
    sig.to_pem(LineEnding::LF)
        .map_err(|e| TenzenError::SigningFailed {
            reason: e.to_string(),
        })
}

/// Resolves which SSH key file to read.
///
/// Resolution order:
/// 1. `configured` (typically `signing.key_path` from `.tenzen/config`),
///    with a leading `~/` expanded against `$HOME`.
/// 2. `$HOME/.ssh/id_ed25519` if no override is set.
///
/// Returns [`TenzenError::SigningKeyNotFound`] when the resolved path
/// does not exist on disk.
pub(crate) fn resolve_key_path(configured: Option<&str>) -> Result<PathBuf, TenzenError> {
    let raw = match configured {
        Some(s) => s.to_string(),
        None => format!("~/{DEFAULT_KEY_RELATIVE}"),
    };
    let path = expand_home(&raw);
    if !path.is_file() {
        return Err(TenzenError::SigningKeyNotFound { path });
    }
    Ok(path)
}

// ---------- GPG ----------

/// GPG signer that shells out to `gpg --detach-sign --armor`. We don't
/// embed `gpgme` because most users already have `gpg` configured with
/// keys and agents — calling it gives us battle-tested behaviour for
/// free.
pub(crate) struct GpgSigner {
    pub(crate) key_id: Option<String>,
}

impl Signer for GpgSigner {
    fn sign(&self, payload: &[u8]) -> Result<String, TenzenError> {
        let mut cmd = Command::new("gpg");
        cmd.arg("--armor")
            .arg("--detach-sign")
            .arg("--no-tty")
            .arg("--batch");
        if let Some(id) = &self.key_id {
            cmd.arg("--local-user").arg(id);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| TenzenError::SigningFailed {
                reason: format!(
                    "could not spawn `gpg` — install GnuPG or switch backend ({e})"
                ),
            })?;
        {
            use std::io::Write as _;
            let stdin = child.stdin.as_mut().ok_or_else(|| TenzenError::SigningFailed {
                reason: "gpg child closed stdin unexpectedly".to_string(),
            })?;
            stdin.write_all(payload).map_err(|e| TenzenError::SigningFailed {
                reason: format!("gpg stdin write failed: {e}"),
            })?;
        }
        let output = child.wait_with_output().map_err(|e| TenzenError::SigningFailed {
            reason: format!("gpg exited abnormally: {e}"),
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            return Err(TenzenError::SigningFailed {
                reason: format!("gpg failed (exit {}): {stderr}", output.status),
            });
        }
        String::from_utf8(output.stdout).map_err(|e| TenzenError::SigningFailed {
            reason: format!("gpg produced non-UTF-8 armor: {e}"),
        })
    }
}

// ---------- Sigstore ----------

/// Which external tool we'll invoke for Sigstore signing. `gitsign`
/// matches the Git-commit convention closely; `cosign` is the generic
/// fallback. We detect at signer-construction time so an invalid setup
/// fails fast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SigstoreTool {
    Gitsign,
    Cosign,
}

pub(crate) struct SigstoreSigner {
    pub(crate) tool: SigstoreTool,
    pub(crate) identity: Option<String>,
}

impl Signer for SigstoreSigner {
    fn sign(&self, payload: &[u8]) -> Result<String, TenzenError> {
        match self.tool {
            SigstoreTool::Gitsign => sign_with_gitsign(payload, self.identity.as_deref()),
            SigstoreTool::Cosign => sign_with_cosign(payload, self.identity.as_deref()),
        }
    }
}

fn detect_sigstore_tool() -> Result<SigstoreTool, TenzenError> {
    if which_on_path("gitsign") {
        return Ok(SigstoreTool::Gitsign);
    }
    if which_on_path("cosign") {
        return Ok(SigstoreTool::Cosign);
    }
    Err(TenzenError::SigningFailed {
        reason: "neither `gitsign` nor `cosign` was found on PATH — install one of them \
                 (https://docs.sigstore.dev/) or switch to backend `ssh`/`gpg`"
            .to_string(),
    })
}

fn sign_with_gitsign(payload: &[u8], identity: Option<&str>) -> Result<String, TenzenError> {
    // `gitsign` is a drop-in `gpg`-shaped tool; the `--armor --detach-sign`
    // arguments match GPG's CLI on purpose, so we can reuse the same
    // wire shape. Identity is implicit (uses OIDC token).
    let _ = identity;
    let mut cmd = Command::new("gitsign");
    cmd.arg("--armor").arg("--detach-sign");
    run_to_armor("gitsign", cmd, payload)
}

fn sign_with_cosign(payload: &[u8], identity: Option<&str>) -> Result<String, TenzenError> {
    // `cosign sign-blob --output-signature -` writes the base64 bundle
    // to stdout. We wrap it in a Sigstore armor envelope (we own the
    // surrounding `-----BEGIN ... -----` marker so verifiers know which
    // tool to use).
    let mut cmd = Command::new("cosign");
    cmd.arg("sign-blob")
        .arg("--yes")
        .arg("--output-signature")
        .arg("-");
    if let Some(id) = identity {
        cmd.arg("--identity-token").arg(id);
    }
    // cosign expects the blob path on the CLI; piping via stdin isn't
    // supported. Use the special "-" sentinel which cosign reads from
    // stdin in recent versions.
    cmd.arg("-");
    let armor = run_to_armor("cosign", cmd, payload)?;
    Ok(format!(
        "-----BEGIN SIGSTORE SIGNATURE-----\n{}\n-----END SIGSTORE SIGNATURE-----\n",
        armor.trim()
    ))
}

fn run_to_armor(name: &str, mut cmd: Command, payload: &[u8]) -> Result<String, TenzenError> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TenzenError::SigningFailed {
            reason: format!("could not spawn `{name}`: {e}"),
        })?;
    {
        use std::io::Write as _;
        let stdin = child.stdin.as_mut().ok_or_else(|| TenzenError::SigningFailed {
            reason: format!("{name} child closed stdin"),
        })?;
        stdin.write_all(payload).map_err(|e| TenzenError::SigningFailed {
            reason: format!("{name} stdin write failed: {e}"),
        })?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| TenzenError::SigningFailed {
            reason: format!("{name} exited abnormally: {e}"),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(TenzenError::SigningFailed {
            reason: format!("{name} failed (exit {}): {stderr}", output.status),
        });
    }
    String::from_utf8(output.stdout).map_err(|e| TenzenError::SigningFailed {
        reason: format!("{name} produced non-UTF-8 armor: {e}"),
    })
}

/// Lightweight `which`: walks `$PATH` looking for `name` (or
/// `name.exe` on Windows). We deliberately don't pull a `which` crate
/// for one helper.
fn which_on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            let win = dir.join(format!("{name}.exe"));
            if win.is_file() {
                return true;
            }
        }
    }
    false
}

/// Expands a leading `~/` against `$HOME`. Returns the input unchanged
/// when no expansion applies (or when `$HOME` is missing).
fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_key::private::Ed25519Keypair;
    use ssh_key::rand_core::OsRng;

    fn write_fresh_key(dir: &Path) -> PathBuf {
        let keypair = Ed25519Keypair::random(&mut OsRng);
        let key = PrivateKey::from(keypair);
        let path = dir.join("id_ed25519");
        key.write_openssh_file(&path, LineEnding::LF).unwrap();
        path
    }

    #[test]
    fn sign_payload_produces_pem_envelope() {
        let tmp = tempfile::TempDir::new().unwrap();
        let key_path = write_fresh_key(tmp.path());
        let pem = sign_payload_ssh(b"hello world", &key_path).unwrap();
        assert!(pem.starts_with("-----BEGIN SSH SIGNATURE-----"));
        assert!(pem.contains("-----END SSH SIGNATURE-----"));
    }

    #[test]
    fn resolve_key_path_errors_when_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join("nope");
        let err = resolve_key_path(Some(missing.to_str().unwrap())).unwrap_err();
        match err {
            TenzenError::SigningKeyNotFound { path } => assert_eq!(path, missing),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn resolve_key_path_expands_tilde() {
        let tmp = tempfile::TempDir::new().unwrap();
        // Stash a fake key under <tmp>/.ssh/id_ed25519 and pretend HOME
        // points at <tmp>.
        std::fs::create_dir_all(tmp.path().join(".ssh")).unwrap();
        write_fresh_key(&tmp.path().join(".ssh"));
        let prev_home = std::env::var_os("HOME");
        // SAFETY: tests in this module run single-threaded relative to
        // each other but other tests in the crate might read $HOME
        // concurrently. ssh-key crate also reads it in some paths.
        // Restore unconditionally at the end.
        // SAFETY: std::env::set_var is unsafe in some channels; we
        // use the still-safe interface here.
        std::env::set_var("HOME", tmp.path());
        let resolved = resolve_key_path(None);
        // Always restore HOME before asserting so a panic leaves a clean env.
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let resolved = resolved.unwrap();
        assert_eq!(resolved, tmp.path().join(DEFAULT_KEY_RELATIVE));
    }

    #[test]
    fn make_signer_ssh_returns_ssh_signer() {
        let tmp = tempfile::TempDir::new().unwrap();
        let key_path = write_fresh_key(tmp.path());
        let cfg = SigningConfig {
            enabled: true,
            backend: SigningBackend::Ssh,
            key_path: Some(key_path.to_string_lossy().into_owned()),
            key_id: None,
            identity: None,
        };
        let signer = make_signer(&cfg).unwrap();
        let armor = signer.sign(b"abc").unwrap();
        assert!(armor.starts_with("-----BEGIN SSH SIGNATURE-----"));
    }

    #[test]
    fn make_signer_sigstore_without_tools_errors_with_hint() {
        // Save and clear PATH so the detector finds neither binary.
        let prev = std::env::var_os("PATH");
        std::env::set_var("PATH", "");
        let cfg = SigningConfig {
            enabled: true,
            backend: SigningBackend::Sigstore,
            ..SigningConfig::default()
        };
        let result = make_signer(&cfg);
        // Restore PATH unconditionally before asserting so a panic leaves
        // a clean env for subsequent tests.
        match prev {
            Some(v) => std::env::set_var("PATH", v),
            None => std::env::remove_var("PATH"),
        }
        match result {
            Err(TenzenError::SigningFailed { reason }) => {
                assert!(reason.contains("gitsign") || reason.contains("cosign"));
            }
            Err(other) => panic!("unexpected error: {other:?}"),
            Ok(_) => panic!("expected error when no sigstore tool is on PATH"),
        }
    }

    #[test]
    fn which_on_path_finds_real_binary() {
        // `sh` is universally available on Unix; on Windows `cmd` lives
        // in System32 which is always on PATH. We pick the right
        // probe per platform.
        #[cfg(unix)]
        let probe = "sh";
        #[cfg(windows)]
        let probe = "cmd";
        assert!(which_on_path(probe), "expected {probe} on PATH");
    }
}
