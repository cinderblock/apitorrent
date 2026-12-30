//! TLS for HTTPS trackers, and for whatever else needs it ([`strict_tls`]).
//!
//! Certificates are verified by the operating system, through `rustls-platform-verifier`:
//! `CertGetCertificateChain` on Windows, `Security.framework` on macOS, and the system trust
//! store (with webpki) on Linux. That includes the OS's revocation checks and any
//! enterprise roots the user has installed.
//!
//! **There is no way to turn verification off.** This module builds the only TLS
//! configurations the crate uses, [`crate::TrackerConfig`] has no TLS settings, and the
//! `reqwest` client is never exposed, so nothing outside the crate can swap in a
//! permissive verifier or call `danger_accept_invalid_certs`. A tracker with a self-signed
//! or expired certificate fails with [`crate::TrackerError::Network`]; the integration test
//! `https_rejects_self_signed_certificate` checks this.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustls::ClientConfig;
use rustls::client::Resumption;
use rustls_platform_verifier::BuilderVerifierExt as _;

use crate::error::TrackerError;

/// How long the system's trusted roots, once read, serve for more configurations. A start makes
/// several at once, and reading them is a good part of a start without torrents. Short, so that
/// one made later knows of roots installed since.
const ROOTS_SERVE: Duration = Duration::from_secs(10);

/// The rustls configuration for every HTTPS tracker request: [`strict_tls`], for HTTP/1.1.
pub(crate) fn client_config(bound: bool) -> Result<ClientConfig, TrackerError> {
    let mut config = strict_tls(bound)?;
    // reqwest is built without HTTP/2; announce and scrape are single small GETs.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

/// A rustls configuration that verifies the server as this module describes, for any
/// protocol.
///
/// The crypto provider is passed in explicitly (aws-lc-rs), so this neither depends on nor
/// changes rustls's process-wide default provider.
///
/// `bound`: for a client that keeps to one network interface. Windows and macOS may fetch
/// certificates and revocation lists while they verify, over whatever interface they like,
/// and so tell others which tracker is in use from the wrong address. There the check is
/// webpki's, as it always is on Linux, with the OS's trusted roots.
pub fn strict_tls(bound: bool) -> Result<ClientConfig, TrackerError> {
    static RECENT: [Mutex<Option<(Instant, ClientConfig)>>; 2] =
        [Mutex::new(None), Mutex::new(None)];
    let mut recent = RECENT[usize::from(bound)]
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut config = match &*recent {
        Some((read, config)) if read.elapsed() < ROOTS_SERVE => config.clone(),
        _ => {
            let config = read_roots(bound)?;
            *recent = Some((Instant::now(), config.clone()));
            config
        }
    };
    // Clones would share the sessions to resume, by which a server could tell that two clients,
    // perhaps on different networks, are one.
    config.resumption = Resumption::default();
    Ok(config)
}

fn read_roots(bound: bool) -> Result<ClientConfig, TrackerError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(TrackerError::network)?;
    let builder = match offline_roots(bound) {
        Some(roots) => builder.with_root_certificates(roots),
        None => builder
            .with_platform_verifier()
            .map_err(TrackerError::network)?,
    };
    Ok(builder.with_no_client_auth())
}

/// The roots to check with when the system's verifier mustn't be used.
#[cfg(any(windows, target_os = "macos"))]
fn offline_roots(bound: bool) -> Option<rustls::RootCertStore> {
    bound.then(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        // Windows installs a root when something first needs it, so its store alone misses
        // common ones. Mozilla's list fills the gap.
        roots.add_parsable_certificates(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned());
        roots
    })
}

/// On Linux the verifier asks nobody, so it serves both.
#[cfg(not(any(windows, target_os = "macos")))]
fn offline_roots(_bound: bool) -> Option<rustls::RootCertStore> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_with_either_verifier() {
        for bound in [false, true] {
            let config = client_config(bound).expect("a verifier is available");
            // SNI is needed for the server to pick the certificate the verifier then checks
            // against the hostname.
            assert!(config.enable_sni);
            assert_eq!(config.alpn_protocols, [b"http/1.1".to_vec()]);
            let any = strict_tls(bound).expect("a verifier is available");
            assert!(any.enable_sni);
            assert!(any.alpn_protocols.is_empty());
        }
    }
}
