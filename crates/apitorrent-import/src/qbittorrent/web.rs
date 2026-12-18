//! qBittorrent's Web API, as far as taking torrents over needs it: stop some, and see that
//! they have stopped.
//!
//! Where it listens comes from its settings (or its command line), or from the login the
//! user gave. Getting in, in this order:
//!
//! - its API key, which versions from 5.2 keep in their settings;
//! - the login the user gave, tried once: qBittorrent bans an address after a few refused
//!   logins, so a refusal is final;
//! - neither, which works when it lets this machine in without one.
//!
//! Over HTTPS its certificate is pinned to the file its settings name (see
//! [`crate::pin`]); at an address the user gave it is verified like any other.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use apitorrent_types::ClientLogin;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, SET_COOKIE};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use tokio::time::Instant;
use url::Url;

use super::Install;
use crate::ini::Ini;
use crate::pin::PinnedCert;
use crate::system::Invocation;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// One answer: a list of thousands of torrents takes it a while.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(500);
/// Ids in one request.
const AT_ONCE: usize = 200;

/// Where qBittorrent's Web UI listens, from its settings.
#[derive(Clone, PartialEq, Eq)]
pub struct Listens {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// The certificate it presents.
    pub certificate: Option<PathBuf>,
    pub api_key: Option<String>,
}

impl fmt::Debug for Listens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Listens")
            .field("https", &self.https)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("api_key", &self.api_key.is_some())
            .finish_non_exhaustive()
    }
}

/// Where the Web UI listens by the settings, and the process's command line when there is
/// one. `None` when it is off.
#[must_use]
pub fn listens(ini: &Ini, run: Option<&Invocation>) -> Option<Listens> {
    // `WebUI/…`; before 5.2, `Preferences/WebUI/…`.
    let keys = |name: &str| [format!("WebUI/{name}"), format!("Preferences/WebUI/{name}")];
    let text = |name: &str| keys(name).iter().find_map(|k| ini.filled(k));
    let flag = |name: &str| keys(name).iter().find_map(|k| ini.flag(k));
    let headless = run.is_some_and(|r| {
        r.program
            .file_name()
            .is_some_and(|n| n.to_string_lossy().contains("nox"))
    });
    // On unless turned off in the headless program, off unless turned on in the other.
    if !flag("Enabled").unwrap_or(headless) {
        return None;
    }
    let port = run
        .and_then(|r| {
            r.option(None, "--webui-port")
                .or_else(|| r.var("QBT_WEBUI_PORT"))
        })
        .map(str::to_owned)
        .or_else(|| text("Port"))
        .and_then(|p| p.trim().parse().ok())
        .unwrap_or(8080);
    let address = text("Address").unwrap_or_default();
    let address = address.trim().trim_matches(['[', ']']);
    Some(Listens {
        https: flag("HTTPS/Enabled") == Some(true),
        host: match address {
            "" | "*" | "0.0.0.0" => "127.0.0.1".to_owned(),
            "::" => "[::1]".to_owned(),
            a if a.contains(':') => format!("[{a}]"),
            a => a.to_owned(),
        },
        port,
        certificate: text("HTTPS/CertificatePath").map(PathBuf::from),
        api_key: text("APIKey"),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("its Web UI is off")]
    Off,
    #[error("nothing answers at {0}")]
    NoAnswer(String),
    #[error("it asks for its Web UI login")]
    NeedsLogin,
    #[error("it refused that login")]
    Refused,
    #[error("it has banned this address for a while, after too many refused logins")]
    Banned,
    #[error("{0}")]
    Other(String),
}

impl WebError {
    /// Whether the user's login is what is missing or wrong.
    #[must_use]
    pub fn about_login(&self) -> bool {
        matches!(self, Self::NeedsLogin | Self::Refused)
    }
}

/// One torrent as qBittorrent lists it.
#[derive(Debug, Clone, Deserialize)]
pub struct Listed {
    #[serde(rename = "hash")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// `stoppedUP`, `downloading`, …
    #[serde(default)]
    pub state: String,
}

impl Listed {
    /// Whether it moves no data: stopped (`paused…` before 5.0), or failed, which
    /// qBittorrent doesn't start again by itself.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        ["stopped", "paused"]
            .iter()
            .any(|s| self.state.starts_with(s))
            || matches!(self.state.as_str(), "error" | "missingFiles")
    }
}

#[derive(Debug, Deserialize)]
struct Tracker {
    #[serde(default)]
    status: i64,
    #[serde(default)]
    updating: bool,
    #[serde(default)]
    endpoints: Vec<Endpoint>,
}

#[derive(Debug, Deserialize)]
struct Endpoint {
    #[serde(default)]
    updating: bool,
}

impl Tracker {
    fn announcing(&self) -> bool {
        // Before 5.2 a status of 3 meant it.
        self.status == 3 || self.updating || self.endpoints.iter().any(|e| e.updating)
    }
}

/// A connection to one qBittorrent, let in.
pub struct Web {
    http: reqwest::Client,
    /// `http://127.0.0.1:8080/`, or with the path a proxy put it under.
    base: Url,
    headers: HeaderMap,
    /// It gave us a session, to end when done.
    session: bool,
}

impl fmt::Debug for Web {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Web")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl Web {
    /// Reach the qBittorrent of `install`, or the one at the login's address, and get in.
    pub async fn connect(
        install: Option<&Install>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Self, WebError> {
        let given = login
            .and_then(|l| l.url.as_deref())
            .map(str::trim)
            .filter(|u| !u.is_empty());
        let (base, pin, key) = if let Some(u) = given {
            // Its key is for the one its settings describe, not for whatever is there.
            (parse_base(u)?, None, None)
        } else {
            let install =
                install.ok_or_else(|| WebError::Other("its settings weren't found".to_owned()))?;
            let ini = install
                .settings()
                .map_err(|e| WebError::Other(format!("its settings can't be read: {e}")))?;
            let l = listens(&ini, run).ok_or(WebError::Off)?;
            let scheme = if l.https { "https" } else { "http" };
            let base = parse_base(&format!("{scheme}://{}:{}", l.host, l.port))?;
            let pin = match (l.https, &l.certificate) {
                (true, Some(path)) => Some(
                    PinnedCert::from_pem_file(path).map_err(|e| WebError::Other(e.to_string()))?,
                ),
                _ => None,
            };
            (base, pin, l.api_key)
        };
        let mut web = Self {
            http: client(pin.as_ref())?,
            base,
            headers: HeaderMap::new(),
            session: false,
        };
        if let Some(key) = key {
            let mut v = HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| WebError::Other("its API key can't be used".to_owned()))?;
            v.set_sensitive(true);
            web.headers.insert(AUTHORIZATION, v);
            if web.let_in().await? {
                return Ok(web);
            }
            web.headers.clear();
        }
        if let Some(l) = login.filter(|l| !l.username.is_empty() || !l.password.is_empty()) {
            web.log_in(l).await?;
            return Ok(web);
        }
        if web.let_in().await? {
            Ok(web)
        } else {
            Err(WebError::NeedsLogin)
        }
    }

    /// Whether it answers us as we are, and is a qBittorrent.
    async fn let_in(&self) -> Result<bool, WebError> {
        let (status, body, _) = self.send(Method::GET, "app/version", &[]).await?;
        match status {
            StatusCode::OK if is_version(&body) => Ok(true),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Ok(false),
            StatusCode::OK => Err(self.unexpected("what answers isn't qBittorrent's Web API")),
            s => Err(self.unexpected(&format!("it answered {s}"))),
        }
    }

    async fn log_in(&mut self, l: &ClientLogin) -> Result<(), WebError> {
        let form = [
            ("username", l.username.as_str()),
            ("password", l.password.as_str()),
        ];
        let (status, body, headers) = self.send(Method::POST, "auth/login", &form).await?;
        match status {
            // Older versions say no with a 200 too.
            s if s.is_success() && !body.starts_with(b"Fails") => {}
            StatusCode::FORBIDDEN => return Err(WebError::Banned),
            s if s.is_success() || s == StatusCode::UNAUTHORIZED => return Err(WebError::Refused),
            s => return Err(self.unexpected(&format!("it answered {s}"))),
        }
        let cookies: Vec<&str> = headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|c| c.to_str().ok())
            .filter_map(|c| c.split(';').next())
            .map(str::trim)
            .collect();
        if !cookies.is_empty() {
            let mut v = HeaderValue::from_str(&cookies.join("; "))
                .map_err(|_| self.unexpected("its session cookie can't be used"))?;
            v.set_sensitive(true);
            self.headers.insert(COOKIE, v);
            self.session = true;
        }
        if self.let_in().await? {
            Ok(())
        } else {
            Err(self.unexpected("it took the login and still lets nothing through"))
        }
    }

    /// Where it is, for messages.
    #[must_use]
    pub fn address(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    /// These torrents, as it lists them; ones it doesn't have are left out.
    pub async fn torrents(&self, ids: &[String]) -> Result<Vec<Listed>, WebError> {
        let mut out = Vec::new();
        for some in ids.chunks(AT_ONCE) {
            let hashes = some.join("|");
            let body = self
                .ask(Method::GET, "torrents/info", &[("hashes", &hashes)])
                .await?;
            let listed: Vec<Listed> = self.parse(&body)?;
            out.extend(
                listed
                    .into_iter()
                    .map(|t| Listed {
                        id: t.id.to_ascii_lowercase(),
                        ..t
                    })
                    .filter(|t| some.contains(&t.id)),
            );
        }
        Ok(out)
    }

    /// Stop these torrents.
    pub async fn stop(&self, ids: &[String]) -> Result<(), WebError> {
        for some in ids.chunks(AT_ONCE) {
            let hashes = some.join("|");
            let form = [("hashes", hashes.as_str())];
            let (status, _, _) = self.send(Method::POST, "torrents/stop", &form).await?;
            if status == StatusCode::NOT_FOUND {
                // Before 5.0.
                self.ask(Method::POST, "torrents/pause", &form).await?;
            } else if !status.is_success() {
                return Err(self.unexpected(&format!("it answered {status}")));
            }
        }
        Ok(())
    }

    /// Wait until these have stopped, by its own account. Returns those that haven't in
    /// time.
    pub async fn wait_until_stopped(
        &self,
        ids: &[String],
        limit: Duration,
    ) -> Result<Vec<Listed>, WebError> {
        let until = Instant::now() + limit;
        loop {
            let mut running = self.torrents(ids).await?;
            running.retain(|t| !t.is_stopped());
            if running.is_empty() || Instant::now() >= until {
                return Ok(running);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Wait until no tracker of these is being told anything: first `settle`, for the
    /// announces to start, then up to `limit` in all. Returns how many still are.
    pub async fn wait_until_announced(
        &self,
        ids: &[String],
        settle: Duration,
        limit: Duration,
    ) -> Result<usize, WebError> {
        let until = Instant::now() + limit;
        tokio::time::sleep(settle).await;
        let mut left: Vec<&String> = ids.iter().collect();
        loop {
            let mut still = Vec::new();
            for (i, id) in left.iter().enumerate() {
                if Instant::now() >= until {
                    return Ok(still.len() + left.len() - i);
                }
                let (status, body, _) = self
                    .send(Method::GET, "torrents/trackers", &[("hash", id)])
                    .await?;
                // Removed meanwhile.
                if status == StatusCode::NOT_FOUND {
                    continue;
                }
                let trackers: Vec<Tracker> = self.parse(&body)?;
                if trackers.iter().any(Tracker::announcing) {
                    still.push(*id);
                }
            }
            if still.is_empty() {
                return Ok(0);
            }
            left = still;
            tokio::time::sleep(POLL).await;
        }
    }

    /// End the session the login started.
    pub async fn close(self) {
        if self.session
            && let Err(e) = self.send(Method::POST, "auth/logout", &[]).await
        {
            tracing::debug!(error = %e, "couldn't end the session in qBittorrent");
        }
    }

    fn parse<'a, T: Deserialize<'a>>(&self, body: &'a [u8]) -> Result<T, WebError> {
        serde_json::from_slice(body)
            .map_err(|e| self.unexpected(&format!("its answer can't be read: {e}")))
    }

    fn unexpected(&self, what: &str) -> WebError {
        WebError::Other(format!("at {}, {what}", self.address()))
    }

    /// A request that must succeed.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<Vec<u8>, WebError> {
        let (status, body, _) = self.send(method, path, form).await?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(self.unexpected(&format!("it answered {status}")))
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<(StatusCode, Vec<u8>, HeaderMap), WebError> {
        let mut url = self
            .base
            .join(&format!("api/v2/{path}"))
            .map_err(|e| WebError::Other(e.to_string()))?;
        let fields = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let mut request = if method == Method::GET {
            if !form.is_empty() {
                url.set_query(Some(&fields));
            }
            self.http.get(url)
        } else {
            self.http
                .request(method, url)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(fields)
        };
        request = request.headers(self.headers.clone());
        let failed = |e: reqwest::Error| {
            if e.is_connect() && refused(&e) {
                WebError::NoAnswer(self.address().to_owned())
            } else {
                // The address it names can carry ids, which are no use to the reader.
                WebError::Other(format!(
                    "at {}: {}",
                    self.address(),
                    chain(&e.without_url())
                ))
            }
        };
        let response = request.send().await.map_err(failed)?;
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.bytes().await.map_err(failed)?;
        Ok((status, body.to_vec(), headers))
    }
}

/// `v5.1.2`, `v4.6.7`.
fn is_version(body: &[u8]) -> bool {
    matches!(body, [b'v', d, ..] if d.is_ascii_digit())
}

fn parse_base(address: &str) -> Result<Url, WebError> {
    let wrong = |why: &str| WebError::Other(format!("{address} isn't a Web UI address: {why}"));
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
        return Err(WebError::Other(
            "give the username and password in their own fields, not in the address".to_owned(),
        ));
    }
    url.set_query(None);
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

fn client(pin: Option<&PinnedCert>) -> Result<reqwest::Client, WebError> {
    use rustls_platform_verifier::BuilderVerifierExt as _;
    let other = |e: &dyn fmt::Display| WebError::Other(format!("setting up the connection: {e}"));
    let tls = match pin {
        Some(pin) => crate::pin::client_config(pin),
        None => rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| other(&e))?
        .with_platform_verifier()
        .map_err(|e| other(&e))?
        .with_no_client_auth(),
    };
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(ANSWER_TIMEOUT)
        .build()
        .map_err(|e| other(&e))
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
