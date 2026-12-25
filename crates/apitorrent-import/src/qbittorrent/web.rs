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

use apitorrent_text::{Text, text};
use std::fmt;
use std::path::PathBuf;

use apitorrent_types::ClientLogin;
use hyper::header::{AUTHORIZATION, COOKIE, HeaderMap, HeaderValue, SET_COOKIE};
use hyper::{Method, StatusCode};
use serde::Deserialize;
use tokio::time::Instant;
use url::Url;

use super::Install;
use crate::http::{Ask, Http};
use crate::ini::Ini;
use crate::line::Line;
use crate::pin::PinnedCert;
use crate::remote::{self, AskError, Listed, Remote};
use crate::system::Invocation;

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
    Some(Listens {
        https: flag("HTTPS/Enabled") == Some(true),
        host: remote::host_for(&text("Address").unwrap_or_default()),
        port,
        certificate: text("HTTPS/CertificatePath").map(PathBuf::from),
        api_key: text("APIKey"),
    })
}

/// One torrent as qBittorrent lists it.
#[derive(Debug, Deserialize)]
struct Info {
    #[serde(rename = "hash")]
    id: String,
    #[serde(default)]
    name: String,
    /// `stoppedUP`, `downloading`, …
    #[serde(default)]
    state: String,
}

/// Whether a torrent in this state moves no data: stopped (`paused…` before 5.0), or
/// failed, which qBittorrent doesn't start again by itself.
fn is_stopped(state: &str) -> bool {
    ["stopped", "paused"].iter().any(|s| state.starts_with(s))
        || matches!(state, "error" | "missingFiles")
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

/// How to reach one qBittorrent, and get in.
pub struct Way {
    /// `http://127.0.0.1:8080/`, or with the path a proxy put it under.
    base: Url,
    /// The user gave that address.
    given: bool,
    pin: Option<PinnedCert>,
    api_key: Option<String>,
    login: Option<ClientLogin>,
}

impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Way")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl Way {
    /// To the qBittorrent of `install`, or the one at the login's address.
    pub(super) fn find(
        install: Option<&Install>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Self, AskError> {
        let credentials = remote::credentials(login).cloned();
        if let Some(u) = remote::given_address(login) {
            return Ok(Self {
                base: remote::parse_base(u)?,
                given: true,
                pin: None,
                // Its key is for the one its settings describe, not for whatever is there.
                api_key: None,
                login: credentials,
            });
        }
        let install =
            install.ok_or_else(|| AskError::Other(text!("its settings weren't found")))?;
        let ini = install
            .settings()
            .map_err(|e| AskError::Other(text!("its settings can't be read"; e)))?;
        let l = listens(&ini, run).ok_or(AskError::Off)?;
        let scheme = if l.https { "https" } else { "http" };
        let pin = match (l.https, &l.certificate) {
            (true, Some(path)) => Some(
                PinnedCert::from_pem_file(&install.files, path)
                    .map_err(|e| AskError::Other(Text::from(e)))?,
            ),
            _ => None,
        };
        Ok(Self {
            base: remote::parse_base(&format!("{scheme}://{}:{}", l.host, l.port))?,
            given: false,
            pin,
            api_key: l.api_key,
            login: credentials,
        })
    }
}

/// A connection to one qBittorrent, let in.
pub struct Web {
    http: Http,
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
    /// Reach it, and get in.
    pub async fn connect(line: &Line, way: Way) -> Result<Self, AskError> {
        let base = way.base;
        let address = base.as_str().trim_end_matches('/');
        let mut web = Self {
            http: Http::new(line, &base, address, way.given, way.pin.as_ref())?,
            base,
            headers: HeaderMap::new(),
            session: false,
        };
        if let Some(key) = way.api_key {
            let mut v = HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| AskError::Other(text!("its API key can't be used")))?;
            v.set_sensitive(true);
            web.headers.insert(AUTHORIZATION, v);
            if web.let_in().await? {
                return Ok(web);
            }
            web.headers.clear();
        }
        if let Some(l) = &way.login {
            web.log_in(l).await?;
            return Ok(web);
        }
        if web.let_in().await? {
            Ok(web)
        } else {
            Err(AskError::NeedsLogin)
        }
    }

    /// Whether it answers us as we are, and is a qBittorrent.
    async fn let_in(&self) -> Result<bool, AskError> {
        let (status, body, _) = self.send(Method::GET, "app/version", &[]).await?;
        match status {
            StatusCode::OK if is_version(&body) => Ok(true),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Ok(false),
            StatusCode::OK => {
                Err(self.unexpected(&text!("what answers isn't qBittorrent's Web API")))
            }
            s => Err(self.unexpected(&text!("it answered HTTP {status}", status = s.to_string()))),
        }
    }

    async fn log_in(&mut self, l: &ClientLogin) -> Result<(), AskError> {
        let form = [
            ("username", l.username.as_str()),
            ("password", l.password.as_str()),
        ];
        let (status, body, headers) = self.send(Method::POST, "auth/login", &form).await?;
        match status {
            // Older versions say no with a 200 too.
            s if s.is_success() && !body.starts_with(b"Fails") => {}
            StatusCode::FORBIDDEN => return Err(AskError::Banned),
            s if s.is_success() || s == StatusCode::UNAUTHORIZED => return Err(AskError::Refused),
            s => {
                return Err(
                    self.unexpected(&text!("it answered HTTP {status}", status = s.to_string()))
                );
            }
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
                .map_err(|_| self.unexpected(&text!("its session cookie can't be used")))?;
            v.set_sensitive(true);
            self.headers.insert(COOKIE, v);
            self.session = true;
        }
        if self.let_in().await? {
            Ok(())
        } else {
            Err(self.unexpected(&text!("it took the login and still lets nothing through")))
        }
    }

    fn parse<'a, T: Deserialize<'a>>(&self, body: &'a [u8]) -> Result<T, AskError> {
        serde_json::from_slice(body)
            .map_err(|e| self.unexpected(&text!("its answer can't be read"; e)))
    }

    fn unexpected(&self, what: &Text) -> AskError {
        AskError::Other(text!(
            "at {address}, {what}",
            address = self.address(),
            what
        ))
    }

    /// A request that must succeed.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<Vec<u8>, AskError> {
        let (status, body, _) = self.send(method, path, form).await?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(self.unexpected(&text!(
                "it answered HTTP {status}",
                status = status.to_string()
            )))
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<(StatusCode, Vec<u8>, HeaderMap), AskError> {
        let mut url = self
            .base
            .join(&format!("api/v2/{path}"))
            .map_err(|e| AskError::Other(Text::raw(e)))?;
        let fields = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let body = if method == Method::GET {
            if !form.is_empty() {
                url.set_query(Some(&fields));
            }
            None
        } else {
            Some(("application/x-www-form-urlencoded", fields))
        };
        let ask = Ask {
            method,
            url: &url,
            headers: self.headers.clone(),
            body,
        };
        let answer = self.http.send(ask).await?;
        Ok((answer.status, answer.body, answer.headers))
    }
}

impl Remote for Web {
    fn address(&self) -> String {
        self.base.as_str().trim_end_matches('/').to_owned()
    }

    async fn torrents(&self, ids: &[String]) -> Result<Vec<Listed>, AskError> {
        let mut out = Vec::new();
        for some in ids.chunks(AT_ONCE) {
            let hashes = some.join("|");
            let body = self
                .ask(Method::GET, "torrents/info", &[("hashes", &hashes)])
                .await?;
            let listed: Vec<Info> = self.parse(&body)?;
            out.extend(
                listed
                    .into_iter()
                    .map(|t| Listed {
                        id: t.id.to_ascii_lowercase(),
                        stopped: is_stopped(&t.state),
                        name: t.name,
                        state: t.state,
                    })
                    .filter(|t| some.contains(&t.id)),
            );
        }
        Ok(out)
    }

    async fn stop(&self, ids: &[String]) -> Result<(), AskError> {
        for some in ids.chunks(AT_ONCE) {
            let hashes = some.join("|");
            let form = [("hashes", hashes.as_str())];
            let (status, _, _) = self.send(Method::POST, "torrents/stop", &form).await?;
            if status == StatusCode::NOT_FOUND {
                // Before 5.0.
                self.ask(Method::POST, "torrents/pause", &form).await?;
            } else if !status.is_success() {
                return Err(self.unexpected(&text!(
                    "it answered HTTP {status}",
                    status = status.to_string()
                )));
            }
        }
        Ok(())
    }

    async fn announcing(&self, ids: &[String], until: Instant) -> Result<Vec<String>, AskError> {
        let mut still = Vec::new();
        for id in ids {
            if Instant::now() >= until {
                still.push(id.clone());
                continue;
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
                still.push(id.clone());
            }
        }
        Ok(still)
    }

    async fn close(self) {
        if self.session
            && let Err(e) = self.send(Method::POST, "auth/logout", &[]).await
        {
            tracing::debug!(error = %e, "couldn't end the session in qBittorrent");
        }
    }
}

/// `v5.1.2`, `v4.6.7`.
fn is_version(body: &[u8]) -> bool {
    matches!(body, [b'v', d, ..] if d.is_ascii_digit())
}
