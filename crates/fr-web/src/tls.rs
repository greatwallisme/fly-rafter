// Rust guideline compliant 2026-11-23
//! TLS material loading (dsh `host/webserver/src/index.ts` `readTlsFile` /
//! `createSecureServer` face, ported).
//!
//! Both files are read once, before the listener binds: an unreadable or empty
//! file, invalid PEM, or a key that does not match the certificate rejects
//! initialization rather than falling back to HTTP. The material is never
//! re-read, so replacing a certificate takes a reload. The diagnostics carry
//! the paths that failed and never the material itself.

use std::path::Path;
use std::sync::Arc;

use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

use crate::config::TlsPaths;

/// Reads one TLS material file for activation.
///
/// # Errors
///
/// An unreadable file or empty content (node:tls silently accepts empty
/// content, which would bind a listener that can never complete a handshake)
/// reports the config field and the resolved path.
fn read_material(field: &str, path: &Path) -> Result<String, String> {
    let content =
        fr_fs_util::read_to_string_bounded(path, fr_fs_util::TOOL_READ_LIMIT, "web asset read")
            .map_err(|error| {
                format!(
                    "webserver: cannot read tls.{field} {}: {error}",
                    path.display()
                )
            })?;
    if content.trim().is_empty() {
        return Err(format!(
            "webserver: tls.{field} {} is empty",
            path.display()
        ));
    }
    Ok(content)
}

/// Loads the TLS material and builds the server config.
///
/// # Errors
///
/// An unreadable or empty file, invalid PEM, or a key that does not match the
/// certificate reports the verbatim diagnostic family (never the material).
pub fn load_server_config(paths: &TlsPaths) -> Result<Arc<ServerConfig>, String> {
    install_crypto_provider();
    let cert_path = Path::new(&paths.cert_file);
    let key_path = Path::new(&paths.key_file);
    let cert_pem = read_material("cert-file", cert_path)?;
    let key_pem = read_material("key-file", key_path)?;

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| unusable(cert_path, key_path, &error.to_string()))?;
    if certs.is_empty() {
        return Err(unusable(
            cert_path,
            key_path,
            "the certificate file carries no certificate",
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|error| unusable(cert_path, key_path, &error.to_string()))?;

    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| unusable(cert_path, key_path, &error.to_string()))?;
    Ok(Arc::new(config))
}

/// Installs the workspace's crypto provider once.
///
/// Cargo feature unification can enable both `ring` and `aws-lc-rs` in one
/// build (a dependency's features are additive), which leaves rustls unable to
/// pick a process-level provider on its own. The workspace standardizes on
/// aws-lc-rs, so the listener installs it explicitly and leaves an
/// already-installed provider (a host that chose first) untouched.
fn install_crypto_provider() {
    static INSTALL: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    INSTALL.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// The unusable-material diagnostic family (`... are not a usable certificate
/// and key pair: ...`).
fn unusable(cert_path: &Path, key_path: &Path, detail: &str) -> String {
    format!(
        "webserver: tls.cert-file {} and tls.key-file {} are not a usable certificate and key pair: {detail}",
        cert_path.display(),
        key_path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::load_server_config;
    use crate::config::TlsPaths;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    /// A temporary fixture file removed on drop (no residue across runs).
    struct TempFile(PathBuf);

    impl TempFile {
        fn new(name: &str, body: &[u8]) -> Self {
            let path =
                std::env::temp_dir().join(format!("fr-web-tls-{name}-{}", uuid::Uuid::new_v4()));
            std::fs::write(&path, body).expect("temp fixture written");
            Self(path)
        }

        fn path(&self) -> String {
            self.0.display().to_string()
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn tls_material_failures_reject_before_bind() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let other_key = std::fs::read_to_string(base.join("tls-other-key.pem"))
            .expect("the mismatched key fixture ships in the repo");
        let mismatched_key = TempFile::new("mismatch", other_key.as_bytes());
        let empty = TempFile::new("empty", b"   \n");
        let garbage = TempFile::new("garbage", b"-----BEGIN GARBAGE-----\nnope\n");

        let cases: [(&str, TlsPaths, &str); 4] = [
            (
                "absent",
                TlsPaths {
                    cert_file: base.join("tls-absent.pem").display().to_string(),
                    key_file: fixture("tls-key.pem").display().to_string(),
                },
                "cannot read tls.cert-file",
            ),
            (
                "empty",
                TlsPaths {
                    cert_file: empty.path(),
                    key_file: fixture("tls-key.pem").display().to_string(),
                },
                "is empty",
            ),
            (
                "invalid pem",
                TlsPaths {
                    cert_file: garbage.path(),
                    key_file: fixture("tls-key.pem").display().to_string(),
                },
                "not a usable certificate and key pair",
            ),
            (
                "mismatched",
                TlsPaths {
                    cert_file: fixture("tls-cert.pem").display().to_string(),
                    key_file: mismatched_key.path(),
                },
                "not a usable certificate and key pair",
            ),
        ];
        for (label, paths, expected) in cases {
            let error = load_server_config(&paths).expect_err("unusable material refuses");
            assert!(error.contains(expected), "{label}: {error}");
            assert!(!error.contains("PRIVATE KEY"), "{label} leaks key: {error}");
        }
    }

    #[test]
    fn loads_the_matching_pair() {
        // Building the config with a mismatched pair is the refusal path; a
        // successful build is the only observable the pair matched, so the
        // assertion is the load itself (a debug-formatted config would leak
        // the key material into output).
        let config = load_server_config(&TlsPaths {
            cert_file: fixture("tls-cert.pem").display().to_string(),
            key_file: fixture("tls-key.pem").display().to_string(),
        })
        .expect("the matching pair loads");
        assert!(std::sync::Arc::strong_count(&config) >= 1);
    }
}
