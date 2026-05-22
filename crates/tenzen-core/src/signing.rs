//! Commit signing (Phase 7) — SSH/Ed25519 only.
//!
//! Reads an OpenSSH-formatted private key from disk and produces a
//! PEM-armored SSH signature over the commit payload. The signature is
//! attached to the [`Commit`](crate::object::Commit) as the `gpgsig`
//! header so it round-trips through the object store.
//!
//! GPG and Sigstore are out of scope for Phase 7.

use std::path::{Path, PathBuf};

use ssh_key::{HashAlg, LineEnding, PrivateKey};

use crate::error::TenzenError;

/// Default SSH key location, relative to the user's home directory.
const DEFAULT_KEY_RELATIVE: &str = ".ssh/id_ed25519";

/// SSH-signing namespace mandated by the OpenSSH `sshsig` protocol for
/// commit signatures. Matches what `git config gpg.format ssh` uses.
const SSH_SIG_NAMESPACE: &str = "git";

/// Resolves which key file to read.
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

/// Signs `payload` with the OpenSSH private key at `key_path`, returning
/// the full PEM-armored `-----BEGIN SSH SIGNATURE-----...` envelope.
///
/// Passphrase-protected keys are not supported in Phase 7; they surface
/// as [`TenzenError::SigningFailed`].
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
}
