//! rTorrent's XML-RPC, as far as taking torrents over needs it: stop some, and see that
//! they have stopped.
//!
//! rTorrent listens for it over SCGI, on a port or a Unix socket, and asks for no login:
//! whoever reaches it is let in. A web server in front of it can offer the same over HTTP
//! (usually at `/RPC2`), with a login of its own.

use apitorrent_text::{Text, text};
use std::fmt;
use std::path::{Path, PathBuf};

use apitorrent_types::ClientLogin;
use hyper::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};
use quick_xml::Reader;
use quick_xml::events::Event;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::time::{Instant, timeout};
use url::Url;

use super::config::Config;
use super::discover::Install;
use crate::files::Files;
use crate::http::{self, Ask, Http};
use crate::line::Line;
use crate::machine::{Listener, Stream};
use crate::remote::{self, ANSWER_TIMEOUT, AskError, Listed, Remote};
use crate::system::Invocation;

/// Torrents in one request: rTorrent takes requests up to a size.
const AT_ONCE: usize = 200;
/// More than any answer needs.
const MAX_ANSWER: u64 = 64 << 20;
/// The port people give SCGI, for an address without one.
const USUAL_PORT: u16 = 5000;

/// Where rTorrent, or what is in front of it, listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listens {
    Tcp(String),
    Unix(PathBuf),
    Http(Url),
}

impl fmt::Display for Listens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(a) => f.write_str(a),
            Self::Unix(p) => p.display().fmt(f),
            Self::Http(u) => f.write_str(u.as_str()),
        }
    }
}

apitorrent_text::named!(Listens);

/// Where it listens by its configuration. `None` when it is off.
#[must_use]
pub fn listens(files: &Files, config: &Config, session: Option<&Path>) -> Option<Listens> {
    if let Some(socket) = config.socket() {
        // A container's rTorrent names it by the path it has in there.
        let here = session
            .zip(socket.file_name())
            .map(|(dir, name)| dir.join(name))
            .filter(|p| !files.exists(&socket) && files.exists(p));
        return Some(Listens::Unix(here.unwrap_or(socket)));
    }
    let (host, port) = config.address()?;
    Some(Listens::Tcp(format!("{host}:{port}")))
}

/// An address as people type it: `host:port`, `scgi://host:port`, a socket's path with or
/// without `unix:`, or the HTTP address of a web server in front of it.
fn from_typed(address: &str) -> Result<Listens, AskError> {
    if address.starts_with("http://") || address.starts_with("https://") {
        return remote::parse_url(address).map(Listens::Http);
    }
    let rest = ["scgi://", "unix:"]
        .iter()
        .find_map(|scheme| address.strip_prefix(scheme))
        .unwrap_or(address);
    if rest.starts_with('/') {
        return Ok(Listens::Unix(PathBuf::from(format!(
            "/{}",
            rest.trim_start_matches('/')
        ))));
    }
    let rest = rest.trim_end_matches('/');
    // The same rules for a host and a port as in any URL.
    let url = Url::parse(&format!("http://{rest}"))
        .ok()
        .filter(|u| u.path() == "/" && u.username().is_empty());
    let Some(host) = url.as_ref().and_then(Url::host_str) else {
        return Err(AskError::Other(text!(
            "{address} can't be used: give host:port, the path of its socket, or an http:// or \
             https:// address",
            address
        )));
    };
    // Port 80 is the URL's default, so it isn't in the URL.
    let port = url.as_ref().and_then(Url::port).unwrap_or_else(|| {
        if rest.ends_with(":80") {
            80
        } else {
            USUAL_PORT
        }
    });
    Ok(Listens::Tcp(format!("{host}:{port}")))
}

/// How to reach one rTorrent, or what is in front of it.
pub struct Way {
    at: Listens,
    /// The user gave that address.
    given: bool,
    /// Its process was found.
    seen: bool,
    login: Option<ClientLogin>,
}

impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Way")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Way {
    /// To the rTorrent of `install`, or the one at the login's address.
    pub(super) fn find(
        install: Option<&Install>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Self, AskError> {
        let files = install.map(|i| i.files.clone()).unwrap_or_default();
        let given = remote::given_address(login);
        let at = match given {
            Some(address) => from_typed(address)?,
            None => run
                .and_then(|r| Config::of(&files, r))
                .or_else(|| install.and_then(Install::read_config))
                .and_then(|c| listens(&files, &c, install.map(|i| i.session.as_path())))
                .ok_or_else(|| Self::unknown(install, run))?,
        };
        Ok(Self {
            at,
            given: given.is_some(),
            seen: run.is_some(),
            login: remote::credentials(login).cloned(),
        })
    }

    /// Why there is no address to ask at.
    fn unknown(install: Option<&Install>, run: Option<&Invocation>) -> AskError {
        if run.is_some() || install.is_some_and(|i| i.config.is_some()) {
            AskError::Off
        } else {
            AskError::Other(text!(
                "its rtorrent.rc, which says where its remote control (SCGI) listens, wasn't \
                 found. Give that address"
            ))
        }
    }
}

/// A connection to one rTorrent. Over SCGI each request has its own.
pub struct Rpc {
    line: Line,
    at: Listens,
    /// The user gave that address.
    given: bool,
    /// How to ask over HTTP, and the login's header, if there is one.
    http: Option<(Http, Option<HeaderValue>)>,
}

impl fmt::Debug for Rpc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rpc")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Rpc {
    /// Reach it.
    pub async fn connect(line: &Line, way: Way) -> Result<Self, AskError> {
        let http = match &way.at {
            Listens::Http(url) => Some((
                Http::new(line, url, url.as_str(), true, None)?,
                way.login
                    .map(|l| http::basic(&l.username, &l.password))
                    .transpose()?,
            )),
            _ => None,
        };
        let rpc = Self {
            line: line.clone(),
            at: way.at,
            given: way.given,
            http,
        };
        // Something that answers, and as rTorrent does.
        match rpc.call("system.client_version", &[]).await {
            Ok(_) => Ok(rpc),
            // Nobody was seen running it: the lock it left may be all there is.
            Err(AskError::NoAnswer(at)) if !way.seen => Err(AskError::Other(text!(
                "nothing answers at {address}. If it isn't running, its session folder has an old \
                 rtorrent.lock: remove that",
                address = at
            ))),
            Err(e) => Err(e),
        }
    }

    /// Call one method on each torrent. An answer is the method's, or why it failed.
    async fn call_each(
        &self,
        calls: &[(&str, Vec<&str>)],
    ) -> Result<Vec<Result<Xml, String>>, AskError> {
        use std::fmt::Write as _;
        let mut list = String::from("<value><array><data>");
        for (method, params) in calls {
            let _ = write!(
                list,
                "<value><struct><member><name>methodName</name>\
                 <value><string>{method}</string></value></member>\
                 <member><name>params</name><value><array><data>"
            );
            for p in params {
                list.push_str(&string(p));
            }
            list.push_str("</data></array></value></member></struct></value>");
        }
        list.push_str("</data></array></value>");
        let Xml::List(answers) = self.call("system.multicall", &[list]).await? else {
            return Err(self.unexpected(&text!("its answer isn't a list")));
        };
        if answers.len() != calls.len() {
            return Err(self.unexpected(&text!("its answer is incomplete")));
        }
        Ok(answers
            .into_iter()
            .map(|a| match a {
                Xml::List(mut one) if one.len() == 1 => Ok(one.remove(0)),
                other => Err(fault(&other).unwrap_or_else(|| "nothing".to_owned())),
            })
            .collect())
    }

    /// Call a method, with its parameters as XML.
    async fn call(&self, method: &str, params: &[String]) -> Result<Xml, AskError> {
        use std::fmt::Write as _;
        let mut body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <methodCall><methodName>{method}</methodName><params>"
        );
        for p in params {
            let _ = write!(body, "<param>{p}</param>");
        }
        body.push_str("</params></methodCall>");
        let answer = match &self.at {
            Listens::Http(url) => self.over_http(url, body).await?,
            Listens::Tcp(address) => {
                let (host, port) = address.rsplit_once(':').unwrap_or((address, ""));
                let to = Listener::Tcp {
                    host: host.trim_matches(['[', ']']).to_owned(),
                    port: port
                        .parse()
                        .map_err(|_| self.unexpected(&text!("its port is wrong")))?,
                };
                self.over_scgi(&to, &body).await?
            }
            Listens::Unix(path) => {
                let path = path.display().to_string();
                self.over_scgi(&Listener::Unix { path }, &body).await?
            }
        };
        // Names of torrents aren't always UTF-8.
        let answer = parse(&String::from_utf8_lossy(&answer))
            .ok_or_else(|| self.unexpected(&text!("what answers isn't rTorrent's XML-RPC")))?;
        answer.map_err(|why| self.unexpected(&text!("it refused"; why)))
    }

    /// One request over SCGI: headers as a netstring, then the body. rTorrent closes the
    /// connection after its answer.
    async fn over_scgi(&self, to: &Listener, body: &str) -> Result<Vec<u8>, AskError> {
        let at = self.at.to_string();
        let mut stream: Box<dyn Stream> = self.line.open(to, &at, self.given).await?;
        let headers = format!(
            "CONTENT_LENGTH\0{}\0SCGI\01\0REQUEST_METHOD\0POST\0CONTENT_TYPE\0text/xml\0",
            body.len()
        );
        let request = format!("{}:{headers},{body}", headers.len());
        let mut answer = Vec::new();
        let done = async {
            stream.write_all(request.as_bytes()).await?;
            stream.take(MAX_ANSWER).read_to_end(&mut answer).await
        };
        match timeout(ANSWER_TIMEOUT, done).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(self.unexpected(&text!("the connection broke"; e))),
            Err(_) => return Err(self.unexpected(&text!("it didn't answer in time"))),
        }
        // Headers as a CGI program's, then the XML.
        let body = answer
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| self.unexpected(&text!("what answers isn't rTorrent's XML-RPC")))?
            + 4;
        answer.drain(..body);
        Ok(answer)
    }

    async fn over_http(&self, url: &Url, body: String) -> Result<Vec<u8>, AskError> {
        let (http, login) = self.http.as_ref().expect("set for an HTTP address");
        let mut headers = HeaderMap::new();
        if let Some(login) = login {
            headers.insert(AUTHORIZATION, login.clone());
        }
        let ask = Ask {
            method: Method::POST,
            url,
            headers,
            body: Some(("text/xml", body)),
        };
        let answer = http.send(ask).await?;
        match answer.status {
            s if s.is_success() => Ok(answer.body),
            StatusCode::UNAUTHORIZED if login.is_some() => Err(AskError::Refused),
            StatusCode::UNAUTHORIZED => Err(AskError::NeedsLogin),
            s => Err(self.unexpected(&text!("it answered HTTP {status}. Give the address of rTorrent's XML-RPC, which usually ends in \
                 /RPC2", status = s.to_string()))),
        }
    }

    fn unexpected(&self, what: &Text) -> AskError {
        AskError::Other(text!("at {path}, {what}", path = self.at, what))
    }

    /// The answers to these methods for each torrent it has; those it doesn't have are left
    /// out.
    async fn ask<const N: usize>(
        &self,
        ids: &[String],
        methods: [(&str, &[&str]); N],
    ) -> Result<Vec<(String, [Xml; N])>, AskError> {
        let mut out = Vec::new();
        for some in ids.chunks(AT_ONCE) {
            let hashes: Vec<String> = some.iter().map(|id| id.to_ascii_uppercase()).collect();
            let calls: Vec<(&str, Vec<&str>)> = hashes
                .iter()
                .flat_map(|hash| {
                    methods.iter().map(move |(method, more)| {
                        let params = std::iter::once(hash.as_str()).chain(more.iter().copied());
                        (*method, params.collect())
                    })
                })
                .collect();
            let mut answers = self.call_each(&calls).await?.into_iter();
            for id in some {
                let answers: Result<Vec<Xml>, String> = answers.by_ref().take(N).collect();
                match answers.map(<[Xml; N]>::try_from) {
                    Ok(Ok(a)) => out.push((id.clone(), a)),
                    Ok(Err(_)) => return Err(self.unexpected(&text!("its answer is incomplete"))),
                    // Its words for a torrent it doesn't have.
                    Err(why) if why.contains("info-hash") => {}
                    Err(why) => return Err(self.unexpected(&text!("it refused"; why))),
                }
            }
        }
        Ok(out)
    }
}

impl Remote for Rpc {
    fn address(&self) -> String {
        self.at.to_string()
    }

    async fn torrents(&self, ids: &[String]) -> Result<Vec<Listed>, AskError> {
        let answers = self
            .ask(
                ids,
                [("d.name", &[]), ("d.state", &[]), ("d.is_active", &[])],
            )
            .await?;
        answers
            .into_iter()
            .map(|(id, [name, state, active])| {
                let (Some(state), Some(active)) = (state.int(), active.int()) else {
                    return Err(self.unexpected(&text!("its answer lacks a torrent's state")));
                };
                Ok(Listed {
                    id,
                    name: name.text().unwrap_or_default().to_owned(),
                    state: match (state, active) {
                        (0, 0) => "stopped",
                        (0, _) => "stopping",
                        // It would go on by itself after a restart.
                        (_, 0) => "paused",
                        _ => "started",
                    }
                    .to_owned(),
                    stopped: state == 0 && active == 0,
                })
            })
            .collect()
    }

    async fn stop(&self, ids: &[String]) -> Result<(), AskError> {
        // Closed as well, as its own keys do, so it lets go of the files.
        self.ask(ids, [("d.stop", &[]), ("d.close", &[])])
            .await
            .map(drop)
    }

    async fn announcing(&self, ids: &[String], _until: Instant) -> Result<Vec<String>, AskError> {
        let answers = self
            .ask(ids, [("t.multicall", &["", "t.is_busy="])])
            .await?;
        Ok(answers
            .into_iter()
            .filter(|(_, [trackers])| {
                // A list for each tracker, with one answer in it.
                trackers.list().iter().any(|t| {
                    t.list()
                        .first()
                        .and_then(Xml::int)
                        .is_some_and(|busy| busy != 0)
                })
            })
            .map(|(id, _)| id)
            .collect())
    }

    async fn close(self) {}
}

/// A string as an XML-RPC value.
fn string(text: &str) -> String {
    format!(
        "<value><string>{}</string></value>",
        quick_xml::escape::escape(text)
    )
}

/// A value in an XML-RPC answer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Xml {
    Int(i64),
    Text(String),
    List(Vec<Self>),
    Struct(Vec<(String, Self)>),
}

impl Xml {
    fn int(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }

    fn list(&self) -> &[Self] {
        match self {
            Self::List(l) => l,
            _ => &[],
        }
    }
}

/// What a fault says, when this is one.
fn fault(value: &Xml) -> Option<String> {
    let Xml::Struct(members) = value else {
        return None;
    };
    members
        .iter()
        .find(|(name, _)| name == "faultString")
        .and_then(|(_, v)| v.text())
        .map(str::to_owned)
}

/// An element, with the text directly in it.
#[derive(Debug, Default)]
struct Element {
    name: String,
    text: String,
    children: Vec<Element>,
}

impl Element {
    fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|c| c.name == name)
    }

    /// The `value` in this element.
    fn value(&self) -> Option<Xml> {
        self.child("value")?.typed()
    }

    /// What this element, a `value`, holds.
    fn typed(&self) -> Option<Xml> {
        let Some(typed) = self.children.first() else {
            // Without a type it is a string.
            return Some(Xml::Text(self.text.clone()));
        };
        Some(match typed.name.as_str() {
            "i4" | "int" | "i8" | "boolean" => Xml::Int(typed.text.trim().parse().ok()?),
            "array" => Xml::List(
                typed
                    .child("data")?
                    .children
                    .iter()
                    .map(Self::typed)
                    .collect::<Option<_>>()?,
            ),
            "struct" => Xml::Struct(
                typed
                    .children
                    .iter()
                    .map(|m| Some((m.child("name")?.text.clone(), m.value()?)))
                    .collect::<Option<_>>()?,
            ),
            _ => Xml::Text(typed.text.clone()),
        })
    }
}

/// An answer: its value, or what its fault says. `None` when it isn't one.
fn parse(text: &str) -> Option<Result<Xml, String>> {
    let root = tree(text)?;
    let answer = root.child("methodResponse")?;
    if let Some(f) = answer.child("fault") {
        return Some(Err(fault(&f.value()?).unwrap_or_default()));
    }
    answer.child("params")?.child("param")?.value().map(Ok)
}

/// The elements in `text`, under one without a name.
fn tree(text: &str) -> Option<Element> {
    let mut reader = Reader::from_str(text);
    let mut open = vec![Element::default()];
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => open.push(Element {
                name: e.name().as_ref().to_owned(),
                ..Element::default()
            }),
            Event::Empty(e) => open.last_mut()?.children.push(Element {
                name: e.name().as_ref().to_owned(),
                ..Element::default()
            }),
            Event::End(_) => {
                let done = open.pop()?;
                open.last_mut()?.children.push(done);
            }
            Event::Text(t) => open.last_mut()?.text.push_str(&t.xml10_content()),
            Event::CData(t) => open.last_mut()?.text.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => {
                let c = match r.resolve_char_ref().ok()? {
                    Some(c) => c,
                    None => match r.xml10_content().as_ref() {
                        "lt" => '<',
                        "gt" => '>',
                        "amp" => '&',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => return None,
                    },
                };
                open.last_mut()?.text.push(c);
            }
            Event::Eof => {
                let root = open.pop()?;
                return open.is_empty().then_some(root);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read() {
        let answer = |v: &str| {
            parse(&format!(
                "<?xml version=\"1.0\"?>\n<methodResponse><params><param>{v}</param></params>\
                 </methodResponse>\r\n"
            ))
        };
        assert_eq!(
            answer(
                "<value><array><data><value><array><data><value><i8>1</i8></value></data>\
                    </array></value><value><string>a &amp; b &#233;</string></value><value>plain\
                    </value><value><string/></value></data></array></value>"
            ),
            Some(Ok(Xml::List(vec![
                Xml::List(vec![Xml::Int(1)]),
                Xml::Text("a & b é".to_owned()),
                Xml::Text("plain".to_owned()),
                Xml::Text(String::new()),
            ])))
        );
        assert_eq!(
            parse(
                "<methodResponse><fault><value><struct><member><name>faultCode</name><value>\
                 <i4>-506</i4></value></member><member><name>faultString</name><value><string>\
                 Method 'x' not defined</string></value></member></struct></value></fault>\
                 </methodResponse>"
            ),
            Some(Err("Method 'x' not defined".to_owned()))
        );
        for not_one in ["", "<html><body>hello</body></html>", "<methodResponse>"] {
            assert_eq!(parse(not_one), None, "{not_one}");
        }
    }

    #[test]
    fn addresses_as_people_type_them() {
        let at = |a: &str| from_typed(a).map(|l| l.to_string()).ok();
        for (typed, want) in [
            ("127.0.0.1:5001", "127.0.0.1:5001"),
            ("scgi://nas:5001", "nas:5001"),
            ("scgi://nas:80/", "nas:80"),
            ("nas", "nas:5000"),
            ("[::1]:5001", "[::1]:5001"),
            ("/run/rtorrent.sock", "/run/rtorrent.sock"),
            ("unix:///run/rtorrent.sock", "/run/rtorrent.sock"),
            ("scgi:///run/rtorrent.sock", "/run/rtorrent.sock"),
            ("https://nas/RPC2", "https://nas/RPC2"),
        ] {
            assert_eq!(at(typed).as_deref(), Some(want), "{typed}");
        }
        assert_eq!(at("nas:port"), None);
        assert_eq!(at("http://me:pw@nas/RPC2"), None);
    }
}
