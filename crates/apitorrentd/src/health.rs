//! `apitorrentd healthcheck`: ask the running daemon's `GET /health`, for a container's
//! HEALTHCHECK (no curl in the image) or a service monitor. It reads the same settings as
//! the daemon (`APITORRENT_*` variables or flags), so it finds the same address.
//!
//! With built-in HTTPS it verifies the server like any client does, never less: it pins the
//! key of the certificate the daemon is serving, read from the file the daemon serves it
//! from (`--tls-cert`, the self-signed certificate in the data directory, or the stored
//! ACME certificate). So the check passes only if the listener holds that key's private
//! half. Right after a certificate changes on disk, the daemon may serve the old one for a
//! few seconds (it checks files every 10 s); a health check's retries cover that.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use apitorrent_client::{SpkiHash, Trust};

use apitorrent_server::Listen;

use crate::tls::{self, TlsArgs};

const TIMEOUT: Duration = Duration::from_secs(5);

/// Where to reach the API from this machine: a wildcard listen address is reached on the
/// loopback address of its family.
fn target(api: SocketAddr) -> SocketAddr {
    let ip = match api.ip() {
        IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, api.port())
}

/// Everywhere the API may be listening. Interfaces chosen in the settings take the place of
/// `--api`, but this machine's own address then always stays.
pub(crate) fn targets(api: &[Listen]) -> Vec<SocketAddr> {
    let named = api.iter().any(|l| matches!(l, Listen::Interface { .. }));
    let all = if named {
        apitorrent_netif::interfaces()
    } else {
        Vec::new()
    };
    let here = api
        .first()
        .map(|l| SocketAddr::from((Ipv4Addr::LOCALHOST, l.port())));
    let mut out: Vec<SocketAddr> = Vec::new();
    for a in api
        .iter()
        .flat_map(|l| l.addresses(&all))
        .map(target)
        .chain(here)
    {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// The trust for the request: the served certificate's key with built-in TLS.
pub(crate) fn trust(args: &TlsArgs, data_dir: &Path) -> Result<Option<Trust>, String> {
    let Some(path) = tls::served_cert_path(args, data_dir) else {
        return Ok(None);
    };
    let pem = std::fs::read(&path).map_err(|e| {
        format!(
            "{}: {e} (with ACME, the first certificate may not be issued yet)",
            path.display()
        )
    })?;
    let leaf = apitorrent_tls::read_pem_certificates(&pem)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .into_iter()
        .next()
        .ok_or_else(|| format!("{}: no certificate", path.display()))?;
    let spki_sha256 =
        SpkiHash::of_certificate(&leaf).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(Trust::Pinned { spki_sha256 }))
}

/// A client for the daemon on this machine, and the URL it is at.
pub(crate) fn client(
    api: SocketAddr,
    trust: Option<&Trust>,
) -> Result<(reqwest::Client, String), String> {
    let scheme = if trust.is_some() { "https" } else { "http" };
    let url = format!("{scheme}://{}", target(api));
    // Plain HTTP never touches the TLS configuration, but reqwest wants one; the OS
    // verifier is the strict default.
    let config = apitorrent_client::trust::client_config(trust.unwrap_or(&Trust::Os))
        .map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .use_preconfigured_tls((*config).clone())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    Ok((client, url))
}

/// `GET <api>/health`; `Ok` on 200.
async fn check(api: SocketAddr, trust: Option<&Trust>) -> Result<(), String> {
    let (client, url) = client(api, trust)?;
    let url = format!("{url}/health");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("{url}: {}", error_chain(&e)))?;
    if resp.status() == reqwest::StatusCode::OK {
        Ok(())
    } else {
        Err(format!("{url}: HTTP {}", resp.status()))
    }
}

pub(crate) fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut source = e.source();
    while let Some(inner) = source {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        source = inner.source();
    }
    s
}

/// Healthy when any of its addresses answers: an interface may be down.
async fn check_any(targets: Vec<SocketAddr>, trust: Option<Trust>) -> Result<(), String> {
    let checks = targets.into_iter().map(|a| check(a, trust.as_ref()));
    let results = futures_util::future::join_all(checks).await;
    let mut problems = Vec::new();
    for r in results {
        match r {
            Ok(()) => return Ok(()),
            Err(e) => problems.push(e),
        }
    }
    Err(problems.join("; "))
}

pub async fn run(api: &[Listen], args: &TlsArgs, data_dir: &Path) -> ExitCode {
    let result = match trust(args, data_dir) {
        Ok(trust) => check_any(targets(api), trust).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("unhealthy: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use clap::Parser;
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use apitorrent_server::Listen;

    use super::{check, check_any, target, targets, trust};
    use crate::tls::TlsArgs;

    #[derive(Parser)]
    struct Flags {
        #[command(flatten)]
        tls: TlsArgs,
    }

    /// A TLS server on 127.0.0.1 that answers every request with 200.
    async fn serve_tls(cert: &rcgen::Certificate, key: &rcgen::KeyPair) -> SocketAddr {
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(apitorrent_tls::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if tls.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let _ = tls
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        )
                        .await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        addr
    }

    fn self_signed() -> (rcgen::Certificate, rcgen::KeyPair) {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        (cert, key)
    }

    /// Only the server holding the served certificate's key passes.
    #[tokio::test]
    async fn https_pins_the_served_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = self_signed();
        let cert_file = dir.path().join("fullchain.pem");
        let key_file = dir.path().join("privkey.pem");
        std::fs::write(&cert_file, cert.pem()).unwrap();
        std::fs::write(&key_file, key.serialize_pem()).unwrap();
        let flags = Flags::try_parse_from([
            "apitorrentd".as_ref(),
            "--tls-cert".as_ref(),
            cert_file.as_os_str(),
            "--tls-key".as_ref(),
            key_file.as_os_str(),
        ])
        .unwrap();
        let pinned = trust(&flags.tls, dir.path()).unwrap();
        assert!(pinned.is_some());

        let ours = serve_tls(&cert, &key).await;
        check(ours, pinned.as_ref()).await.unwrap();

        let (other_cert, other_key) = self_signed();
        let impostor = serve_tls(&other_cert, &other_key).await;
        let err = check(impostor, pinned.as_ref()).await.unwrap_err();
        assert!(err.contains("PinMismatch"), "{err}");

        // Without built-in TLS there is nothing to pin, and the check uses plain HTTP.
        let plain = Flags::try_parse_from(["apitorrentd"]).unwrap();
        assert!(trust(&plain.tls, dir.path()).unwrap().is_none());
        // A missing certificate file is unhealthy, not a fallback to anything weaker.
        let missing = Flags::try_parse_from(["apitorrentd", "--tls-self-signed"]).unwrap();
        assert!(trust(&missing.tls, dir.path()).is_err());
    }

    #[test]
    fn a_wildcard_address_is_reached_on_loopback() {
        let t = |s: &str| target(s.parse().unwrap()).to_string();
        assert_eq!(t("0.0.0.0:8742"), "127.0.0.1:8742");
        assert_eq!(t("[::]:8742"), "[::1]:8742");
        assert_eq!(t("127.0.0.1:9000"), "127.0.0.1:9000");
        assert_eq!(t("10.1.2.3:8742"), "10.1.2.3:8742");
        // With several, each is tried, and this machine's own address after them.
        let api: Vec<Listen> = ["10.1.2.3:8742", "0.0.0.0:9000", "no-such-interface:1"]
            .map(|s| s.parse().unwrap())
            .into();
        let all: Vec<_> = targets(&api).iter().map(ToString::to_string).collect();
        assert_eq!(all, ["10.1.2.3:8742", "127.0.0.1:9000", "127.0.0.1:8742"]);
    }

    async fn serve(status: axum::http::StatusCode) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app =
            axum::Router::new().route("/health", axum::routing::get(move || async move { status }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    #[tokio::test]
    async fn healthy_only_on_200() {
        let up = serve(axum::http::StatusCode::OK).await;
        check(up, None).await.unwrap();
        let sick = serve(axum::http::StatusCode::SERVICE_UNAVAILABLE).await;
        check_any(vec![sick, up], None).await.unwrap();
        check_any(vec![sick], None).await.unwrap_err();
        assert!(check(sick, None).await.unwrap_err().contains("503"));
        // Nothing listening.
        let gone = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        assert!(check(gone, None).await.is_err());
    }
}
