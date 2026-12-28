//! The content of shared media over UDP ([`apitorrent_quic`]), for other apitorrent servers.
//!
//! It is off until the settings turn it on. A request there is the same as one for
//! `/media/shared/{id}/content`, and goes through the same router: the same token, the same
//! limits, and the same end when something is no longer shared. Nothing else can be asked for.

use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use apitorrent_core::Core;
use apitorrent_quic::{Answers, Ask, Listener, Reply};
use apitorrent_text::{Text, text};
use apitorrent_types::media::MediaUdpOffer;
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderValue, StatusCode, header};
use futures_util::TryStreamExt as _;
use tower::ServiceExt as _;

/// How long to wait before a port that couldn't be used is tried again.
const AGAIN: Duration = Duration::from_secs(10);
/// No id is longer.
const MOST_ID: usize = 200;

/// Send over UDP as the settings say, until this is dropped.
pub(crate) async fn serve(core: Core, app: Router, signs_in: bool) -> Infallible {
    let files = Files(app);
    let _off = Off(core.clone());
    let mut told = None;
    loop {
        let settings = core.settings().media.udp;
        let opened = match (settings.enabled, signs_in) {
            (false, _) => Ok(None),
            // It is on this machine only, and this would open it to others.
            (true, false) => Err(text!("sending over UDP needs sign-in to be on")),
            (true, true) => Listener::open(settings.port).map(Some),
        };
        let now = opened.as_ref().map_err(Text::clone).map(|l| {
            l.as_ref().map(|l| MediaUdpOffer {
                port: l.port(),
                key: l.key().to_hex(),
            })
        });
        match &now {
            Ok(Some(offer)) => tracing::info!(port = offer.port, "shared media is sent over UDP"),
            Err(problem) if told.as_ref() != Some(problem) => {
                tracing::warn!(%problem, "can't send over UDP; trying again");
            }
            _ => {}
        }
        told = now.as_ref().err().cloned();
        let failed = now.is_err();
        core.set_media_udp(now);
        let changed = async {
            loop {
                core.media_udp_changed().await;
                if core.settings().media.udp != settings {
                    return;
                }
            }
        };
        let runs = async {
            match opened {
                Ok(Some(listener)) => listener.run(files.clone()).await,
                _ if failed => tokio::time::sleep(AGAIN).await,
                _ => std::future::pending().await,
            }
        };
        tokio::select! {
            () = changed => {}
            () = runs => {}
        }
    }
}

/// Nothing is sent any more once this is dropped.
struct Off(Core);

impl Drop for Off {
    fn drop(&mut self) {
        self.0.set_media_udp(Ok(None));
    }
}

#[derive(Clone)]
struct Files(Router);

fn refused(status: StatusCode) -> Reply {
    Reply {
        status: status.as_u16(),
        headers: Vec::new(),
        body: Box::pin(futures_util::stream::empty()),
    }
}

/// The request over HTTP that is the same.
fn request(ask: &Ask, from: SocketAddr) -> Option<Request> {
    let id = &ask.id;
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    // Nothing that is another path.
    if id.is_empty() || id.len() > MOST_ID || !id.chars().all(fits) || id.contains("..") {
        return None;
    }
    let mut token = HeaderValue::from_str(&format!("Bearer {}", ask.token)).ok()?;
    token.set_sensitive(true);
    let mut req = Request::get(format!("/api/v1/media/shared/{id}/content"))
        .header(header::HOST, "localhost")
        .header(header::AUTHORIZATION, token);
    if let Some(range) = &ask.range {
        req = req.header(header::RANGE, range);
    }
    let mut req = req.body(Body::empty()).ok()?;
    req.extensions_mut().insert(ConnectInfo(from));
    Some(req)
}

impl Answers for Files {
    async fn answer(&self, ask: Ask, from: SocketAddr) -> Reply {
        let Some(req) = request(&ask, from) else {
            return refused(StatusCode::NOT_FOUND);
        };
        let answer = match self.0.clone().oneshot(req).await {
            Ok(answer) => answer,
            Err(never) => match never {},
        };
        let says = |name: header::HeaderName| {
            let value = answer.headers().get(&name)?.to_str().ok()?;
            Some((name.as_str().to_owned(), value.to_owned()))
        };
        let headers = [
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::CONTENT_TYPE,
            header::ETAG,
        ];
        Reply {
            status: answer.status().as_u16(),
            headers: headers.into_iter().filter_map(says).collect(),
            body: Box::pin(
                answer
                    .into_body()
                    .into_data_stream()
                    .map_err(io::Error::other),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shared_files_can_be_asked_for() {
        let from: SocketAddr = "192.0.2.7:4000".parse().unwrap();
        let path = |id: &str| {
            let ask = Ask {
                id: id.into(),
                range: Some("bytes=5-9".into()),
                token: "secret".into(),
            };
            request(&ask, from).map(|r| r.uri().to_string())
        };
        let right = Some("/api/v1/media/shared/0a-b_c.f7/content".to_owned());
        assert_eq!(path("0a-b_c.f7"), right);
        for bad in [
            "",
            "..",
            "a/b",
            "a%2Fb",
            "a?b",
            "a#b",
            "é",
            &"a".repeat(201),
        ] {
            assert_eq!(path(bad), None, "{bad}");
        }
    }
}
