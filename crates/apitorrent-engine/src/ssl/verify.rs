//! Whether a certificate is good for a torrent's peers.
//!
//! rustls checks everything it can: the chain to the torrent's root, the dates, what the
//! certificate may be used for, and the signatures of the handshake. It can't check the name.
//! That is the torrent's, or `*`, and often stands in the common name only; none of these is a
//! host name, which is all rustls compares. So the name is compared here, as libtorrent does.
//!
//! Nothing here accepts a certificate that rustls refused.

use std::sync::Arc;
use std::time::SystemTime;

use apitorrent_metainfo::Info;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{ParsedCertificate, WebPkiClientVerifier};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error, RootCertStore,
    SignatureScheme,
};
use x509_parser::asn1_rs::Tag;
use x509_parser::certificate::X509Certificate;
use x509_parser::extensions::GeneralName;
use x509_parser::prelude::FromDer as _;
use x509_parser::x509::X509Version;

use super::{BadCertificate, CertificateFacts, provider, unix_time};

/// The tag of a DNS name among a certificate's alternative names.
const DNS_NAME: Tag = Tag(2);

/// A certificate of a peer's, or ours.
pub(super) struct Leaf<'a>(X509Certificate<'a>);

impl<'a> Leaf<'a> {
    pub(super) fn read(der: &'a CertificateDer<'_>) -> Option<Self> {
        let (rest, cert) = X509Certificate::from_der(der).ok()?;
        rest.is_empty().then_some(Self(cert))
    }

    pub(super) fn is_v3(&self) -> bool {
        self.0.version() == X509Version::V3
    }

    /// The DNS names it is for, byte for byte: a torrent's name needn't be ASCII, as a DNS name
    /// must be.
    fn dns_names(&self) -> Vec<&[u8]> {
        let Ok(Some(names)) = self.0.subject_alternative_name() else {
            return Vec::new();
        };
        let name = |n: &GeneralName<'a>| match n {
            GeneralName::DNSName(s) => Some(s.as_bytes()),
            GeneralName::Invalid(DNS_NAME, bytes) => Some(*bytes),
            _ => None,
        };
        names.value.general_names.iter().filter_map(name).collect()
    }

    /// The most specific common name of its subject: the last one.
    fn common_name(&self) -> Option<&[u8]> {
        let last = self.0.subject().iter_common_name().last()?;
        Some(last.as_slice())
    }

    fn names(&self) -> impl Iterator<Item = &[u8]> {
        self.dns_names().into_iter().chain(self.common_name())
    }

    /// Whether it is for the torrent of this name.
    fn is_for(&self, torrent: &[u8]) -> bool {
        self.names().any(|n| n == b"*" || n == torrent)
    }

    fn dates(&self) -> (SystemTime, SystemTime) {
        let v = self.0.validity();
        (
            unix_time(v.not_before.timestamp()),
            unix_time(v.not_after.timestamp()),
        )
    }

    pub(super) fn facts(&self) -> CertificateFacts {
        let mut names: Vec<String> = Vec::new();
        for n in self.names() {
            let n = String::from_utf8_lossy(n).into_owned();
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let (valid_from, valid_until) = self.dates();
        CertificateFacts {
            names,
            valid_from,
            valid_until,
        }
    }
}

/// The root certificate of one torrent: what its peers' certificates must come from.
#[derive(Debug)]
pub(super) struct Root {
    /// This root and no other.
    roots: Arc<RootCertStore>,
    clients: Arc<dyn ClientCertVerifier>,
    algorithms: WebPkiSupportedAlgorithms,
    dates: (SystemTime, SystemTime),
    /// The torrent's name, as its info dictionary has it.
    torrent: Vec<u8>,
}

impl Root {
    /// A torrent's; `None` for an ordinary one.
    pub(super) fn of(info: &Info) -> Option<Result<Self, BadCertificate>> {
        let pem = info.ssl_cert.as_deref()?;
        Some(Self::read(pem, info.exact_name()))
    }

    fn read(pem: &[u8], torrent: Vec<u8>) -> Result<Self, BadCertificate> {
        // Only the first, as libtorrent does.
        let der = CertificateDer::from_pem_slice(pem).map_err(|_| BadCertificate::NoCertificate)?;
        let dates = Leaf::read(&der).ok_or(BadCertificate::Unreadable)?.dates();
        let mut roots = RootCertStore::empty();
        roots.add(der).map_err(|_| BadCertificate::Unreadable)?;
        let roots = Arc::new(roots);
        let provider = provider();
        let clients = WebPkiClientVerifier::builder_with_provider(roots.clone(), provider.clone())
            .build()
            .map_err(|_| BadCertificate::Unreadable)?;
        Ok(Self {
            roots,
            clients,
            algorithms: provider.signature_verification_algorithms,
            dates,
            torrent,
        })
    }

    pub(super) fn dates(&self) -> (SystemTime, SystemTime) {
        self.dates
    }

    /// What peers would make of a chain of ours at a time, whichever side connects.
    pub(super) fn judge(&self, chain: &[CertificateDer<'_>], at: SystemTime) -> Result<(), Error> {
        let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let at = UnixTime::since_unix_epoch(since);
        let (leaf, between) = chain.split_first().ok_or(Error::NoCertificatesPresented)?;
        self.check_server(leaf, between, at)?;
        self.verify_client_cert(leaf, between, at)?;
        Ok(())
    }

    fn check_server(
        &self,
        leaf: &CertificateDer<'_>,
        between: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<(), Error> {
        rustls::client::verify_server_cert_signed_by_trust_anchor(
            &ParsedCertificate::try_from(leaf)?,
            &self.roots,
            between,
            now,
            self.algorithms.all,
        )?;
        self.check_the_rest(leaf, now)
    }

    /// What rustls doesn't look at: the name, and the root's own dates.
    fn check_the_rest(&self, leaf: &CertificateDer<'_>, now: UnixTime) -> Result<(), Error> {
        let now = unix_time(i64::try_from(now.as_secs()).unwrap_or(i64::MAX));
        if now > self.dates.1 {
            return Err(CertificateError::Expired.into());
        }
        if now < self.dates.0 {
            return Err(CertificateError::NotValidYet.into());
        }
        let leaf = Leaf::read(leaf).ok_or(CertificateError::BadEncoding)?;
        if leaf.is_for(&self.torrent) {
            Ok(())
        } else {
            Err(CertificateError::NotValidForName.into())
        }
    }
}

impl ServerCertVerifier for Root {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        // The info hash, which tells the peer which torrent we want. No certificate has it.
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.check_server(end_entity, intermediates, now)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

impl ClientCertVerifier for Root {
    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.clients.root_hint_subjects()
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        let verified = self
            .clients
            .verify_client_cert(end_entity, intermediates, now)?;
        self.check_the_rest(end_entity, now)?;
        Ok(verified)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.clients.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.clients.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.clients.supported_verify_schemes()
    }
}
