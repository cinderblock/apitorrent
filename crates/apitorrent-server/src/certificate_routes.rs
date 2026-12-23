//! The certificate a user shows the peers of an SSL torrent. Whoever may change a torrent may
//! give one. Its private key goes in, and never comes out again.

use axum::Json;
use axum::extract::{Path, State};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_types::ssl::{CertificateFiles, SslStatus, StoredCertificate};

use crate::AppState;
use crate::routes::ApiResult;
use crate::space::Here;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default().routes(routes!(get, set, remove))
}

/// An SSL torrent's certificate, as it was given.
///
/// Its private key is stored, but never given back. What the certificate says, and whether it
/// lets the torrent connect, is in the torrent's details (`ssl`).
#[utoipa::path(
    get,
    path = "/torrents/{id}/certificate",
    operation_id = "getCertificate",
    tag = "Torrents",
    responses((status = 200, body = StoredCertificate))
)]
async fn get(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<Json<StoredCertificate>> {
    Ok(Json(s.core.certificate(&here.key(id)).await?))
}

/// Give an SSL torrent the certificate its peers see.
///
/// One that can't be read is refused, and so is a private key that isn't the certificate's. One
/// that doesn't let the torrent connect, because it has expired, say, is kept, and the answer
/// says what is wrong. The torrent starts by itself once nothing is.
///
/// Without a private key, the stored one is kept, so a renewed certificate for the same key can be
/// given alone.
#[utoipa::path(
    put,
    path = "/torrents/{id}/certificate",
    operation_id = "setCertificate",
    tag = "Torrents",
    responses((status = 200, body = SslStatus))
)]
async fn set(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(files): Json<CertificateFiles>,
) -> ApiResult<Json<SslStatus>> {
    let status = s.core.set_certificate(&here.key(id), Some(files)).await?;
    Ok(Json(status))
}

/// Forget an SSL torrent's certificate and its private key. The torrent stops.
#[utoipa::path(
    delete,
    path = "/torrents/{id}/certificate",
    operation_id = "removeCertificate",
    tag = "Torrents",
    responses((status = 200, body = SslStatus))
)]
async fn remove(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<Json<SslStatus>> {
    Ok(Json(s.core.set_certificate(&here.key(id), None).await?))
}
