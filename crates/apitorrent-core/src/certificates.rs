//! The certificates users show the peers of SSL torrents (see `apitorrent_engine::ssl`).
//!
//! One belongs to a torrent in a space, as its trackers do. It is in the database with its
//! private key, and goes when the torrent is removed. The key is never read back out of here:
//! only the engine and backups get it.
//!
//! What can't be read is refused when it is given. A certificate that can, but doesn't let the
//! torrent connect (it has expired, say), is kept, and the torrent shows what is wrong with it.

use apitorrent_text::text;
use std::time::{SystemTime, UNIX_EPOCH};

use apitorrent_engine::ssl::{self, BadCertificate, PeerCertificate};
use apitorrent_metainfo::Info;
use apitorrent_types::ssl::{
    CertificateFacts, CertificateFiles, CertificateProblem, SslStatus, StoredCertificate,
};

use crate::{Core, CoreError, Key};

/// The most each part may take. A long chain is a few kilobytes.
const MAX_PEM: usize = 256 * 1024;

/// Read what a user gave, for an SSL torrent: the certificate, or why it can't be used at all.
pub(crate) fn read(files: &CertificateFiles) -> Result<PeerCertificate, CoreError> {
    let key = files.private_key.as_deref().unwrap_or_default();
    let dh = files.dh_params.as_deref().unwrap_or_default();
    if [&files.certificate, key, dh]
        .iter()
        .any(|p| p.len() > MAX_PEM)
    {
        return Err(CoreError::InvalidRequest(text!(
            "that is too long for a certificate"
        )));
    }
    if !dh.trim().is_empty() && !dh.contains("-----BEGIN ") {
        return Err(CoreError::InvalidRequest(text!(
            "the DH parameters aren't PEM (-----BEGIN DH PARAMETERS-----)"
        )));
    }
    PeerCertificate::from_pem(&files.certificate, key).map_err(CoreError::Certificate)
}

/// The same, for what is in the database or came from another client: one that can't be used
/// is as good as none, which the torrent then says.
pub(crate) fn stored(key: &Key, files: &CertificateFiles) -> Option<PeerCertificate> {
    read(files)
        .inspect_err(|e| tracing::warn!(torrent = %key, error = %e, "can't use its certificate"))
        .ok()
}

pub(crate) fn code(e: BadCertificate) -> &'static str {
    match e {
        BadCertificate::NoCertificate => "certificate_missing",
        BadCertificate::Unreadable => "certificate_unreadable",
        BadCertificate::Version1 => "certificate_version",
        BadCertificate::NoKey => "private_key_missing",
        BadCertificate::LockedKey => "private_key_locked",
        BadCertificate::UnreadableKey => "private_key_unreadable",
        BadCertificate::OtherKey => "private_key_mismatch",
    }
}

pub(crate) fn problem(p: ssl::CertificateProblem) -> CertificateProblem {
    use ssl::CertificateProblem as P;
    match p {
        P::Missing => CertificateProblem::Missing,
        P::BadRoot => CertificateProblem::BadPublisher,
        P::RootExpired => CertificateProblem::PublisherExpired,
        P::NotYetValid => CertificateProblem::NotYetValid,
        P::Expired => CertificateProblem::Expired,
        P::OtherIssuer => CertificateProblem::OtherPublisher,
        P::OtherTorrent => CertificateProblem::OtherTorrent,
        P::WrongUse => CertificateProblem::WrongUse,
        P::Unusable => CertificateProblem::Unusable,
    }
}

fn unix_ms(at: SystemTime) -> i64 {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

/// How an SSL torrent does with this certificate now; `None` for an ordinary torrent.
pub(crate) fn status(info: &Info, certificate: Option<&PeerCertificate>) -> Option<SslStatus> {
    info.ssl_cert.as_ref()?;
    Some(SslStatus {
        publisher_valid_until: ssl::publisher_valid_until(info).map(unix_ms),
        certificate: certificate.map(|c| {
            let facts = c.facts();
            CertificateFacts {
                names: facts.names.clone(),
                valid_from: unix_ms(facts.valid_from),
                valid_until: unix_ms(facts.valid_until),
            }
        }),
        problem: ssl::certificate_problem(info, certificate, SystemTime::now()).map(problem),
    })
}

fn ordinary() -> CoreError {
    CoreError::NotSsl(text!(
        "this isn't an SSL torrent, so it takes no certificate"
    ))
}

/// A certificate that comes with a torrent that is being added.
pub(crate) fn for_new(info: &Info, files: Option<&CertificateFiles>) -> Result<(), CoreError> {
    let Some(files) = files else { return Ok(()) };
    if info.ssl_cert.is_none() {
        return Err(ordinary());
    }
    read(files).map(drop)
}

/// What a magnet link is told that comes with one.
pub(crate) fn with_magnet() -> CoreError {
    CoreError::NotSsl(text!(
        "a magnet link doesn't say whether it is an SSL torrent; add its .torrent file, or give \
         the certificate once its metadata is here"
    ))
}

impl Core {
    /// The certificate a torrent that is about to start shows its peers.
    pub(crate) async fn certificate_of(
        &self,
        key: &Key,
        info: &Info,
    ) -> Result<Option<Box<PeerCertificate>>, CoreError> {
        if info.ssl_cert.is_none() {
            return Ok(None);
        }
        let k = key.clone();
        let files = self.db(move |db| db.certificate(&k)).await?;
        Ok(files.and_then(|f| stored(key, &f)).map(Box::new))
    }

    /// What is stored for a torrent, without the private key.
    pub async fn certificate(&self, key: &Key) -> Result<StoredCertificate, CoreError> {
        if !self.taken(key) {
            return Err(CoreError::NotFound);
        }
        let k = key.clone();
        let files = self.db(move |db| db.certificate(&k)).await?;
        Ok(
            files.map_or_else(StoredCertificate::default, |f| StoredCertificate {
                certificate: Some(f.certificate),
                dh_params: f.dh_params,
            }),
        )
    }

    /// Show an SSL torrent's peers this certificate from now on, or with `None` no longer one,
    /// which stops it. Answers how the torrent does with it.
    pub async fn set_certificate(
        &self,
        key: &Key,
        files: Option<CertificateFiles>,
    ) -> Result<SslStatus, CoreError> {
        let handle = self.handle(key)?;
        let torrent = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            e.torrent.clone()
        };
        if torrent.info.ssl_cert.is_none() {
            return Err(ordinary());
        }
        let certificate = match files {
            None => {
                let k = key.clone();
                self.db(move |db| db.set_certificate(&k, None)).await?;
                None
            }
            Some(mut files) => {
                if files.private_key.is_none() {
                    let k = key.clone();
                    let had = self.db(move |db| db.certificate(&k)).await?;
                    files.private_key = had.and_then(|f| f.private_key);
                }
                files.dh_params = files.dh_params.filter(|p| !p.trim().is_empty());
                let certificate = read(&files)?;
                let k = key.clone();
                self.db(move |db| db.set_certificate(&k, Some(&files)))
                    .await?;
                Some(certificate)
            }
        };
        let status = status(&torrent.info, certificate.as_ref()).expect("it is an SSL torrent");
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.certificate = certificate.clone().map(Box::new);
        }
        handle.set_certificate(key.engine(), certificate).await;
        tracing::info!(torrent = %key, problem = ?status.problem, "its certificate changed");
        self.refresh_one(key);
        Ok(status)
    }
}
