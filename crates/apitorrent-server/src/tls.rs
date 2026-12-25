//! Built-in HTTPS: HSTS, the pairing endpoint, and the plain-HTTP side that answers ACME
//! HTTP-01 challenges and redirects everything else. The listeners are in `listen`.
//!
//! Certificates come from an [`apitorrent_tls::CertStore`], which the daemon fills from
//! bring-your-own files, a self-signed certificate or ACME. The store resolves the
//! certificate per handshake, so renewals and reloads apply to new connections at once.
//!
//! Handshakes run in their own tasks, off the accept loop, so a slow or stalled client
//! can't hold up others; at most [`MAX_HANDSHAKES`] run at once and each has
//! [`HANDSHAKE_TIMEOUT`]. ALPN offers `h2` and `http/1.1`. The sync WebSocket works over
//! both: HTTP/1.1 `Upgrade`, or HTTP/2 extended CONNECT (RFC 8441), which axum enables.

use apitorrent_text::text;
use std::time::{Duration, SystemTime};

use axum::Json;
use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

use apitorrent_tls::acme::AcmeStatus;
use apitorrent_tls::{CertSource, CertStore};
use apitorrent_types::tls::{AcmeState, TlsCertificate, TlsCertificateSource, TlsStatus};

use crate::guard::{Guard, strip_port};
use crate::listen::{Listeners, Local};
use crate::routes::error;
use crate::{AppState, ServeError, ServerConfig};

/// Most TLS handshakes in progress at once; connections beyond it are closed at once.
pub const MAX_HANDSHAKES: usize = 512;
/// A client that hasn't finished its handshake by then is dropped.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// `Strict-Transport-Security` on HTTPS responses: one year, this host only.
const HSTS: &str = "max-age=31536000";

/// How the API serves HTTPS.
#[derive(Debug, Clone)]
pub struct TlsServe {
    /// The certificates to present.
    pub store: CertStore,
    /// ACME progress, shown by `GET /api/v1/tls`, when ACME supplies the certificate.
    pub acme: Option<watch::Receiver<AcmeStatus>>,
    /// Also listen for plain HTTP on this port, wherever the API listens: ACME HTTP-01
    /// answers, and a permanent redirect to HTTPS for everything else.
    pub redirect_port: Option<u16>,
    /// The HTTPS port browsers use, for redirects. The listen port, unless a port forward
    /// maps another one (443) to it.
    pub https_port: u16,
}

/// What request handlers need to know about TLS.
#[derive(Debug, Clone)]
pub(crate) struct TlsCtx {
    store: CertStore,
    acme: Option<watch::Receiver<AcmeStatus>>,
}

impl TlsCtx {
    /// The SPKI SHA-256 of the certificate being served now, which paired devices are
    /// bound to. The self-signed key that pinning is for stays the same across renewals.
    pub(crate) fn served_key(&self) -> Option<[u8; 32]> {
        self.store.current().map(|c| c.info.spki_sha256)
    }
}

impl TlsServe {
    /// The TLS context request handlers see, for another listener sharing these
    /// certificates.
    pub(crate) fn ctx(&self) -> TlsCtx {
        TlsCtx {
            store: self.store.clone(),
            acme: self.acme.clone(),
        }
    }

    pub(crate) fn acceptor(&self) -> Result<TlsAcceptor, ServeError> {
        self.store
            .server_config()
            .map(TlsAcceptor::from)
            .map_err(|e| ServeError::Tls(e.to_string()))
    }

    pub(crate) fn redirect_router(&self, config: &ServerConfig, listeners: Listeners) -> Router {
        redirect_router(RedirectState {
            store: self.store.clone(),
            guard: Guard::new(&config.public_hosts),
            https_port: self.https_port,
            listeners,
        })
    }

    pub(crate) fn log_certificate(&self) {
        let Some(cert) = self.store.current() else {
            tracing::warn!("no TLS certificate yet; HTTPS handshakes fail until ACME gets one");
            return;
        };
        let info = &cert.info;
        tracing::info!(
            source = ?cert.source,
            names = ?info.dns_names,
            ips = ?info.ip_addresses,
            pairing_code = %info.pairing_code(),
            spki_sha256 = %info.spki_sha256_hex(),
            "serving TLS certificate"
        );
    }
}

/// The request's host, from `Host` (HTTP/1.1) or the URI authority (HTTP/2).
pub(crate) fn request_host(req: &Request) -> Option<&str> {
    req.headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| {
            req.uri()
                .authority()
                .map(axum::http::uri::Authority::as_str)
        })
}

/// Add `Strict-Transport-Security`, except for loopback names and IP addresses. HSTS covers
/// every port of a host, so on `localhost` it would force the user's other local servers
/// to HTTPS; browsers ignore it for IP addresses anyway.
pub(crate) async fn hsts(req: Request, next: Next) -> Response {
    let send = request_host(&req).is_some_and(|h| {
        let host = strip_port(h).trim_start_matches('[').trim_end_matches(']');
        host.parse::<std::net::IpAddr>().is_err() && !crate::authn::is_loopback_host(host)
    });
    let mut resp = next.run(req).await;
    if send {
        resp.headers_mut().insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static(HSTS),
        );
    }
    resp
}

fn unix_ms(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The certificate the server uses for HTTPS.
#[utoipa::path(
    get,
    path = "/tls",
    operation_id = "getTls",
    tag = "Server",
    responses((status = 200, body = TlsStatus))
)]
pub(crate) async fn status(State(s): State<AppState>) -> Json<TlsStatus> {
    let Some(tls) = &s.tls else {
        return Json(TlsStatus {
            enabled: false,
            certificate: None,
            acme: None,
        });
    };
    let certificate = tls.store.current().map(|c| TlsCertificate {
        source: match c.source {
            CertSource::Provided => TlsCertificateSource::Provided,
            CertSource::SelfSigned => TlsCertificateSource::SelfSigned,
            CertSource::Acme => TlsCertificateSource::Acme,
        },
        spki_sha256: c.info.spki_sha256_hex(),
        pairing_code: c.info.pairing_code(),
        not_before_ms: unix_ms(c.info.not_before),
        not_after_ms: unix_ms(c.info.not_after),
        dns_names: c.info.dns_names.clone(),
        ip_addresses: c
            .info
            .ip_addresses
            .iter()
            .map(ToString::to_string)
            .collect(),
    });
    let acme = tls.acme.as_ref().map(|rx| {
        let a = rx.borrow();
        AcmeState {
            domains: a.domains.clone(),
            directory_url: a.directory_url.clone(),
            next_attempt_ms: a.next_attempt_ms,
            last_issued_ms: a.last_issued_ms,
            last_error: a.last_error.clone(),
            consecutive_failures: a.consecutive_failures,
        }
    });
    Json(TlsStatus {
        enabled: true,
        certificate,
        acme,
    })
}

#[derive(Debug, Clone)]
struct RedirectState {
    store: CertStore,
    guard: Guard,
    https_port: u16,
    listeners: Listeners,
}

/// The plain-HTTP side: ACME HTTP-01 answers, and a redirect to HTTPS for anything else.
fn redirect_router(state: RedirectState) -> Router {
    Router::new()
        .route("/.well-known/acme-challenge/{token}", get(http01))
        .fallback(redirect)
        .with_state(state)
}

async fn http01(State(s): State<RedirectState>, Path(token): Path<String>) -> Response {
    match s.store.http01_response(&token) {
        Some(key_authorization) => (
            [(header::CONTENT_TYPE, "application/octet-stream")],
            key_authorization,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn redirect(State(s): State<RedirectState>, req: Request) -> Response {
    // Only redirect to names this server answers to: never an open redirect.
    let local = req.extensions().get::<Local>().copied();
    let Some(authority) = request_host(&req).filter(|h| s.guard.allows(h, local)) else {
        return error(
            StatusCode::MISDIRECTED_REQUEST,
            "unknown_host",
            text!("this server does not answer to that host name"),
        )
        .into_response();
    };
    let host = strip_port(&authority.to_ascii_lowercase()).to_owned();
    // Whoever comes to an address of ours, rather than a name, comes past any port forward.
    let port = if s.guard.allows_authority(authority) {
        s.https_port
    } else {
        s.listeners.port()
    };
    let port = if port == 443 {
        String::new()
    } else {
        format!(":{port}")
    };
    let path = req
        .uri()
        .path_and_query()
        .map_or("/", axum::http::uri::PathAndQuery::as_str);
    let location = format!("https://{host}{port}{path}");
    match HeaderValue::from_str(&location) {
        Ok(v) => (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, v)]).into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}
