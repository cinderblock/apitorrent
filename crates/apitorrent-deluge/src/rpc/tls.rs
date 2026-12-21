//! TLS to Deluge's daemon, trusting exactly the certificate in its config directory (see
//! [`apitorrent_import::pin`]).
//!
//! `deluged` serves a self-signed certificate it made on first start,
//! `<config_dir>/ssl/daemon.cert` (`deluge/crypto_utils.py`): RSA 2048, SHA-256, subject
//! `CN=Deluge Daemon`, X.509 v1 with serial number 0 (pyOpenSSL never calls `set_version`),
//! valid three years and never renewed while the file exists. Deluge's own client checks
//! nothing. We pin it instead.
//!
//! Deluge (Twisted, pyOpenSSL) offers TLS 1.2 and 1.3 with ECDHE AES-GCM and `ChaCha20`
//! (`TLS_CIPHERS` in `crypto_utils.py`); rustls' defaults cover both.

use std::path::Path;

use apitorrent_import::files::Files;

pub use apitorrent_import::pin::{CertError, PinnedCert, client_config};

/// The daemon's certificate: `<config_dir>/ssl/daemon.cert`.
pub fn daemon_certificate(files: &Files, config_dir: &Path) -> Result<PinnedCert, CertError> {
    PinnedCert::from_pem_file(files, &config_dir.join("ssl").join("daemon.cert"))
}

#[cfg(test)]
mod tests;
