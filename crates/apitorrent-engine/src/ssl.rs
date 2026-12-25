//! SSL torrents: the publisher puts a root certificate in the `.torrent` (`ssl-cert`), and
//! every peer connection is TLS, where both sides show a certificate that root signed for this
//! torrent. The rules are libtorrent's (its manual, "SSL torrents").
//!
//! The root counts for the torrent's own peers and nothing else, and nothing else counts for
//! them. Trackers, web seeds, and the rest never see it.
//!
//! - [`PeerCertificate`]: ours, as the user got it from the publisher.
//! - [`Access`]: what an entry of a torrent needs to meet its peers, or why it can't.
//! - `verify`: whether a certificate is good for a torrent.
//! - `stream`: TLS on a peer connection, made or accepted.

use apitorrent_text::{Text, text};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use apitorrent_metainfo::Info;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{CertificateError, ClientConfig, Error, InconsistentKeys, ServerConfig};

mod stream;
mod verify;

pub(crate) use stream::{accept, connect, sniff};
use verify::{Leaf, Root};

/// The certificate and private key the user shows a torrent's peers.
#[derive(Clone)]
pub struct PeerCertificate {
    key: Arc<CertifiedKey>,
    facts: CertificateFacts,
}

/// What a certificate says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateFacts {
    /// The torrents it is for, by name: `*` for any that its publisher signs.
    pub names: Vec<String>,
    pub valid_from: SystemTime,
    pub valid_until: SystemTime,
}

/// Why a certificate or its key can't be used at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum BadCertificate {
    NoCertificate,
    Unreadable,
    Version1,
    NoKey,
    LockedKey,
    UnreadableKey,
    OtherKey,
}

impl BadCertificate {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NoCertificate => text!(
                "there is no certificate in it (PEM, starting with -----BEGIN CERTIFICATE-----)"
            ),
            Self::Unreadable => text!("the certificate can't be read"),
            Self::Version1 => {
                text!("the certificate is X.509 version 1; ask the publisher for one of version 3")
            }
            Self::NoKey => {
                text!("there is no private key in it (PEM, such as -----BEGIN PRIVATE KEY-----)")
            }
            Self::LockedKey => text!("the private key has a passphrase; give it without one"),
            Self::UnreadableKey => {
                text!("the private key can't be read, or is of a kind that isn't supported")
            }
            Self::OtherKey => text!("the private key isn't the certificate's"),
        }
    }
}

apitorrent_text::told!(BadCertificate);

/// Why an SSL torrent can't meet its peers now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum CertificateProblem {
    Missing,
    BadRoot,
    RootExpired,
    NotYetValid,
    Expired,
    OtherIssuer,
    OtherTorrent,
    WrongUse,
    Unusable,
}

impl CertificateProblem {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Missing => text!("it needs a certificate from its publisher"),
            Self::BadRoot => text!("the publisher's certificate in the torrent can't be read"),
            Self::RootExpired => text!("the publisher's certificate in the torrent has expired"),
            Self::NotYetValid => text!("your certificate isn't valid yet"),
            Self::Expired => text!("your certificate has expired"),
            Self::OtherIssuer => text!("your certificate isn't from this torrent's publisher"),
            Self::OtherTorrent => text!("your certificate is for another torrent"),
            Self::WrongUse => {
                text!("your certificate can't be used for connections in both directions")
            }
            Self::Unusable => text!("your certificate can't be used"),
        }
    }
}

apitorrent_text::told!(CertificateProblem);

impl fmt::Debug for PeerCertificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerCertificate")
            .field("facts", &self.facts)
            .finish_non_exhaustive()
    }
}

impl PeerCertificate {
    /// Read a certificate, with the ones between it and the root after it if there are any, and
    /// its key. Whether it is good for a torrent is another question: see
    /// [`certificate_problem`].
    pub fn from_pem(certificate: &str, key: &str) -> Result<Self, BadCertificate> {
        let chain = CertificateDer::pem_slice_iter(certificate.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| BadCertificate::Unreadable)?;
        let first = chain.first().ok_or(BadCertificate::NoCertificate)?;
        let leaf = Leaf::read(first).ok_or(BadCertificate::Unreadable)?;
        if !leaf.is_v3() {
            return Err(BadCertificate::Version1);
        }
        let facts = leaf.facts();
        // Both ways to write an encrypted key in PEM say so.
        if key.contains("ENCRYPTED") {
            return Err(BadCertificate::LockedKey);
        }
        let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(|e| match e {
            rustls::pki_types::pem::Error::NoItemsFound => BadCertificate::NoKey,
            _ => BadCertificate::UnreadableKey,
        })?;
        let key = CertifiedKey::from_der(chain, key, &provider()).map_err(|e| match e {
            Error::InconsistentKeys(InconsistentKeys::KeyMismatch) => BadCertificate::OtherKey,
            Error::InvalidCertificate(_) => BadCertificate::Unreadable,
            _ => BadCertificate::UnreadableKey,
        })?;
        Ok(Self {
            key: Arc::new(key),
            facts,
        })
    }

    pub fn facts(&self) -> &CertificateFacts {
        &self.facts
    }
}

/// Until when the root in an SSL torrent is valid. `None` for an ordinary torrent, or when it
/// can't be read.
pub fn publisher_valid_until(info: &Info) -> Option<SystemTime> {
    let root = Root::of(info)?.ok()?;
    Some(root.dates().1)
}

/// Why `certificate` doesn't let us meet the peers of the torrent at `now`; `None` when it does,
/// or when the torrent is an ordinary one, which needs none.
pub fn certificate_problem(
    info: &Info,
    certificate: Option<&PeerCertificate>,
    now: SystemTime,
) -> Option<CertificateProblem> {
    Access::of(info, certificate).problem(now)
}

/// How an entry of a torrent meets its peers.
#[derive(Debug, Clone)]
pub(crate) enum Access {
    /// It is an ordinary torrent.
    Open,
    /// It is an SSL torrent: this way, or for this reason not at all.
    Tls(Result<Arc<Tls>, CertificateProblem>),
}

/// TLS with the peers of one torrent, showing one certificate.
#[derive(Debug)]
pub(crate) struct Tls {
    pub(crate) client: Arc<ClientConfig>,
    pub(crate) server: Arc<ServerConfig>,
    /// From when until when each is valid: our certificate, and the root.
    ours: (SystemTime, SystemTime),
    root: (SystemTime, SystemTime),
}

impl Access {
    pub(crate) fn of(info: &Info, certificate: Option<&PeerCertificate>) -> Self {
        match Root::of(info) {
            None => Self::Open,
            Some(Err(_)) => Self::Tls(Err(CertificateProblem::BadRoot)),
            Some(Ok(root)) => Self::Tls(
                certificate
                    .ok_or(CertificateProblem::Missing)
                    .and_then(|c| Tls::new(root, c).map(Arc::new)),
            ),
        }
    }

    /// Why it can't meet its peers at `now`.
    pub(crate) fn problem(&self, now: SystemTime) -> Option<CertificateProblem> {
        match self {
            Self::Open => None,
            Self::Tls(Err(problem)) => Some(*problem),
            Self::Tls(Ok(tls)) => tls.problem(now),
        }
    }

    pub(crate) fn tls(&self) -> Option<&Arc<Tls>> {
        match self {
            Self::Tls(Ok(tls)) => Some(tls),
            Self::Open | Self::Tls(Err(_)) => None,
        }
    }
}

impl Tls {
    fn new(root: Root, ours: &PeerCertificate) -> Result<Self, CertificateProblem> {
        let dates = root.dates();
        let mine = (ours.facts.valid_from, ours.facts.valid_until);
        if dates.1 < mine.0 {
            // The root ends before ours begins: there is no time when both are right.
            return Err(CertificateProblem::RootExpired);
        }
        // Dates pass, and are looked at whenever it matters. For the rest, ask what peers would
        // make of it at a time when they are right.
        let from = mine.0.max(dates.0);
        let until = mine.1.min(dates.1).max(from);
        let at = SystemTime::now().clamp(from, until);
        root.judge(&ours.key.cert, at).map_err(|e| match e {
            Error::InvalidCertificate(e) => problem_of(&e),
            _ => CertificateProblem::Unusable,
        })?;
        Self::build(root, ours).map_err(|_| CertificateProblem::Unusable)
    }

    /// How to meet peers with this certificate, whatever they would make of it.
    fn build(root: Root, ours: &PeerCertificate) -> Result<Self, Error> {
        let dates = root.dates();
        let mine = (ours.facts.valid_from, ours.facts.valid_until);
        let root = Arc::new(root);
        let shown = Arc::new(SingleCertAndKey::from(ours.key.clone()));
        let mut client = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .dangerous()
            // It checks all that rustls's own does except the name, which is no host name here.
            .with_custom_certificate_verifier(root.clone())
            .with_client_cert_resolver(shown.clone());
        // A resumed session wouldn't look at the certificates again.
        client.resumption = rustls::client::Resumption::disabled();
        let mut server = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .with_client_cert_verifier(root)
            .with_cert_resolver(shown);
        server.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        server.send_tls13_tickets = 0;
        Ok(Self {
            client: Arc::new(client),
            server: Arc::new(server),
            ours: mine,
            root: dates,
        })
    }

    fn problem(&self, now: SystemTime) -> Option<CertificateProblem> {
        if now > self.root.1 {
            Some(CertificateProblem::RootExpired)
        } else if now > self.ours.1 {
            Some(CertificateProblem::Expired)
        } else if now < self.ours.0.max(self.root.0) {
            Some(CertificateProblem::NotYetValid)
        } else {
            None
        }
    }
}

fn problem_of(e: &CertificateError) -> CertificateProblem {
    use CertificateError as E;
    match e {
        E::UnknownIssuer | E::BadSignature => CertificateProblem::OtherIssuer,
        E::NotValidForName => CertificateProblem::OtherTorrent,
        E::InvalidPurpose | E::InvalidPurposeContext { .. } => CertificateProblem::WrongUse,
        // Of one between it and the root.
        E::Expired | E::ExpiredContext { .. } => CertificateProblem::Expired,
        E::NotValidYet | E::NotValidYetContext { .. } => CertificateProblem::NotYetValid,
        _ => CertificateProblem::Unusable,
    }
}

fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: std::sync::LazyLock<Arc<CryptoProvider>> =
        std::sync::LazyLock::new(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    PROVIDER.clone()
}

fn unix_time(secs: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).unwrap_or(0))
}

#[cfg(test)]
mod tests;
