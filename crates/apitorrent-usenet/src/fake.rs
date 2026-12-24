//! A news server for tests, and posts to put on it.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

use crate::nntp::Server;
use crate::nzb::Nzb;

/// Files, posted.
#[derive(Debug, Clone)]
pub struct Post {
    /// The NZB file.
    pub xml: String,
    /// The articles' bodies, by id.
    pub articles: HashMap<String, Vec<u8>>,
}

impl Post {
    pub fn nzb(&self) -> Nzb {
        Nzb::parse(self.xml.as_bytes()).expect("our own NZB file")
    }
}

/// Post `files`, with `size` bytes in each article. The id of the second article of the
/// first file is `0.2@news.example.com`.
pub fn post(files: &[(&str, &[u8])], size: usize) -> Post {
    let mut xml = String::from("<?xml version=\"1.0\"?>\n<nzb>\n");
    let mut articles = HashMap::new();
    for (file, (name, data)) in files.iter().enumerate() {
        let count = data.len().div_ceil(size);
        let _ = writeln!(
            xml,
            "<file subject=\"&quot;{}&quot; yEnc (1/{count})\"><segments>",
            quick_xml::escape::escape(*name)
        );
        for number in 1..=count {
            let from = (number - 1) * size;
            let body = encode(name, data, from, size.min(data.len() - from));
            let id = format!("{file}.{number}@news.example.com");
            let _ = writeln!(
                xml,
                "<segment bytes=\"{}\" number=\"{number}\">{id}</segment>",
                body.len()
            );
            articles.insert(id, body);
        }
        xml.push_str("</segments></file>\n");
    }
    xml.push_str("</nzb>\n");
    Post { xml, articles }
}

/// Encode `data[offset..][..len]` as one part of a file, as posters do.
pub fn encode(name: &str, data: &[u8], offset: usize, len: usize) -> Vec<u8> {
    let part = &data[offset..offset + len];
    let mut out = format!(
        "=ybegin part=1 line=128 size={} name={name}\r\n=ypart begin={} end={}\r\n",
        data.len(),
        offset + 1,
        offset + len
    )
    .into_bytes();
    encode_data(part, &mut out);
    let crc = crc32fast::hash(part);
    out.extend(format!("=yend size={len} part=1 pcrc32={crc:08X}\r\n").bytes());
    out
}

pub(crate) fn encode_data(data: &[u8], out: &mut Vec<u8>) {
    for line in data.chunks(128) {
        for byte in line {
            let byte = byte.wrapping_add(42);
            if matches!(byte, 0 | b'\n' | b'\r' | b'=') {
                out.extend([b'=', byte.wrapping_add(64)]);
            } else {
                out.push(byte);
            }
        }
        out.extend(b"\r\n");
    }
}

/// How a server behaves.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The user name and password it wants.
    pub login: Option<(String, String)>,
    /// How many connections it allows at once.
    pub connections: Option<usize>,
    pub tls: Option<Arc<rustls::ServerConfig>>,
    /// How long it thinks before it answers a request.
    pub delay: Duration,
    /// Hang up in the middle of every so many articles.
    pub hang_up_every: Option<usize>,
}

#[derive(Debug)]
struct State {
    options: Options,
    articles: Mutex<HashMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
    sent: AtomicUsize,
    open: AtomicUsize,
    most: AtomicUsize,
}

/// Stops when dropped.
#[derive(Debug)]
pub struct FakeServer {
    address: SocketAddr,
    state: Arc<State>,
    task: JoinHandle<()>,
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeServer {
    /// Start one on this machine only.
    pub async fn start(options: Options) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("its address");
        let state = Arc::new(State {
            options,
            articles: Mutex::default(),
            asked: Mutex::default(),
            sent: AtomicUsize::new(0),
            open: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
        });
        let serving = state.clone();
        let task = tokio::spawn(async move {
            // Dropped with this task, and its tasks with it.
            let mut open = JoinSet::new();
            while let Ok((tcp, _)) = listener.accept().await {
                let state = serving.clone();
                open.spawn(async move {
                    let _open = Open::count(&state);
                    match state.options.tls.clone() {
                        Some(tls) => {
                            let tls = tokio_rustls::TlsAcceptor::from(tls);
                            if let Ok(stream) = tls.accept(tcp).await {
                                let _ = serve(&state, stream).await;
                            }
                        }
                        None => {
                            let _ = serve(&state, tcp).await;
                        }
                    }
                });
            }
        });
        Self {
            address,
            state,
            task,
        }
    }

    /// Where it is, without a login.
    pub fn server(&self) -> Server {
        Server {
            host: self.address.ip().to_string(),
            port: self.address.port(),
            tls: self.state.options.tls.is_some(),
            login: None,
        }
    }

    pub fn add(&self, post: &Post) {
        let mut articles = self.state.articles.lock().expect("not poisoned");
        articles.extend(post.articles.clone());
    }

    /// Change an article, or remove it with `None`.
    pub fn set(&self, id: &str, body: Option<Vec<u8>>) {
        let mut articles = self.state.articles.lock().expect("not poisoned");
        match body {
            Some(body) => articles.insert(id.to_owned(), body),
            None => articles.remove(id),
        };
    }

    /// The ids it was asked for, in order.
    pub fn asked(&self) -> Vec<String> {
        self.state.asked.lock().expect("not poisoned").clone()
    }

    /// The most connections it had open at once.
    pub fn most_connections(&self) -> usize {
        self.state.most.load(Ordering::SeqCst)
    }
}

/// Counts a connection for as long as it is open.
struct Open(Arc<State>);

impl Open {
    fn count(state: &Arc<State>) -> Self {
        let now = state.open.fetch_add(1, Ordering::SeqCst) + 1;
        state.most.fetch_max(now, Ordering::SeqCst);
        Self(state.clone())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin>(state: &State, stream: S) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let options = &state.options;
    let open = state.open.load(Ordering::SeqCst);
    if options.connections.is_some_and(|most| open > most) {
        stream
            .write_all(b"502 Too many connections for this account\r\n")
            .await?;
        return stream.shutdown().await;
    }
    stream.write_all(b"200 A test server\r\n").await?;
    let mut user = String::new();
    let mut inside = options.login.is_none();
    let mut line = String::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let line = line.trim_end();
        let reply: Vec<u8> = if let Some(name) = line.strip_prefix("AUTHINFO USER ") {
            name.clone_into(&mut user);
            b"381 Go on\r\n".to_vec()
        } else if let Some(password) = line.strip_prefix("AUTHINFO PASS ") {
            inside = options
                .login
                .as_ref()
                .is_none_or(|(u, p)| (u.as_str(), p.as_str()) == (user.as_str(), password));
            if inside {
                b"281 Welcome\r\n".to_vec()
            } else {
                format!("481 bad password: {password}\r\n").into_bytes()
            }
        } else if line == "QUIT" {
            stream.write_all(b"205 Bye\r\n").await?;
            return stream.shutdown().await;
        } else if let Some(id) = line.strip_prefix("BODY ") {
            if inside {
                let id = id.trim_matches(['<', '>']);
                match article(state, id).await {
                    Ok(body) => body,
                    Err(half) => {
                        stream.write_all(&half).await?;
                        return stream.shutdown().await;
                    }
                }
            } else {
                b"480 Sign in first\r\n".to_vec()
            }
        } else {
            b"500 What?\r\n".to_vec()
        };
        stream.write_all(&reply).await?;
        stream.flush().await?;
    }
}

/// The answer to a request for an article, or half of it, to hang up after.
async fn article(state: &State, id: &str) -> Result<Vec<u8>, Vec<u8>> {
    {
        let mut asked = state.asked.lock().expect("not poisoned");
        asked.push(id.to_owned());
    }
    tokio::time::sleep(state.options.delay).await;
    let articles = state.articles.lock().expect("not poisoned");
    let Some(body) = articles.get(id) else {
        return Ok(b"430 No such article\r\n".to_vec());
    };
    let mut out = format!("222 0 <{id}>\r\n").into_bytes();
    for line in body.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b".") {
            out.push(b'.');
        }
        out.extend(line);
    }
    out.extend(b".\r\n");
    let sent = state.sent.fetch_add(1, Ordering::SeqCst) + 1;
    if state
        .options
        .hang_up_every
        .is_some_and(|n| sent.is_multiple_of(n))
    {
        out.truncate(out.len() / 2);
        return Err(out);
    }
    Ok(out)
}
