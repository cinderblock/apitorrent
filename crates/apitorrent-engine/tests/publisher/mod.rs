//! A publisher of SSL torrents, made on the fly: a root certificate, and the ones it signs.

use std::time::{Duration, SystemTime};

use rcgen::{CertificateParams, DnType, Issuer, KeyPair, SanType};

pub const HOUR: Duration = Duration::from_secs(3600);

pub struct Publisher {
    /// Its root certificate, for the `.torrent`.
    pub root: String,
    issuer: Issuer<'static, KeyPair>,
}

/// A certificate to sign: valid for an hour, for both directions.
#[derive(Clone, Copy)]
pub struct Order<'a> {
    /// The DNS names among its alternative names, and its common name.
    pub alternative: &'a [&'a str],
    pub common: Option<&'a str>,
    pub from: SystemTime,
    pub until: SystemTime,
    pub client_only: bool,
}

impl<'a> Order<'a> {
    /// For the torrent of this name, as its alternative name.
    pub fn torrent(name: &'a [&'a str; 1]) -> Self {
        Self {
            alternative: name,
            ..Self::common("a peer")
        }
    }

    /// With only a common name.
    pub fn common(name: &'a str) -> Self {
        Self {
            alternative: &[],
            common: Some(name),
            from: SystemTime::now() - HOUR,
            until: SystemTime::now() + HOUR,
            client_only: false,
        }
    }
}

impl Publisher {
    pub fn new() -> Self {
        Self::until(SystemTime::now() + 24 * HOUR)
    }

    /// One whose root is valid until then.
    pub fn until(end: SystemTime) -> Self {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.not_before = (SystemTime::now() - 48 * HOUR).into();
        params.not_after = end.into();
        params
            .distinguished_name
            .push(DnType::CommonName, "A publisher");
        let root = params.self_signed(&key).unwrap().pem();
        Self {
            root,
            issuer: Issuer::new(params, key),
        }
    }

    /// A certificate and its private key, as PEM.
    pub fn sign(&self, order: Order<'_>) -> (String, String) {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.distinguished_name = rcgen::DistinguishedName::new();
        if let Some(name) = order.common {
            params.distinguished_name.push(DnType::CommonName, name);
        }
        for &name in order.alternative {
            let name = name.try_into().unwrap();
            params.subject_alt_names.push(SanType::DnsName(name));
        }
        params.not_before = order.from.into();
        params.not_after = order.until.into();
        if order.client_only {
            params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
        }
        let cert = params.signed_by(&key, &self.issuer).unwrap();
        (cert.pem(), key.serialize_pem())
    }
}
