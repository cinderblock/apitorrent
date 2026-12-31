//! A media server for TVs on this machine, asked as a TV asks it.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, TokenPurpose, TokenScope};
use apitorrent_core::Core;
use apitorrent_server::{AuthMode, Leaving};
use apitorrent_types::media::{
    AddMediaServerRequest, MediaSettings, MediaShare, TvSettings, TvState,
};
use apitorrent_types::spaces::DEFAULT_SPACE;

use super::files::{Server, data};
use super::server_config;

pub const CONTENT: &str = "/content-directory/control";

pub fn loopback() -> String {
    let all = apitorrent_netif::interfaces();
    let own = all.into_iter().find(|i| i.loopback && i.up);
    own.expect("a loopback interface").name
}

pub async fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

pub fn everything() -> Vec<MediaShare> {
    vec![MediaShare {
        space: DEFAULT_SPACE,
        label: None,
    }]
}

pub async fn set(core: &Core, media: MediaSettings) {
    let mut s = core.settings();
    s.media = media;
    core.set_settings(s).await.unwrap();
}

/// A media server for TVs, on this machine only.
pub struct Tv {
    pub at: SocketAddr,
    stop: oneshot::Sender<Leaving>,
    pub task: tokio::task::JoinHandle<()>,
}

pub async fn state(core: &Core, wanted: TvState) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let now = core.media_status().await.unwrap().tvs;
        if now.state == wanted {
            return;
        }
        assert!(Instant::now() < until, "{now:?}, not {wanted:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl Tv {
    pub async fn start(core: &Core, shared: Vec<MediaShare>) -> Self {
        let port = free_port().await;
        let tvs = TvSettings {
            enabled: true,
            interface: loopback(),
            more_interfaces: Vec::new(),
            port,
            name: "Den & <TV>".into(),
            subtitles: true,
        };
        let media = MediaSettings {
            shared,
            tvs,
            ..core.settings().media
        };
        set(core, media).await;
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(apitorrent_server::serve_tvs(core.clone(), async move {
            stopped.await.unwrap_or(Leaving::ForGood)
        }));
        state(core, TvState::On).await;
        Self {
            at: (Ipv4Addr::LOCALHOST, port).into(),
            stop,
            task,
        }
    }

    pub async fn ask(&self, request: &str, body: &str) -> Answer {
        ask(self.at, request, body).await
    }

    pub async fn get(&self, path: &str) -> Answer {
        let host = self.at;
        self.ask(&format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n"), "")
            .await
    }

    pub async fn soap(&self, action: &str, arguments: &[(&str, &str)]) -> Answer {
        let arguments = arguments.iter().fold(String::new(), |all, (n, v)| {
            all + &format!("<{n}>{}</{n}>", apitorrent_dlna::escape(v))
        });
        let service = apitorrent_dlna::CONTENT_DIRECTORY;
        let body = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\">\
             <s:Body><u:{action} xmlns:u=\"{service}\">{arguments}</u:{action}></s:Body></s:Envelope>"
        );
        let head = format!(
            "POST {CONTENT} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/xml\r\n\
             SOAPAction: \"{service}#{action}\"\r\n",
            self.at
        );
        self.ask(&head, &body).await
    }

    /// What is in a folder: the document that lists it, unescaped.
    pub async fn browse(&self, id: &str) -> String {
        let r = self
            .soap(
                "Browse",
                &[
                    ("ObjectID", id),
                    ("BrowseFlag", "BrowseDirectChildren"),
                    ("Filter", "*"),
                    ("StartingIndex", "0"),
                    ("RequestedCount", "0"),
                    ("SortCriteria", ""),
                ],
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        unescaped(between(&r.text(), "<Result>", "</Result>"))
    }

    /// What a player finds: the document that lists it, unescaped, and how many there are in all.
    pub async fn find(&self, folder: &str, criteria: &str, from: u32) -> (String, String) {
        let r = self
            .soap(
                "Search",
                &[
                    ("ContainerID", folder),
                    ("SearchCriteria", criteria),
                    ("Filter", "*"),
                    ("StartingIndex", &from.to_string()),
                    ("RequestedCount", "10"),
                    ("SortCriteria", ""),
                ],
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        let text = r.text();
        let total = between(&text, "<TotalMatches>", "</TotalMatches>").to_owned();
        (unescaped(between(&text, "<Result>", "</Result>")), total)
    }

    pub async fn stop(self) {
        self.leave(Leaving::ForGood).await;
    }

    pub async fn leave(self, leaving: Leaving) {
        self.stop.send(leaving).unwrap();
        self.task.await.unwrap();
    }
}

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> &str {
        let named = |l: &&str| {
            l.split_once(':')
                .is_some_and(|(n, _)| n.eq_ignore_ascii_case(name))
        };
        let line = self.head.lines().find(named).unwrap_or_default();
        line.split_once(':').map_or("", |(_, v)| v.trim())
    }
}

pub async fn ask(at: SocketAddr, request: &str, body: &str) -> Answer {
    let mut c = TcpStream::connect(at).await.unwrap();
    let length = if body.is_empty() {
        String::new()
    } else {
        format!("Content-Length: {}\r\n", body.len())
    };
    let all = format!("{request}{length}Connection: close\r\n\r\n{body}");
    c.write_all(all.as_bytes()).await.unwrap();
    let mut got = Vec::new();
    // A server that refuses may hang up before it has read everything.
    let _ = c.read_to_end(&mut got).await;
    let end = got
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    let head = String::from_utf8(got[..end].to_vec()).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Answer {
        status,
        head,
        body: got.split_off(end + 4),
    }
}

pub fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, rest) = text.split_once(start).expect(start);
    rest.split_once(end).expect(end).0
}

pub fn unescaped(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The `n`th value of an attribute in a list.
pub fn attribute<'a>(list: &'a str, name: &str, n: usize) -> &'a str {
    let start = format!(" {name}=\"");
    let found = list.split(&start).nth(n + 1).expect(name);
    found.split('"').next().unwrap()
}

/// The id of the folder in a list that is called `title`.
pub fn folder<'a>(list: &'a str, title: &str) -> &'a str {
    let title = format!("<dc:title>{title}</dc:title>");
    let (before, _) = list.split_once(&title).expect(&title);
    let (_, id) = before.rsplit_once("<container id=\"").expect(&title);
    id.split('"').next().unwrap()
}

/// Paths of the files in a list.
pub fn paths(list: &str) -> Vec<String> {
    list.match_indices("</res>")
        .filter_map(|(end, _)| list[..end].rsplit_once(">http://"))
        .map(|(_, url)| url[url.find('/').unwrap()..].to_owned())
        .collect()
}

pub fn films() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("Tom & Jerry.mkv", data(300_000, 1)),
        (
            "Tom & Jerry.en.srt",
            b"1\n00:00:01,000 --> 00:00:02,000\nHi\n".to_vec(),
        ),
        ("cover.jpg", data(5000, 2)),
        ("readme.nfo", b"secret".to_vec()),
    ]
}

/// The API of a server, over a connection of its own.
pub async fn listening(s: &Server) -> (String, oneshot::Sender<()>) {
    let config = server_config(AuthMode::Enabled(s.auth.auth.clone()));
    let server = apitorrent_server::Server::bind(s.core.clone(), config, None)
        .await
        .unwrap();
    let url = format!("http://{}", server.addresses().await[0]);
    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(server.run(async move {
        let _ = stopped.await;
    }));
    (url, stop)
}

pub fn media_token(s: &Server) -> String {
    let req = CreateTokenRequest {
        name: "home".into(),
        scope: TokenScope::Full,
        purpose: TokenPurpose::Media,
        expires_in_days: None,
    };
    let auth = &s.auth.auth;
    let made = auth.create_token_in(&s.admin(), DEFAULT_SPACE, &req, &ClientMeta::default());
    made.unwrap().token
}

pub fn other(name: &str, url: &str, token: &str) -> AddMediaServerRequest {
    AddMediaServerRequest {
        name: name.into(),
        url: url.into(),
        token: token.into(),
        pairing_code: None,
        proxy: None,
    }
}
