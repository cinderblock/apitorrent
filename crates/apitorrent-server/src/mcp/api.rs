//! Calling the API from inside the server, as someone who already signed in.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{HeaderValue, Method, header};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tower::ServiceExt as _;

use apitorrent_types::ApiError;

use crate::authn::RequestCtx;
use crate::space::SpacePrefix;

/// Whose request it is, on a request a tool makes. A Rust type that no network request can
/// carry; `authn::layer` takes the caller from it, and checks what they may do as ever.
#[derive(Debug, Clone)]
pub(crate) struct AsCaller(pub(crate) RequestCtx);

/// Every route below `/api/v1`.
#[derive(Clone)]
pub(super) struct Api(Router);

/// The API said no, or the tool did before asking it.
#[derive(Debug)]
pub(super) struct Refused {
    pub(super) code: String,
    pub(super) message: String,
}

impl Refused {
    pub(super) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }

    pub(super) fn arguments(message: impl Into<String>) -> Self {
        Self::new("invalid_arguments", message)
    }
}

/// The API, as one caller, in the space they are in.
pub(super) struct Caller {
    api: Api,
    pub(super) ctx: RequestCtx,
}

impl Api {
    pub(super) fn new(router: Router) -> Self {
        Self(router)
    }

    pub(super) fn caller(&self, ctx: RequestCtx) -> Caller {
        Caller {
            api: self.clone(),
            ctx,
        }
    }
}

impl Caller {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Bytes, Refused> {
        let broken = |e: &dyn std::fmt::Display| {
            tracing::error!(error = %e, path, "a tool's request failed");
            Refused::new("internal", "internal error")
        };
        let json = body.is_some();
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .body(body.map_or_else(Body::empty, Body::from))
            .map_err(|e| broken(&e))?;
        if json {
            req.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
        }
        if let Some(space) = &self.ctx.space {
            req.extensions_mut().insert(SpacePrefix(space.slug.clone()));
        }
        req.extensions_mut().insert(AsCaller(self.ctx.clone()));
        let resp = match self.api.0.clone().oneshot(req).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
        let status = resp.status();
        // It is this server's own answer, already in memory.
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .map_err(|e| broken(&e))?;
        if status.is_success() {
            return Ok(bytes);
        }
        Err(match serde_json::from_slice::<ApiError>(&bytes) {
            Ok(e) => Refused {
                code: e.code,
                message: e.message.to_string(),
            },
            // The framework's own, such as a body it can't read.
            Err(_) => Refused::new("invalid_request", String::from_utf8_lossy(&bytes)),
        })
    }

    pub(super) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Refused> {
        parse(path, &self.send(Method::GET, path, None).await?)
    }

    /// Send `body`, and read the answer.
    pub(super) async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, Refused> {
        let body = serde_json::to_vec(body).map_err(|e| Refused::arguments(e.to_string()))?;
        parse(path, &self.send(method, path, Some(body)).await?)
    }

    /// Send `body` where there is nothing to answer.
    pub(super) async fn tell(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<(), Refused> {
        let body = serde_json::to_vec(body).map_err(|e| Refused::arguments(e.to_string()))?;
        self.send(method, path, Some(body)).await.map(drop)
    }

    /// A request without a body or an answer.
    pub(super) async fn call(&self, method: Method, path: &str) -> Result<(), Refused> {
        self.send(method, path, None).await.map(drop)
    }
}

fn parse<T: DeserializeOwned>(path: &str, body: &[u8]) -> Result<T, Refused> {
    serde_json::from_slice(body).map_err(|e| {
        tracing::error!(error = %e, path, "a tool can't read the API's answer");
        Refused::new("internal", "internal error")
    })
}

/// `id` as a part of a path. Ids are letters and digits, so anything else is a mistake (or a
/// try to reach another route).
pub(super) fn segment(id: &str) -> Result<&str, Refused> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if !id.is_empty() && id.len() <= 128 && id.bytes().all(plain) {
        Ok(id)
    } else {
        Err(Refused::arguments(
            "that isn't an id: use the ones that list_torrents or search_torrents gave",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_stay_one_part_of_a_path() {
        assert!(segment("0123456789abcdef0123456789abcdef01234567").is_ok());
        let long = "a".repeat(129);
        for bad in ["", "..", "a/b", "a?b", "a%2fb", "a b", "ü", &long] {
            assert!(segment(bad).is_err(), "{bad}");
        }
    }
}
