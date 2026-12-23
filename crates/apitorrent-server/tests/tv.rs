//! The media server for TVs, as a TV sees it: found by multicast, asked over SOAP, played over
//! HTTP. And the media of another apitorrent server in it.
//!
//! All of it stays on this machine: the network interface it is turned on for is the loopback
//! one, and multicast sent there doesn't leave it.

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::oneshot;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, TokenPurpose, TokenScope};
use apitorrent_core::Core;
use apitorrent_server::AuthMode;
use apitorrent_types::media::{
    AddMediaServerRequest, MediaKind, MediaPage, MediaSettings, MediaShare, TvSettings, TvState,
};
use apitorrent_types::spaces::DEFAULT_SPACE;

use common::files::*;
use common::{Req, send, server_config};

const CONTENT: &str = "/content-directory/control";

fn loopback() -> String {
    let all = apitorrent_netif::interfaces();
    let own = all.into_iter().find(|i| i.loopback && i.up);
    own.expect("a loopback interface").name
}

async fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

fn everything() -> Vec<MediaShare> {
    vec![MediaShare {
        space: DEFAULT_SPACE,
        label: None,
    }]
}

async fn set(core: &Core, media: MediaSettings) {
    let mut s = core.settings();
    s.media = media;
    core.set_settings(s).await.unwrap();
}

/// A media server for TVs, on this machine only.
struct Tv {
    at: SocketAddr,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

async fn state(core: &Core, wanted: TvState) {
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
    async fn start(core: &Core, shared: Vec<MediaShare>) -> Self {
        let port = free_port().await;
        let tvs = TvSettings {
            enabled: true,
            interface: loopback(),
            port,
            name: "Den & <TV>".into(),
        };
        set(core, MediaSettings { shared, tvs }).await;
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(apitorrent_server::serve_tvs(core.clone(), async move {
            let _ = stopped.await;
        }));
        state(core, TvState::On).await;
        Self {
            at: (Ipv4Addr::LOCALHOST, port).into(),
            stop,
            task,
        }
    }

    async fn ask(&self, request: &str, body: &str) -> Answer {
        ask(self.at, request, body).await
    }

    async fn get(&self, path: &str) -> Answer {
        let host = self.at;
        self.ask(&format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n"), "")
            .await
    }

    async fn soap(&self, action: &str, arguments: &[(&str, &str)]) -> Answer {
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
    async fn browse(&self, id: &str) -> String {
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

    async fn stop(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
    }
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn header(&self, name: &str) -> &str {
        let named = |l: &&str| {
            l.split_once(':')
                .is_some_and(|(n, _)| n.eq_ignore_ascii_case(name))
        };
        let line = self.head.lines().find(named).unwrap_or_default();
        line.split_once(':').map_or("", |(_, v)| v.trim())
    }
}

async fn ask(at: SocketAddr, request: &str, body: &str) -> Answer {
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

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, rest) = text.split_once(start).expect(start);
    rest.split_once(end).expect(end).0
}

fn unescaped(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The `n`th value of an attribute in a list.
fn attribute<'a>(list: &'a str, name: &str, n: usize) -> &'a str {
    let start = format!(" {name}=\"");
    let found = list.split(&start).nth(n + 1).expect(name);
    found.split('"').next().unwrap()
}

/// Paths of the files in a list.
fn paths(list: &str) -> Vec<String> {
    list.match_indices("</res>")
        .filter_map(|(end, _)| list[..end].rsplit_once(">http://"))
        .map(|(_, url)| url[url.find('/').unwrap()..].to_owned())
        .collect()
}

fn films() -> Vec<(&'static str, Vec<u8>)> {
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

/// What came to a player that searched the network for `target`, from the server at `at`.
async fn search(target: &str, at: SocketAddr) -> Vec<String> {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let s = socket2::SockRef::from(&socket);
    s.set_multicast_if_v4(&Ipv4Addr::LOCALHOST).unwrap();
    s.set_multicast_loop_v4(true).unwrap();
    let request = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\n\
         ST: {target}\r\n\r\n"
    );
    let to = (apitorrent_dlna::ssdp::GROUP, apitorrent_dlna::ssdp::PORT);
    socket.send_to(request.as_bytes(), to).await.unwrap();
    let mut heard = Vec::new();
    let mut buf = [0; 2048];
    let until = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Ok((n, _))) = tokio::time::timeout_at(until, socket.recv_from(&mut buf)).await {
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        // Other tests may have theirs on this machine at the same time.
        if text.contains(&at.to_string()) {
            heard.push(text);
        }
    }
    heard
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tv_finds_browses_and_plays() {
    let files = films();
    let (s, id) = Server::with(&files).await;
    let tv = Tv::start(&s.core, everything()).await;

    let found = search(apitorrent_dlna::DEVICE, tv.at).await;
    assert_eq!(found.len(), 1, "{found:?}");
    let location = format!("LOCATION: http://{}/device.xml", tv.at);
    assert!(found[0].contains(&location), "{}", found[0]);
    assert_eq!(search("ssdp:all", tv.at).await.len(), 5);
    let router = "urn:schemas-upnp-org:device:InternetGatewayDevice:1";
    assert!(search(router, tv.at).await.is_empty());

    let device = tv.get("/device.xml").await;
    assert_eq!(device.status, 200);
    assert!(device.text().contains("Den &amp; &lt;TV&gt;"));
    for path in [
        "/content-directory.xml",
        "/connection-manager.xml",
        "/icon.png",
    ] {
        assert_eq!(tv.get(path).await.status, 200, "{path}");
    }

    // The space, the torrent, its files.
    let top = tv.browse("0").await;
    let folder = attribute(&top, "id", 0).to_owned();
    let torrents = tv.browse(&folder).await;
    assert!(torrents.contains("<dc:title>pack</dc:title>"), "{torrents}");
    let list = tv.browse(attribute(&torrents, "id", 0)).await;
    assert!(
        list.contains("<dc:title>Tom &amp; Jerry</dc:title>"),
        "{list}"
    );
    assert!(list.contains("<dc:title>cover</dc:title>"));
    for secret in ["readme", id.as_str(), "downloads", "srt</dc:title>"] {
        assert!(
            !format!("{top}{torrents}{list}").contains(secret),
            "{secret}"
        );
    }

    let paths = paths(&list);
    let [cover, film, subtitles] = &paths[..] else {
        panic!("{paths:?}");
    };
    let r = tv.get(film).await;
    assert_eq!(r.status, 200);
    assert!(r.body == files[0].1);
    assert_eq!(r.header("content-type"), "video/x-matroska");
    assert_eq!(r.header("transferMode.dlna.org"), "Streaming");
    assert!(
        r.header("contentFeatures.dlna.org")
            .contains("DLNA.ORG_OP=01")
    );
    assert_eq!(r.header("content-disposition"), "");
    let part = format!(
        "GET {film} HTTP/1.1\r\nHost: {}\r\nRange: bytes=1000-1999\r\ngetCaptionInfo.sec: 1\r\n",
        tv.at
    );
    let r = tv.ask(&part, "").await;
    assert_eq!(r.status, 206);
    assert!(r.body == files[0].1[1000..2000]);
    assert_eq!(r.header("content-range"), "bytes 1000-1999/300000");
    assert!(r.header("captioninfo.sec").ends_with(subtitles.as_str()));
    let head = format!("HEAD {film} HTTP/1.1\r\nHost: {}\r\n", tv.at);
    let r = tv.ask(&head, "").await;
    assert_eq!((r.status, r.header("content-length")), (200, "300000"));
    assert!(tv.get(subtitles).await.body == files[1].1);
    let r = tv.get(cover).await;
    assert_eq!(r.header("content-type"), "image/jpeg");
    assert!(r.body == files[2].1);

    let r = tv
        .soap(
            "Search",
            &[
                ("ContainerID", "0"),
                (
                    "SearchCriteria",
                    r#"upnp:class derivedfrom "object.item.videoItem""#,
                ),
                ("Filter", "*"),
                ("StartingIndex", "0"),
                ("RequestedCount", "10"),
                ("SortCriteria", ""),
            ],
        )
        .await;
    assert!(r.text().contains("<TotalMatches>1</TotalMatches>"));

    let at = tv.at;
    tv.stop().await;
    assert!(TcpStream::connect(at).await.is_err());
    assert!(search("ssdp:all", at).await.is_empty());
}

/// Nothing else of the server is there, and nothing for a website.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_has_only_the_media_and_only_for_the_network() {
    let (s, _) = Server::with(&films()).await;
    let tv = Tv::start(&s.core, everything()).await;
    for path in [
        "/",
        "/health",
        "/metrics",
        "/api/v1/info",
        "/api/v1/torrents",
        "/api/v1/media/shared",
        "/media",
        "/media/0/file.mkv",
        "/media/..%2f..%2fdata/file.mkv",
        "/media/~x~y/file.mkv",
    ] {
        assert_eq!(tv.get(path).await.status, 404, "{path}");
    }
    // A website that points its name at this address.
    for host in [
        "evil.example",
        "evil.example:8743",
        "127.0.0.1",
        "localhost",
    ] {
        let r = format!("GET /device.xml HTTP/1.1\r\nHost: {host}\r\n");
        assert_eq!(tv.ask(&r, "").await.status, 403, "{host}");
    }
    let old = tv.ask("GET /device.xml HTTP/1.0\r\n", "").await;
    assert_eq!(old.status, 200);
    // A page in a browser.
    let r = format!(
        "POST {CONTENT} HTTP/1.1\r\nHost: {}\r\nOrigin: https://evil.example\r\n",
        tv.at
    );
    assert_eq!(tv.ask(&r, "<x/>").await.status, 403);
    let r = format!("POST {CONTENT} HTTP/1.1\r\nHost: {}\r\n", tv.at);
    assert_eq!(tv.ask(&r, "<x/>").await.status, 400);
    assert_eq!(tv.ask(&r, &"x".repeat(70_000)).await.status, 413);

    for (action, arguments, code) in [
        ("Destroy", vec![], "401"),
        ("Browse", vec![("ObjectID", "0")], "402"),
        (
            "Browse",
            vec![("ObjectID", "nope"), ("BrowseFlag", "BrowseMetadata")],
            "701",
        ),
    ] {
        let r = tv.soap(action, &arguments).await;
        assert_eq!(r.status, 500);
        let code = format!("<errorCode>{code}</errorCode>");
        assert!(r.text().contains(&code), "{}", r.text());
    }
    tv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_is_off_until_it_is_turned_on_and_shares_what_is_chosen() {
    let (s, id) = Server::with(&films()).await;
    let fresh = s.core.settings().media;
    assert_eq!(fresh, MediaSettings::default());
    assert!(!fresh.tvs.enabled && fresh.shared.is_empty());

    // On, with nothing chosen.
    let tv = Tv::start(&s.core, Vec::new()).await;
    assert!(!tv.browse("0").await.contains("<container"));

    // A label nothing has, then the torrent gets it.
    let mut media = s.core.settings().media;
    media.shared = vec![MediaShare {
        space: DEFAULT_SPACE,
        label: Some("tv".into()),
    }];
    set(&s.core, media.clone()).await;
    let top = tv.browse("0").await;
    assert!(top.contains("<dc:title>tv</dc:title>"), "{top}");
    let folder = attribute(&top, "id", 0).to_owned();
    assert!(!tv.browse(&folder).await.contains("pack"));
    s.put(
        &format!("/torrents/{id}/label"),
        &serde_json::json!({ "label": "tv" }),
    )
    .await;
    let until = Instant::now() + Duration::from_secs(20);
    let list = loop {
        let list = tv.browse(&folder).await;
        if list.contains("pack") {
            break list;
        }
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let film = paths(&tv.browse(attribute(&list, "id", 0)).await)[0].clone();
    assert_eq!(tv.get(&film).await.status, 200);

    // No longer shared: gone at once, also for whoever kept the address.
    media.shared.clear();
    set(&s.core, media.clone()).await;
    assert_eq!(tv.get(&film).await.status, 404);

    // Turned off, nothing listens.
    media.tvs.enabled = false;
    set(&s.core, media.clone()).await;
    state(&s.core, TvState::Off).await;
    assert!(TcpStream::connect(tv.at).await.is_err());

    // An interface that isn't there, and a port someone else has.
    media.tvs.enabled = true;
    media.tvs.interface = "no such interface".into();
    set(&s.core, media.clone()).await;
    state(&s.core, TvState::NoNetwork).await;
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    media.tvs.interface = loopback();
    media.tvs.port = taken.local_addr().unwrap().port();
    set(&s.core, media).await;
    state(&s.core, TvState::Failed).await;
    assert!(s.core.media_status().await.unwrap().tvs.problem.is_some());
    drop(taken);
    state(&s.core, TvState::On).await;
    tv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_player_hears_of_changes() {
    let (s, _) = Server::with(&films()).await;
    let tv = Tv::start(&s.core, everything()).await;
    let player = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = player.local_addr().unwrap();
    let subscribe = |more: &str| {
        format!(
            "SUBSCRIBE /content-directory/events HTTP/1.1\r\nHost: {}\r\n{more}",
            tv.at
        )
    };
    let elsewhere = subscribe("CALLBACK: <http://192.0.2.1:80/x>\r\nNT: upnp:event\r\n");
    assert_eq!(tv.ask(&elsewhere, "").await.status, 412);
    let r = subscribe(&format!(
        "CALLBACK: <http://{at}/events>\r\nNT: upnp:event\r\nTIMEOUT: Second-300\r\n"
    ));
    let r = tv.ask(&r, "").await;
    assert_eq!((r.status, r.header("timeout")), (200, "Second-300"));
    let sid = r.header("sid").to_owned();

    let (mut c, _) = tokio::time::timeout(Duration::from_secs(10), player.accept())
        .await
        .unwrap()
        .unwrap();
    let mut got = vec![0; 4096];
    let mut n = 0;
    while !got[..n].windows(16).any(|w| w == b"</e:propertyset>") {
        let read = c.read(&mut got[n..]).await.unwrap();
        assert!(read > 0);
        n += read;
    }
    c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
        .await
        .unwrap();
    let event = String::from_utf8_lossy(&got[..n]).into_owned();
    assert!(event.starts_with("NOTIFY /events HTTP/1.1\r\n"), "{event}");
    assert!(event.contains(&format!("SID: {sid}\r\nSEQ: 0\r\n")));
    assert!(event.contains("<SystemUpdateID>"));

    let renew = subscribe(&format!("SID: {sid}\r\n"));
    assert_eq!(tv.ask(&renew, "").await.status, 200);
    let end = renew.replace("SUBSCRIBE", "UNSUBSCRIBE");
    assert_eq!(tv.ask(&end, "").await.status, 200);
    assert_eq!(tv.ask(&renew, "").await.status, 412);
    tv.stop().await;
}

/// The API of a server, over a connection of its own.
async fn listening(s: &Server) -> (String, oneshot::Sender<()>) {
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

fn media_token(s: &Server) -> String {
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

fn other(name: &str, url: &str, token: &str) -> AddMediaServerRequest {
    AddMediaServerRequest {
        name: name.into(),
        url: url.into(),
        token: token.into(),
        pairing_code: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_for_media_reads_media_and_nothing_else() {
    let files = films();
    let (s, id) = Server::with(&files).await;
    let token = media_token(&s);
    let get = |path: String| send(&s.app, Req::get(format!("/api/v1{path}")).bearer(&token));

    let nothing: MediaPage = get("/media/shared".into()).await.typed();
    assert_eq!(nothing, MediaPage::default());
    let media = MediaSettings {
        shared: everything(),
        ..MediaSettings::default()
    };
    set(&s.core, media).await;

    let find = "/media/shared?search=upnp%3Aclass%20derivedfrom%20%22object.item.videoItem%22";
    let page: MediaPage = get(find.into()).await.typed();
    let [film] = &page.entries[..] else {
        panic!("{page:?}");
    };
    assert_eq!((film.kind, &*film.title), (MediaKind::Video, "Tom & Jerry"));
    assert!(!film.id.contains(&id));
    let r = get(format!("/media/shared/{}", film.id)).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = get(format!("/media/shared/{}/content", film.id)).await;
    assert!(r.status == StatusCode::OK && r.body == files[0].1);
    assert_eq!(header(&r, "content-type"), "video/x-matroska");
    assert_eq!(get("/media/shared?search=x".into()).await.status, 400);
    assert_eq!(get("/media/shared/nope".into()).await.status, 404);

    for path in [
        "/torrents".to_owned(),
        "/settings".to_owned(),
        "/media/status".to_owned(),
        "/spaces".to_owned(),
        format!("/torrents/{id}/files/0/content"),
    ] {
        let r = get(path.clone()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(r.code(), "token_purpose");
    }
    // A token that can do more isn't taken here, so that nobody hands one out.
    let r = send(&s.app, Req::get("/api/v1/media/shared").bearer(&s.token)).await;
    assert_eq!(
        (r.status, &*r.code()),
        (StatusCode::FORBIDDEN, "token_purpose")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_media_of_another_server() {
    let files = films();
    let (seedbox, _) = Server::with(&files).await;
    let shared = MediaSettings {
        shared: everything(),
        ..MediaSettings::default()
    };
    set(&seedbox.core, shared).await;
    let (url, stop_seedbox) = listening(&seedbox).await;
    let token = media_token(&seedbox);

    let home = Server::new().await;
    let refused = home.core.add_media_server(other("x", &url, "wrong")).await;
    assert!(refused.unwrap_err().to_string().contains("token"));
    // One with more rights than it needs.
    let refused = home
        .core
        .add_media_server(other("x", &url, &seedbox.token))
        .await;
    assert!(refused.is_err());
    // Plain HTTP across a network.
    let refused = home
        .core
        .add_media_server(other("x", "http://192.0.2.1", &token))
        .await;
    assert!(refused.is_err());

    let r = home
        .post(
            "/media/servers",
            &serde_json::json!({ "name": "Seedbox", "url": url, "token": token }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert!(!String::from_utf8_lossy(&r.body).contains(&token));
    let added = r.json()["id"].as_str().unwrap().to_owned();
    let r = send(
        &home.app,
        Req::get("/api/v1/media/status").bearer(&home.token),
    )
    .await;
    assert!(!String::from_utf8_lossy(&r.body).contains(&token));
    assert_eq!(r.json()["servers"][0]["name"], "Seedbox");

    // They show each other.
    let (home_url, _stop_home) = listening(&home).await;
    let back = other("Home", &home_url, &media_token(&home));
    seedbox.core.add_media_server(back).await.unwrap();

    let tv = Tv::start(&home.core, everything()).await;
    let top = tv.browse("0").await;
    assert!(top.contains("<dc:title>Seedbox</dc:title>"), "{top}");
    let there = tv.browse(&format!("~{added}")).await;
    // What the seedbox shares itself, and not what it shows of others.
    assert_eq!(there.matches("<container").count(), 1, "{there}");
    let torrents = tv.browse(attribute(&there, "id", 0)).await;
    let list = tv.browse(attribute(&torrents, "id", 0)).await;
    let paths = paths(&list);
    let [_, film, subtitles] = &paths[..] else {
        panic!("{paths:?}");
    };
    let r = tv.get(film).await;
    assert_eq!(r.status, 200);
    assert!(r.body == files[0].1);
    assert_eq!(r.header("content-type"), "video/x-matroska");
    let part = format!(
        "GET {film} HTTP/1.1\r\nHost: {}\r\nRange: bytes=299990-\r\n",
        tv.at
    );
    let r = tv.ask(&part, "").await;
    assert_eq!((r.status, r.body.len()), (206, 10));
    assert_eq!(r.header("content-range"), "bytes 299990-299999/300000");
    assert!(tv.get(subtitles).await.body == files[1].1);

    // It goes away: the rest is as quick as ever.
    stop_seedbox.send(()).unwrap();
    drop(seedbox);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    assert!(tv.browse("0").await.contains("Seedbox"));
    assert!(started.elapsed() < Duration::from_secs(1));

    home.core.remove_media_server(&added).await.unwrap();
    assert!(!tv.browse("0").await.contains("Seedbox"));
    assert_eq!(tv.get(film).await.status, 404);
    tv.stop().await;
}

/// A deleted space's number goes to the next one, which chose to share nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_space_shares_nothing() {
    let s = Server::new().await;
    let (space, _) = s.space("films").await;
    let shared = vec![MediaShare { space, label: None }];
    let media = MediaSettings {
        shared,
        ..MediaSettings::default()
    };
    set(&s.core, media.clone()).await;
    s.core.delete_space(space).await.unwrap();
    assert!(s.core.settings().media.shared.is_empty());
    let mut settings = s.core.settings();
    settings.media = media;
    assert!(s.core.set_settings(settings).await.is_err());
}
