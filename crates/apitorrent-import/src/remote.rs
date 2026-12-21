//! Asking a running client to stop torrents, through its own remote control: what every
//! client that can be asked has in common, for the take-over in `apitorrent-core` to use
//! without knowing which client it is.
//!
//! [`Installation`] is a client's folder, and [`Remote`] a connection to the client that
//! runs with it.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use apitorrent_types::{ClientKind, ClientLogin};
use tokio::time::Instant;
use url::Url;

use crate::pin::PinnedCert;
use crate::system::{Invocation, Places, Running};

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// One answer: a list of thousands of torrents takes a client a while.
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// One installation of a client that can be asked to stop torrents while it runs.
pub trait Installation: Clone + Send + Sync + 'static {
    type Remote: Remote;

    const KIND: ClientKind;

    /// What the client calls its remote control (`Web UI`).
    const REMOTE: &'static str;

    /// Whether its files say soon enough that the user stopped a torrent there, so they can
    /// be told to.
    const SAVES_STOPS: bool = true;

    /// Where to look for it on this machine.
    fn places() -> Places;

    /// The installation on that machine that `dir` belongs to, if there is one.
    fn locate(places: &Places, dir: &Path) -> Option<Self>;

    /// Whether the client runs with this installation, or with `dir` when there is no
    /// telling what is in it.
    fn running(places: &Places, install: Option<&Self>, dir: &Path) -> Running;

    /// Whether its torrents' files were found, so one that isn't there is one it doesn't
    /// have.
    fn has_torrents(&self) -> bool;

    /// Whether its files have each of these torrents, and have it stopped. Ids it doesn't
    /// have aren't in the answer.
    ///
    /// # Errors
    ///
    /// Its files can't be read.
    fn saved_states(&self, ids: &[String]) -> Result<HashMap<String, bool>, String>;

    /// Reach the client of `install`, or the one at the login's address, and get in. `run`
    /// is its process, when one was found.
    fn connect(
        install: Option<&Self>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> impl Future<Output = Result<Self::Remote, AskError>> + Send;
}

/// A connection to one running client, let in.
pub trait Remote: Send + Sync + Sized {
    /// Where it is, for messages.
    fn address(&self) -> String;

    /// These torrents, as it lists them; ones it doesn't have are left out.
    fn torrents(
        &self,
        ids: &[String],
    ) -> impl Future<Output = Result<Vec<Listed>, AskError>> + Send;

    /// Ask it to stop these torrents.
    fn stop(&self, ids: &[String]) -> impl Future<Output = Result<(), AskError>> + Send;

    /// Which of these are telling a tracker something right now. Those it has no time to
    /// ask about before `until` count.
    fn announcing(
        &self,
        ids: &[String],
        until: Instant,
    ) -> impl Future<Output = Result<Vec<String>, AskError>> + Send;

    /// Done with it: end the session a login started.
    fn close(self) -> impl Future<Output = ()> + Send;
}

/// One torrent as a client lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: String,
    /// The client's own word for what it is doing.
    pub state: String,
    /// It moves no data, and won't by itself.
    pub stopped: bool,
}

/// Why a client couldn't be asked. The text goes after the client's name and a colon, or in
/// brackets.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    #[error("its remote control is off")]
    Off,
    #[error("its remote control isn't installed")]
    NotInstalled,
    #[error("nothing answers at {0}")]
    NoAnswer(String),
    #[error("it asks for a login")]
    NeedsLogin,
    #[error("it refused that login")]
    Refused,
    #[error("it has banned this address for a while, after too many refused logins")]
    Banned,
    #[error("{0}")]
    Other(String),
}

/// The address the user gave with a login, if they gave one.
pub(crate) fn given_address(login: Option<&ClientLogin>) -> Option<&str> {
    login
        .and_then(|l| l.url.as_deref())
        .map(str::trim)
        .filter(|u| !u.is_empty())
}

/// The login itself, if there is one.
pub(crate) fn credentials(login: Option<&ClientLogin>) -> Option<&ClientLogin> {
    login.filter(|l| !l.username.is_empty() || !l.password.is_empty())
}

/// The host to reach something at from this machine that listens on `address`, as it goes
/// in a URL: loopback for a wildcard, else the address itself.
#[must_use]
pub fn host_for(address: &str) -> String {
    match address.trim().trim_matches(['[', ']']) {
        "" | "*" | "0.0.0.0" => "127.0.0.1".to_owned(),
        "::" => "[::1]".to_owned(),
        a if a.contains(':') => format!("[{a}]"),
        a => a.to_owned(),
    }
}

/// An address as a base to put paths on: always with a last `/`.
pub(crate) fn parse_base(address: &str) -> Result<Url, AskError> {
    let mut url = parse_url(address)?;
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// An address as it was typed, with `http://` when it has no scheme.
pub(crate) fn parse_url(address: &str) -> Result<Url, AskError> {
    let wrong = |why: &str| AskError::Other(format!("{address} can't be used: {why}"));
    let with_scheme = if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    let mut url = Url::parse(&with_scheme).map_err(|e| wrong(&e.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(wrong("it needs http:// or https:// and a host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AskError::Other(
            "give the username and password in their own fields, not in the address".to_owned(),
        ));
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// How to talk to the client at `base`: straight to it, without following it elsewhere.
/// Over HTTPS only `pin` is accepted, or without one, what this machine trusts.
pub(crate) fn http_client(
    base: &Url,
    pin: Option<&PinnedCert>,
) -> Result<reqwest::ClientBuilder, AskError> {
    use rustls_platform_verifier::BuilderVerifierExt as _;
    let tls = if let Some(pin) = pin {
        crate::pin::client_config(pin)
    } else {
        let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| setup(&e))?;
        if base.scheme() == "https" {
            tls.with_platform_verifier().map_err(|e| setup(&e))?
        } else {
            // A machine with no certificates of its own (a small container) can't make the
            // other, and nothing here needs one: this trusts nobody.
            tls.with_root_certificates(rustls::RootCertStore::empty())
        }
        .with_no_client_auth()
    };
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(ANSWER_TIMEOUT))
}

pub(crate) fn setup(e: &dyn fmt::Display) -> AskError {
    AskError::Other(format!("setting up the connection: {e}"))
}

/// Why a request to `address` got no answer.
pub(crate) fn request_failed(address: &str, e: reqwest::Error) -> AskError {
    if e.is_connect() && refused(&e) {
        AskError::NoAnswer(address.to_owned())
    } else {
        // The URL it names can carry ids, which are no use to the reader.
        AskError::Other(format!("at {address}: {}", chain(&e.without_url())))
    }
}

/// Whether nothing listens there, as opposed to something that doesn't answer.
fn refused(e: &(dyn std::error::Error + 'static)) -> bool {
    std::iter::successors(Some(e), |e| e.source()).any(|e| {
        e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
    })
}

/// An error with what caused it.
fn chain(e: &dyn std::error::Error) -> String {
    use std::fmt::Write as _;
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let _ = write!(out, ": {s}");
        source = s.source();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_reached_from_here() {
        for (listens, host) in [
            ("", "127.0.0.1"),
            ("*", "127.0.0.1"),
            ("0.0.0.0", "127.0.0.1"),
            ("::", "[::1]"),
            ("[fd00::2]", "[fd00::2]"),
            ("192.0.2.7", "192.0.2.7"),
        ] {
            assert_eq!(host_for(listens), host);
        }
    }

    #[test]
    fn a_typed_address_becomes_a_base() {
        let base = |a: &str| parse_base(a).map(String::from).map_err(|e| e.to_string());
        assert_eq!(base("nas:8080").unwrap(), "http://nas:8080/");
        assert_eq!(
            base("https://nas/torrents?x#y").unwrap(),
            "https://nas/torrents/"
        );
        assert!(base("ftp://nas").is_err());
        let e = base("http://me:s3cret@nas").unwrap_err();
        assert!(!e.contains("s3cret"), "{e}");
    }
}
