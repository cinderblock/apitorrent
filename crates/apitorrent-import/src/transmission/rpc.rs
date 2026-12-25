//! Transmission's RPC, as far as taking torrents over needs it: stop some, and see that
//! they have stopped. The plugin that BiglyBT and Vuze are controlled through speaks it too,
//! the older protocol, and says more precisely what a torrent is doing.
//!
//! Where it listens comes from its settings (or its command line), or from the login the
//! user gave. It asks for a login or it doesn't; a login is tried once.
//!
//! From 4.1 on it speaks JSON-RPC 2.0; before, a protocol of its own with other names for
//! the same things. Its first answer says which: a 409 with the session id that requests
//! must carry, and from 4.1 on the version of the protocol.

use apitorrent_text::{Text, text};
use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;

use apitorrent_types::{ClientKind, ClientLogin};
use hyper::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::Instant;
use url::Url;

use super::discover::{Install, is_daemon};
use super::settings::Settings;
use crate::http::{self, Ask, Http};
use crate::line::Line;
use crate::remote::{self, AskError, Listed, Remote};
use crate::system::Invocation;

const SESSION_ID: &str = "x-transmission-session-id";
const VERSION: &str = "X-Transmission-Rpc-Version";
/// Torrents in one request.
const AT_ONCE: usize = 500;
/// `TR_STATUS_STOPPED`.
const STOPPED: i64 = 0;
/// The plugin adds this to the status: the client's own state.
const PLUGIN_STATE: &str = "status.biglybt";
/// `TR_TRACKER_QUEUED`: about to announce. One more, and it is.
const ANNOUNCE_QUEUED: i64 = 2;

/// Where a client listens, from its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listens {
    Tcp {
        /// Over HTTPS.
        secure: bool,
        host: String,
        port: u16,
        path: String,
    },
    Unix {
        socket: PathBuf,
        path: String,
    },
}

impl Listens {
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        match self {
            Self::Tcp { port, .. } => Some(*port),
            Self::Unix { .. } => None,
        }
    }
}

/// Where it listens by the settings, and the process's command line when there is one.
/// `None` when it is off.
#[must_use]
pub fn listens(s: &Settings, daemon: bool, run: Option<&Invocation>) -> Option<Listens> {
    if !s.flag("rpc_enabled").unwrap_or(daemon) {
        return None;
    }
    // The options are the daemon's: the other programs use the same letters for others.
    let option = |short: &str, long: &str| {
        run.filter(|_| daemon)
            .and_then(|r| r.option(Some(short), long))
            .map(str::to_owned)
    };
    let port = option("-p", "--port")
        .and_then(|p| p.trim().parse().ok())
        .or_else(|| s.int("rpc_port").and_then(|p| u16::try_from(p).ok()))
        .unwrap_or(9091);
    let address = option("-r", "--rpc-bind-address")
        .or_else(|| s.text("rpc_bind_address"))
        .unwrap_or_default();
    let path = s
        .text("rpc_url")
        .unwrap_or_else(|| "/transmission/".to_owned());
    Some(match address.strip_prefix("unix:") {
        Some(socket) => Listens::Unix {
            socket: PathBuf::from(socket),
            path,
        },
        None => Listens::Tcp {
            secure: false,
            host: remote::host_for(&address),
            port,
            path,
        },
    })
}

/// Which protocol a Transmission speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    /// JSON-RPC 2.0.
    JsonRpc,
    /// Before 4.1.
    Older,
}

impl Protocol {
    /// What it calls a method or a field, given JSON-RPC's name for it.
    fn method(self, name: &str) -> String {
        match self {
            Self::JsonRpc => name.to_owned(),
            Self::Older => name.replace('_', "-"),
        }
    }

    fn field(self, name: &str) -> String {
        if self == Self::JsonRpc {
            return name.to_owned();
        }
        let mut words = name.split('_');
        let mut out = words.next().unwrap_or_default().to_owned();
        for w in words {
            let (first, rest) = w.split_at(1);
            out.push_str(&first.to_ascii_uppercase());
            out.push_str(rest);
        }
        out
    }
}

/// How to reach one client, and get in.
pub struct Way {
    client: ClientKind,
    endpoint: Url,
    /// It listens on this instead.
    socket: Option<String>,
    /// For messages: the endpoint of a socket says nothing.
    address: String,
    /// The user gave that address.
    given: bool,
    login: Option<ClientLogin>,
}

impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Way")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl Way {
    /// To the Transmission of `install`, or the one at the login's address.
    pub(super) fn find(
        install: Option<&Install>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Self, AskError> {
        Self::to(ClientKind::Transmission, login, || {
            let install =
                install.ok_or_else(|| AskError::Other(text!("its settings weren't found")))?;
            let settings = Settings::read(&install.files, &install.dir)
                .map_err(|e| AskError::Other(text!("its settings can't be read"; e)))?;
            listens(&settings, is_daemon(Some(&install.dir), run), run).ok_or(AskError::Off)
        })
    }

    /// To a client at the login's address, or where it `listens`.
    pub(crate) fn to(
        client: ClientKind,
        login: Option<&ClientLogin>,
        listens: impl FnOnce() -> Result<Listens, AskError>,
    ) -> Result<Self, AskError> {
        let given = remote::given_address(login);
        let mut socket = None;
        let (base, address) = if let Some(u) = given {
            let base = from_typed(remote::parse_base(u)?);
            let address = base.as_str().trim_end_matches('/').to_owned();
            (base, address)
        } else {
            let (at, path, address) = match listens()? {
                Listens::Tcp {
                    secure,
                    host,
                    port,
                    path,
                } => {
                    let scheme = if secure { "https" } else { "http" };
                    let at = format!("{scheme}://{host}:{port}");
                    (at.clone(), path, at)
                }
                Listens::Unix { socket: s, path } => {
                    let s = s.display().to_string();
                    socket = Some(s.clone());
                    ("http://localhost".to_owned(), path, s)
                }
            };
            let base = remote::parse_base(&format!("{at}/{}", path.trim_start_matches('/')))?;
            (base, address)
        };
        Ok(Self {
            client,
            endpoint: base
                .join("rpc")
                .map_err(|e| AskError::Other(Text::raw(e)))?,
            socket,
            address,
            given: given.is_some(),
            login: remote::credentials(login).cloned(),
        })
    }
}

/// A connection to one client, let in.
pub struct Rpc {
    client: ClientKind,
    http: Http,
    endpoint: Url,
    /// For messages: the endpoint of a socket says nothing.
    address: String,
    /// The login's header, if there is one.
    login: Option<HeaderValue>,
    /// The session id requests must carry. Transmission changes it now and then.
    session: Mutex<Option<HeaderValue>>,
    protocol: Protocol,
}

impl fmt::Debug for Rpc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rpc")
            .field("client", &self.client)
            .field("address", &self.address)
            .field("protocol", &self.protocol)
            .finish_non_exhaustive()
    }
}

impl Rpc {
    /// Reach it, and get in.
    pub async fn connect(line: &Line, way: Way) -> Result<Self, AskError> {
        let client = way.client;
        let mut http = Http::new(line, &way.endpoint, &way.address, way.given, None)?;
        if let Some(socket) = way.socket {
            http = http.at_socket(socket);
        }
        let mut rpc = Self {
            client,
            http,
            endpoint: way.endpoint,
            address: way.address,
            login: way
                .login
                .map(|l| http::basic(&l.username, &l.password))
                .transpose()?,
            session: Mutex::new(None),
            protocol: Protocol::Older,
        };
        // Any request will do to be told the session id and the protocol.
        let (status, version, _) = rpc.send(&json!({})).await?;
        if status != StatusCode::CONFLICT {
            return Err(rpc.refusal(status));
        }
        if !rpc.has_session() {
            return Err(rpc.unexpected(&text!("what answers isn't {client}", client)));
        }
        let major = version
            .as_deref()
            .and_then(|v| v.split('.').next()?.parse::<u32>().ok());
        if major.is_some_and(|m| m >= 6) {
            rpc.protocol = Protocol::JsonRpc;
        }
        Ok(rpc)
    }

    fn has_session(&self) -> bool {
        self.session
            .lock()
            .expect("session id lock poisoned")
            .is_some()
    }

    /// Whether it is one whose plugin speaks this, and not Transmission.
    fn is_plugin(&self) -> bool {
        self.client != ClientKind::Transmission
    }

    /// Ids as it takes them. The plugin ignores one that isn't in capitals.
    fn ids(&self, ids: &[String]) -> Vec<String> {
        if self.is_plugin() {
            ids.iter().map(|id| id.to_ascii_uppercase()).collect()
        } else {
            ids.to_vec()
        }
    }

    /// These fields of these torrents, under JSON-RPC's names.
    async fn torrents_with(&self, ids: &[String], fields: &[&str]) -> Result<Vec<Value>, AskError> {
        let mut out = Vec::new();
        for some in ids.chunks(AT_ONCE) {
            let names: Vec<String> = fields.iter().map(|f| self.protocol.field(f)).collect();
            let mut answer = self
                .call(
                    "torrent_get",
                    json!({ "ids": self.ids(some), "fields": names }),
                )
                .await?;
            match answer["torrents"].take() {
                Value::Array(list) => out.extend(list),
                _ => return Err(self.unexpected(&text!("its answer has no torrents"))),
            }
        }
        Ok(out)
    }

    /// Call a method, by JSON-RPC's name, and return its result.
    async fn call(&self, method: &str, params: Value) -> Result<Value, AskError> {
        let method = self.protocol.method(method);
        let request = match self.protocol {
            Protocol::JsonRpc => {
                json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
            }
            Protocol::Older => json!({ "method": method, "arguments": params }),
        };
        let (mut status, _, mut body) = self.send(&request).await?;
        if status == StatusCode::CONFLICT {
            // The session id changed; `send` has the new one.
            (status, _, body) = self.send(&request).await?;
        }
        if !status.is_success() {
            return Err(self.refusal(status));
        }
        let mut answer: Value = serde_json::from_slice(&body)
            .map_err(|e| self.unexpected(&text!("its answer can't be read"; e)))?;
        let failed = |why: &str| self.unexpected(&text!("it refused"; why));
        match self.protocol {
            Protocol::JsonRpc => {
                if let Some(e) = answer.get("error") {
                    return Err(failed(e["message"].as_str().unwrap_or("an error")));
                }
                Ok(answer["result"].take())
            }
            Protocol::Older => match answer["result"].as_str() {
                Some("success") => Ok(answer["arguments"].take()),
                other => Err(failed(other.unwrap_or("nothing"))),
            },
        }
    }

    /// Send a request with the session id, and keep the one a 409 brings. Returns the
    /// status, the protocol's version when it says, and the body.
    async fn send(
        &self,
        request: &Value,
    ) -> Result<(StatusCode, Option<String>, Vec<u8>), AskError> {
        let mut headers = HeaderMap::new();
        if let Some(login) = &self.login {
            headers.insert(AUTHORIZATION, login.clone());
        }
        let session = self
            .session
            .lock()
            .expect("session id lock poisoned")
            .clone();
        if let Some(id) = session {
            headers.insert(SESSION_ID, id);
        }
        let ask = Ask {
            method: Method::POST,
            url: &self.endpoint,
            headers,
            body: Some(("application/json", request.to_string())),
        };
        let answer = self.http.send(ask).await?;
        let version = answer
            .headers
            .get(VERSION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if answer.status == StatusCode::CONFLICT {
            *self.session.lock().expect("session id lock poisoned") =
                answer.headers.get(SESSION_ID).cloned();
        }
        Ok((answer.status, version, answer.body))
    }

    fn refusal(&self, status: StatusCode) -> AskError {
        let client = self.client;
        match status {
            StatusCode::UNAUTHORIZED if self.login.is_some() => AskError::Refused,
            StatusCode::UNAUTHORIZED => AskError::NeedsLogin,
            StatusCode::FORBIDDEN if self.is_plugin() => self.unexpected(&text!(
                "it doesn't accept this address: add it to the access list in the plugin's \
                 settings in {client}",
                client
            )),
            StatusCode::FORBIDDEN => self.unexpected(&text!(
                "it doesn't accept this address: add it to Transmission's whitelist, or restart \
                 Transmission if it has refused too many logins"
            )),
            StatusCode::MISDIRECTED_REQUEST => self.unexpected(&text!(
                "it doesn't accept that host name: use its IP address, or add the name to \
                 Transmission's host whitelist"
            )),
            s if s.is_redirection() || s == StatusCode::NOT_FOUND => {
                self.unexpected(&text!("there is no {client} at that path", client))
            }
            s => self.unexpected(&text!("it answered HTTP {status}", status = s.to_string())),
        }
    }

    fn unexpected(&self, what: &Text) -> AskError {
        AskError::Other(text!("at {address}, {what}", address = self.address, what))
    }
}

impl Remote for Rpc {
    fn address(&self) -> String {
        self.address.clone()
    }

    async fn torrents(&self, ids: &[String]) -> Result<Vec<Listed>, AskError> {
        let (id, status) = (self.protocol.field("hash_string"), "status");
        let listed = self
            .torrents_with(ids, &["hash_string", "name", status])
            .await?;
        listed
            .iter()
            .map(|t| {
                let (Some(id), Some(status)) = (t[&id].as_str(), t[status].as_i64()) else {
                    return Err(
                        self.unexpected(&text!("its answer lacks a torrent's id or status"))
                    );
                };
                Ok(Listed {
                    id: id.to_ascii_lowercase(),
                    name: t["name"].as_str().unwrap_or_default().to_owned(),
                    state: match status {
                        STOPPED => "stopped",
                        1 => "waiting to check",
                        2 => "checking",
                        3 => "waiting to download",
                        4 => "downloading",
                        5 => "waiting to seed",
                        6 => "seeding",
                        _ => "unknown",
                    }
                    .to_owned(),
                    // The plugin says 0 for one that is still stopping too.
                    stopped: status == STOPPED
                        && t[PLUGIN_STATE]
                            .as_i64()
                            .is_none_or(|s| crate::biglybt::STOPPED.contains(&s)),
                })
            })
            .collect()
    }

    async fn stop(&self, ids: &[String]) -> Result<(), AskError> {
        for some in ids.chunks(AT_ONCE) {
            self.call("torrent_stop", json!({ "ids": self.ids(some) }))
                .await?;
        }
        Ok(())
    }

    async fn announcing(&self, ids: &[String], _until: Instant) -> Result<Vec<String>, AskError> {
        let [id, trackers, state] =
            ["hash_string", "tracker_stats", "announce_state"].map(|f| self.protocol.field(f));
        let listed = self
            .torrents_with(ids, &["hash_string", "tracker_stats"])
            .await?;
        Ok(listed
            .iter()
            .filter(|t| {
                t[&trackers].as_array().is_some_and(|list| {
                    list.iter()
                        .any(|t| t[&state].as_i64().is_some_and(|s| s >= ANNOUNCE_QUEUED))
                })
            })
            .filter_map(|t| t[&id].as_str())
            .map(str::to_ascii_lowercase)
            .collect())
    }

    async fn close(self) {}
}

/// An address as people type or copy it, as the one the RPC is under: it may be only the
/// host, or the web interface's.
fn from_typed(mut base: Url) -> Url {
    let path = base.path();
    let path = if path == "/" {
        "/transmission/".to_owned()
    } else {
        ["rpc/", "web/"]
            .iter()
            .find_map(|end| path.strip_suffix(end))
            .filter(|p| p.ends_with('/'))
            .unwrap_or(path)
            .to_owned()
    };
    base.set_path(&path);
    base
}
