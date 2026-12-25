//! Talking to a news server (NNTP: RFC 3977, with the login of RFC 4643).
//!
//! Only what downloading takes: sign in, and ask for articles by their id. Several can be
//! asked for before the first answer comes, so that distance to the server costs little.

use apitorrent_text::{Text, text};
use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_netif::Net;
use apitorrent_proxy::{Proxy, Target};
use memchr::memchr;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::time::timeout;

use crate::nzb::Segment;

/// How long to wait for a connection, its encryption included.
const CONNECT: Duration = Duration::from_secs(30);
/// How long a server may say nothing while we wait for it.
const QUIET: Duration = Duration::from_secs(60);
/// How long saying goodbye may take.
const GOODBYE: Duration = Duration::from_secs(2);
/// The longest line. In an article it is 1000 or so; some posters write longer ones.
const MAX_LINE: usize = 64 << 10;
/// The largest article. They are about 750 KB, and rarely over 4 MB.
const MAX_ARTICLE: usize = 32 << 20;
/// How much of what a server says is passed on.
const MAX_SAID: usize = 200;

/// A news server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// A name or an IP address.
    pub host: String,
    pub port: u16,
    /// Encrypt, and check the server's certificate. There is nothing in between.
    pub tls: bool,
    pub login: Option<Login>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// How to get to a server.
#[derive(Debug, Clone)]
pub struct Route {
    pub net: Net,
    pub proxy: Option<Proxy>,
    pub tls: Arc<ClientConfig>,
}

/// What went wrong with a server. An article it doesn't have is an [`Answer`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum NewsError {
    /// Not now. Later it may work.
    Unreachable(String),
    Lost(String),
    /// It allows no more connections at once.
    Busy(String),
    /// It wants a login, or another one. Asking again won't help.
    Login(String),
    Refused(String),
    Confused(String),
}

impl NewsError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Unreachable(why) => text!("can't reach the server"; why),
            Self::Lost(why) => text!("the connection was lost"; why),
            Self::Busy(why) => text!("the server allows no more connections"; why),
            Self::Login(why) => text!("the server refused the login"; why),
            Self::Refused(why) => text!("the server said no"; why),
            Self::Confused(why) => text!("the server's answer makes no sense"; why),
        }
    }
}

apitorrent_text::told!(NewsError);

/// What a server has under an article's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The article's text, with its dots unstuffed.
    Body(Vec<u8>),
    /// It hasn't got it: too old, removed, or never arrived there.
    Missing,
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// A connection to a server, signed in.
pub struct Connection {
    stream: BufReader<Box<dyn Stream>>,
    /// Not to be repeated, should the server send it back.
    password: Option<String>,
    /// The ids asked for and not answered yet.
    asked: VecDeque<String>,
    /// Set while an answer is being read. Still set at the next call when that was given up
    /// on halfway, and then nobody knows where in the answer we are.
    reading: bool,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("asked", &self.asked.len())
            .finish_non_exhaustive()
    }
}

struct Reply {
    code: u16,
    text: String,
}

impl Connection {
    /// Connect to a server and sign in.
    pub async fn open(server: &Server, route: &Route) -> Result<Self, NewsError> {
        let stream = timeout(CONNECT, reach(server, route))
            .await
            .map_err(|_| NewsError::Unreachable("no answer".into()))??;
        let mut connection = Self {
            stream: BufReader::with_capacity(64 << 10, stream),
            password: server.login.as_ref().map(|l| l.password.clone()),
            asked: VecDeque::new(),
            reading: false,
        };
        let hello = connection.reply(&|_| Duration::ZERO).await?;
        // 201 is for reading only, which is all we do.
        if !matches!(hello.code, 200 | 201) {
            return Err(refusal(&hello));
        }
        if let Some(login) = &server.login {
            connection.sign_in(login).await?;
        }
        Ok(connection)
    }

    async fn sign_in(&mut self, login: &Login) -> Result<(), NewsError> {
        self.command(&format!("AUTHINFO USER {}", login.user))
            .await?;
        let mut reply = self.reply(&|_| Duration::ZERO).await?;
        if reply.code == 381 {
            self.command(&format!("AUTHINFO PASS {}", login.password))
                .await?;
            reply = self.reply(&|_| Duration::ZERO).await?;
        }
        match reply.code {
            281 => Ok(()),
            // Not a word about connections: then it is the login.
            502 if !about_connections(&reply.text) => Err(NewsError::Login(reply.text)),
            _ => Err(refusal(&reply)),
        }
    }

    /// Ask for an article. The answers come in the order asked.
    pub async fn ask(&mut self, segment: &Segment) -> Result<(), NewsError> {
        self.command(&format!("BODY <{}>", segment.id)).await?;
        self.asked.push_back(segment.id.clone());
        Ok(())
    }

    /// How many articles were asked for and haven't been answered.
    pub fn asked(&self) -> usize {
        self.asked.len()
    }

    /// The answer to the oldest question. After an error the connection is of no more use.
    /// `pace` is called with how many bytes just came, and says how long to wait before
    /// reading more.
    pub async fn answer(
        &mut self,
        pace: &(dyn Fn(u64) -> Duration + Send + Sync),
    ) -> Result<Answer, NewsError> {
        if self.reading {
            return Err(NewsError::Lost("an answer was left unread".into()));
        }
        let Some(id) = self.asked.pop_front() else {
            return Err(NewsError::Confused("nothing was asked".into()));
        };
        self.reading = true;
        // What comes along with this line is already the article.
        let reply = self.reply(pace).await?;
        let answer = match reply.code {
            222 => {
                // A server that got out of step would have us put one article in another's
                // place. Not all repeat the id.
                let other = reply.text.split_whitespace().find(|w| w.starts_with('<'));
                if other.is_some_and(|o| o.trim_matches(['<', '>']) != id) {
                    return Err(NewsError::Confused("it sent another article".into()));
                }
                Answer::Body(self.body(pace).await?)
            }
            // 451: removed on request, at some providers.
            423 | 430 | 451 => Answer::Missing,
            _ => return Err(refusal(&reply)),
        };
        self.reading = false;
        Ok(answer)
    }

    /// Say goodbye, so that the server counts one connection less at once.
    pub async fn quit(mut self) {
        let _ = timeout(GOODBYE, async {
            self.command("QUIT").await?;
            self.stream.get_mut().shutdown().await.map_err(|e| lost(&e))
        })
        .await;
    }

    async fn command(&mut self, line: &str) -> Result<(), NewsError> {
        // One command, and never two.
        if line.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
            return Err(NewsError::Login(
                "a user name or password can't have a line break in it".into(),
            ));
        }
        let line = format!("{line}\r\n");
        let stream = self.stream.get_mut();
        let send = async {
            stream.write_all(line.as_bytes()).await?;
            stream.flush().await
        };
        match timeout(QUIET, send).await {
            Ok(done) => done.map_err(|e| lost(&e)),
            Err(_) => Err(NewsError::Lost("the server stopped answering".into())),
        }
    }

    async fn reply(
        &mut self,
        pace: &(dyn Fn(u64) -> Duration + Send + Sync),
    ) -> Result<Reply, NewsError> {
        let mut line = Vec::new();
        self.line(&mut line, pace).await?;
        let text = crate::text(&line);
        let confused = || NewsError::Confused(self.said(&text));
        let code = text.get(..3).ok_or_else(confused)?;
        if !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(confused());
        }
        Ok(Reply {
            code: code.parse().map_err(|_| confused())?,
            text: self.said(&text[3..]),
        })
    }

    /// What the server said, fit to be shown and logged.
    fn said(&self, text: &str) -> String {
        let text = match self.password.as_deref() {
            Some(password) if !password.is_empty() => text.replace(password, "…"),
            _ => text.to_owned(),
        };
        let clean = |c: char| if c.is_control() { ' ' } else { c };
        let short: String = text.trim().chars().map(clean).take(MAX_SAID).collect();
        short.trim_end().to_owned()
    }

    /// The lines up to a lone dot.
    async fn body(
        &mut self,
        pace: &(dyn Fn(u64) -> Duration + Send + Sync),
    ) -> Result<Vec<u8>, NewsError> {
        let mut out = Vec::new();
        loop {
            let start = out.len();
            self.line(&mut out, pace).await?;
            if out[start] == b'.' {
                if matches!(&out[start..], b".\r\n" | b".\n") {
                    out.truncate(start);
                    return Ok(out);
                }
                // A line that starts with a dot is sent with one more.
                out.remove(start);
            }
            if out.len() > MAX_ARTICLE {
                return Err(NewsError::Confused("an article is too long".into()));
            }
        }
    }

    /// Add a line to `out`, with its end.
    async fn line(
        &mut self,
        out: &mut Vec<u8>,
        pace: &(dyn Fn(u64) -> Duration + Send + Sync),
    ) -> Result<(), NewsError> {
        let start = out.len();
        loop {
            let fresh = self.stream.buffer().is_empty();
            let ready = timeout(QUIET, self.stream.fill_buf())
                .await
                .map_err(|_| NewsError::Lost("the server stopped answering".into()))?
                .map_err(|e| lost(&e))?;
            if ready.is_empty() {
                return Err(NewsError::Lost("the server closed it".into()));
            }
            let came = ready.len() as u64;
            let end = memchr(b'\n', ready);
            let used = end.map_or(ready.len(), |at| at + 1);
            out.extend_from_slice(&ready[..used]);
            self.stream.consume(used);
            if fresh {
                let wait = pace(came);
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
            }
            if end.is_some() {
                return Ok(());
            }
            if out.len() - start > MAX_LINE {
                return Err(NewsError::Confused("a line is too long".into()));
            }
        }
    }
}

async fn reach(server: &Server, route: &Route) -> Result<Box<dyn Stream>, NewsError> {
    let host = server.host.trim_matches(['[', ']']).trim_end_matches('.');
    let unreachable = |e: io::Error| NewsError::Unreachable(e.to_string());
    let tcp = if let Some(proxy) = &route.proxy {
        let target = Target::Name(host.to_owned(), server.port);
        proxy.connect(&route.net, &target).await
    } else {
        let addresses = route.net.resolve(host, server.port).await;
        route
            .net
            .connect_any(&addresses.map_err(unreachable)?, CONNECT)
            .await
    }
    .map_err(unreachable)?;
    if !server.tls {
        return Ok(Box::new(tcp));
    }
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| NewsError::Unreachable(format!("{host} isn't a server name")))?;
    let tls = tokio_rustls::TlsConnector::from(route.tls.clone())
        .connect(name, tcp)
        .await
        .map_err(|e| NewsError::Unreachable(format!("no encrypted connection: {e}")))?;
    Ok(Box::new(tls))
}

fn lost(e: &io::Error) -> NewsError {
    NewsError::Lost(e.to_string())
}

/// Servers have no code of their own for "too many connections", so their words must do.
fn about_connections(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("too many") || text.contains("connection")
}

fn refusal(reply: &Reply) -> NewsError {
    let text = reply.text.clone();
    match reply.code {
        _ if about_connections(&reply.text) => NewsError::Busy(text),
        // It is shutting down, or has been waiting too long.
        400 => NewsError::Lost(text),
        450 | 452 | 480..=483 => NewsError::Login(text),
        401..=599 => NewsError::Refused(format!("{} {text}", reply.code)),
        code => NewsError::Confused(format!("{code} {text}")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::fake::{self, FakeServer, Options};
    use crate::yenc;

    fn route() -> Route {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        Route {
            net: Net::unbound(),
            proxy: None,
            tls: Arc::new(tls),
        }
    }

    fn login(password: &str) -> Login {
        Login {
            user: "joe".into(),
            password: password.into(),
        }
    }

    fn segment(id: &str) -> Segment {
        Segment {
            number: 1,
            bytes: 0,
            id: id.into(),
        }
    }

    const FREELY: &(dyn Fn(u64) -> Duration + Send + Sync) = &|_| Duration::ZERO;

    /// A server that says `script` to whoever connects, and listens.
    async fn scripted(script: &'static [u8]) -> Server {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut to, _) = listener.accept().await.unwrap();
            to.write_all(script).await.unwrap();
            let (mut from, mut to) = to.split();
            to.shutdown().await.unwrap();
            tokio::io::copy(&mut from, &mut tokio::io::sink()).await
        });
        Server {
            host: "127.0.0.1".into(),
            port,
            tls: false,
            login: None,
        }
    }

    #[tokio::test]
    async fn gets_articles() {
        // Lines that start with dots, and one that is only a dot.
        let data: Vec<u8> = [b'.'.wrapping_sub(42)].repeat(129);
        let post = fake::post(&[("dots.bin", &data)], 1000);
        let news = FakeServer::start(Options {
            login: Some(("joe".into(), "secret".into())),
            ..Options::default()
        })
        .await;
        news.add(&post);
        let mut server = news.server();
        server.login = Some(login("secret"));
        let mut c = Connection::open(&server, &route()).await.unwrap();
        let there = &post.nzb().files[0].segments[0];
        c.ask(there).await.unwrap();
        c.ask(&segment("gone@news.example.com")).await.unwrap();
        c.ask(there).await.unwrap();
        assert_eq!(c.asked(), 3);
        let came = AtomicU64::new(0);
        let count = |n| {
            came.fetch_add(n, Ordering::Relaxed);
            Duration::ZERO
        };
        for there in [true, false, true] {
            match c.answer(&count).await.unwrap() {
                Answer::Body(body) if there => {
                    assert_eq!(yenc::decode(&body).unwrap().data, data);
                }
                Answer::Missing if !there => {}
                other => panic!("{other:?}"),
            }
        }
        // Three answers, and two articles in them.
        assert!(came.load(Ordering::Relaxed) > 2 * data.len() as u64);
        c.quit().await;
    }

    #[tokio::test]
    async fn signs_in_or_says_why_not() {
        let news = FakeServer::start(Options {
            login: Some(("joe".into(), "secret".into())),
            connections: Some(1),
            ..Options::default()
        })
        .await;
        let mut server = news.server();
        server.login = Some(login("wrong"));
        let refused = Connection::open(&server, &route()).await.unwrap_err();
        // The server repeats the password; we don't.
        assert_eq!(refused, NewsError::Login("bad password: …".into()));
        server.login = Some(login("secret\r\nQUIT"));
        let refused = Connection::open(&server, &route()).await.unwrap_err();
        assert!(matches!(refused, NewsError::Login(_)), "{refused:?}");
        server.login = None;
        let mut c = Connection::open(&server, &route()).await.unwrap();
        c.ask(&segment("a@b")).await.unwrap();
        let refused = c.answer(FREELY).await.unwrap_err();
        assert!(matches!(refused, NewsError::Login(_)), "{refused:?}");
        let busy = Connection::open(&server, &route()).await.unwrap_err();
        assert!(matches!(busy, NewsError::Busy(_)), "{busy:?}");
        assert!(!format!("{:?}", login("secret")).contains("secret"));
    }

    #[tokio::test]
    async fn an_untrusted_certificate_is_refused() {
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        let tls = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key.into())
            .unwrap();
        let news = FakeServer::start(Options {
            tls: Some(Arc::new(tls)),
            ..Options::default()
        })
        .await;
        let refused = Connection::open(&news.server(), &route())
            .await
            .unwrap_err();
        assert!(
            matches!(&refused, NewsError::Unreachable(why) if why.contains("no encrypted")),
            "{refused:?}"
        );

        // The same one, trusted.
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let trusting = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut route = route();
        route.tls = Arc::new(trusting);
        Connection::open(&news.server(), &route).await.unwrap();
    }

    #[tokio::test]
    async fn distrusts_what_servers_say() {
        let open = async |script| Connection::open(&scripted(script).await, &route()).await;
        for nonsense in [
            &b"HTTP/1.1 400 Bad Request\r\n"[..],
            b"\r\n",
            b"2\xc3\xa90 hi\r\n",
        ] {
            let e = open(nonsense).await.unwrap_err();
            assert!(matches!(e, NewsError::Confused(_)), "{e:?}");
        }
        let e = open(b"").await.unwrap_err();
        assert!(matches!(e, NewsError::Lost(_)), "{e:?}");
        let e = open(b"502 Closed for the day\x1b[31m\r\n")
            .await
            .unwrap_err();
        assert_eq!(e, NewsError::Refused("502 Closed for the day [31m".into()));

        let answer = async |script| {
            let mut c = open(script).await.unwrap();
            c.ask(&segment("a@b")).await.unwrap();
            c.answer(FREELY).await
        };
        assert_eq!(
            answer(b"200 hi\r\n222 0 <a@b>\r\nx\r\n..y\r\n.\r\n").await,
            Ok(Answer::Body(b"x\r\n.y\r\n".to_vec()))
        );
        assert_eq!(
            answer(b"200 hi\r\n222 0\r\n.\r\n").await,
            Ok(Answer::Body(Vec::new()))
        );
        let e = answer(b"200 hi\r\n222 0 <c@d>\r\nx\r\n.\r\n").await;
        assert!(matches!(e, Err(NewsError::Confused(_))), "{e:?}");
        let e = answer(b"200 hi\r\n222 0 <a@b>\r\nx\r\n").await;
        assert!(matches!(e, Err(NewsError::Lost(_))), "{e:?}");
        let e = answer(b"200 hi\r\n400 idle for too long\r\n").await;
        assert!(matches!(e, Err(NewsError::Lost(_))), "{e:?}");
    }

    #[tokio::test]
    async fn a_line_has_an_end() {
        let endless = Box::leak(vec![b'2'; 1 << 20].into_boxed_slice());
        let e = Connection::open(&scripted(endless).await, &route())
            .await
            .unwrap_err();
        assert_eq!(e, NewsError::Confused("a line is too long".into()));
    }

    #[tokio::test]
    async fn an_answer_given_up_on_ends_the_connection() {
        let news = FakeServer::start(Options {
            delay: Duration::from_secs(3600),
            ..Options::default()
        })
        .await;
        let mut c = Connection::open(&news.server(), &route()).await.unwrap();
        c.ask(&segment("a@b")).await.unwrap();
        c.ask(&segment("c@d")).await.unwrap();
        let soon = Duration::from_millis(50);
        assert!(timeout(soon, c.answer(FREELY)).await.is_err());
        let e = c.answer(FREELY).await.unwrap_err();
        assert!(matches!(e, NewsError::Lost(_)), "{e:?}");
    }
}
