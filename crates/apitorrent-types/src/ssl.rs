//! SSL torrents: the publisher put a certificate in the `.torrent`, and only peers with a
//! certificate that it signed for the torrent take part.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The certificate the publisher gave the user, for the torrent's peers to see: `PUT
/// /api/v1/torrents/{id}/certificate`, and in [`crate::AddTorrentRequest`]. Everything is PEM.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CertificateFiles {
    /// The certificate, and after it the ones between it and the publisher's, if any.
    pub certificate: String,
    /// Its private key, without a passphrase. The server never gives it back. Null keeps the one
    /// it has, which must be this certificate's too.
    #[serde(default)]
    pub private_key: Option<String>,
    /// Diffie-Hellman parameters. Not needed: connections here agree on their keys with elliptic
    /// curves. They are kept for clients that ask for them back.
    #[serde(default)]
    pub dh_params: Option<String>,
}

impl std::fmt::Debug for CertificateFiles {
    /// Never the key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CertificateFiles").finish_non_exhaustive()
    }
}

/// `GET /api/v1/torrents/{id}/certificate`: what is stored, as PEM. All null without one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StoredCertificate {
    pub certificate: Option<String>,
    pub dh_params: Option<String>,
}

/// What an SSL torrent's certificates say, and whether they let it connect to its peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SslStatus {
    /// When the publisher's certificate in the `.torrent` expires (Unix milliseconds), and the
    /// torrent with it. Null if it can't be read.
    #[ts(type = "number | null")]
    pub publisher_valid_until: Option<i64>,
    /// The user's certificate, if there is one.
    pub certificate: Option<CertificateFacts>,
    /// Why it can't connect to anyone now. Null when it can.
    pub problem: Option<CertificateProblem>,
}

/// What a certificate says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CertificateFacts {
    /// The names of the torrents it is for; `*` stands for every torrent of the publisher.
    pub names: Vec<String>,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub valid_from: i64,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub valid_until: i64,
}

/// Why an SSL torrent can't connect to its peers. It waits, and goes on by itself once it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CertificateProblem {
    /// The user hasn't given one.
    Missing,
    /// The publisher's own, in the `.torrent`, can't be read.
    BadPublisher,
    /// The publisher's own has expired.
    PublisherExpired,
    NotYetValid,
    Expired,
    /// Someone else than this torrent's publisher signed it.
    OtherPublisher,
    /// It is for a torrent of another name.
    OtherTorrent,
    /// It isn't for both connecting and being connected to.
    WrongUse,
    /// It can't be used for another reason, such as a signature of an unsupported kind.
    Unusable,
}
