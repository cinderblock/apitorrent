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

use apitorrent_types::media::{
    MediaFolder, MediaKind, MediaPage, MediaSettings, MediaShare, TvState,
};
use apitorrent_types::spaces::DEFAULT_SPACE;

use common::files::*;
use common::tv::*;
use common::{Req, send};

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
    let torrents = tv.browse(folder(&top, "Default")).await;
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
    // Each goes by its own name.
    assert!(cover.ends_with("/cover.jpg"), "{cover}");
    assert!(film.ends_with("/Tom%20%26%20Jerry.mkv"), "{film}");
    assert!(
        subtitles.ends_with("/Tom%20%26%20Jerry.en.srt"),
        "{subtitles}"
    );
    subtitles_are_next_to(&tv, film, &files).await;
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

    // The same film, sorted.
    let sorted = tv.browse(folder(&top, "Movies")).await;
    assert!(sorted.contains("<dc:title>Tom &amp; Jerry</dc:title>"));
    let again = common::tv::paths(&sorted);
    assert_ne!(&again[0], film);
    assert!(tv.get(&again[0]).await.body == files[0].1);
    assert_eq!(&again[1], subtitles);

    let films = r#"upnp:class derivedfrom "object.item.videoItem""#;
    assert_eq!(tv.find("0", films, 0).await.1, "1");
    let named = r#"dc:title contains "tom and jerry""#;
    assert_eq!(tv.find("0", named, 0).await.1, "1");

    // Without subtitles nothing says that there are any, and nobody gets them.
    let before = s.core.media_version().await;
    let mut media = s.core.settings().media;
    media.tvs.subtitles = false;
    set(&s.core, media).await;
    assert_ne!(s.core.media_version().await, before);
    let list = tv.browse(attribute(&torrents, "id", 0)).await;
    assert!(!list.contains("srt"), "{list}");
    assert_eq!(common::tv::paths(&list), [cover.as_str(), film.as_str()]);
    let guess = film.replace(".mkv", ".srt");
    for path in [subtitles, &guess] {
        assert_eq!(tv.get(path).await.status, 404, "{path}");
    }
    let r = tv.ask(&part, "").await;
    assert_eq!((r.status, r.header("captioninfo.sec")), (206, ""));

    let at = tv.at;
    tv.stop().await;
    assert!(TcpStream::connect(at).await.is_err());
    assert!(search("ssdp:all", at).await.is_empty());
}

/// What a player finds that looks around a film by its address.
async fn subtitles_are_next_to(tv: &Tv, film: &str, files: &[(&str, Vec<u8>)]) {
    let (folder, _) = film.rsplit_once('/').unwrap();
    let get = |name: &'static str| async move { tv.get(&format!("{folder}/{name}")).await };
    for name in ["Tom%20%26%20Jerry.srt", "Tom%20%26%20Jerry.en.srt"] {
        let r = get(name).await;
        assert_eq!(
            (r.status, r.header("content-type")),
            (200, "text/srt"),
            "{name}"
        );
        assert!(r.body == files[1].1, "{name}");
    }
    // As films were called in their addresses before.
    assert!(get("file.mkv").await.body == files[0].1);
    for name in [
        "",
        "Tom%20%26%20Jerry",
        "Tom%20%26%20Jerry.vtt",
        "Tom%20%26%20Jerry.de.srt",
        "Tom%20%26%20Jerry.jpg",
        "cover.jpg",
        "readme.nfo",
        "..%2fcover.jpg",
    ] {
        assert_eq!(get(name).await.status, 404, "{name}");
    }
}

/// Nothing else of the server is there, and nothing for a website.
/// A TV that hears that the server goes may stop what plays, so it isn't said before a restart.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_says_goodbye_unless_it_is_back_soon() {
    use apitorrent_server::Leaving;
    let s = Server::new().await;
    for (leaving, said) in [(Leaving::BackSoon, false), (Leaving::ForGood, true)] {
        let tv = Tv::start(&s.core, everything()).await;
        let id = s.core.media_identity().await.unwrap().device;
        let group = apitorrent_dlna::ssdp::GROUP;
        let hears = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM.nonblocking(),
            None,
        )
        .unwrap();
        hears.set_reuse_address(true).unwrap();
        let on = SocketAddr::from((group, apitorrent_dlna::ssdp::PORT));
        hears.bind(&on.into()).unwrap();
        hears
            .join_multicast_v4(&group, &Ipv4Addr::LOCALHOST)
            .unwrap();
        let hears = UdpSocket::from_std(hears.into()).unwrap();
        tv.leave(leaving).await;
        let mut buf = [0; 2048];
        let goodbye = async {
            loop {
                let (n, _) = hears.recv_from(&mut buf).await.unwrap();
                let text = String::from_utf8_lossy(&buf[..n]);
                if text.contains("ssdp:byebye") && text.contains(&id) {
                    return;
                }
            }
        };
        let heard = tokio::time::timeout(Duration::from_secs(1), goodbye).await;
        assert_eq!(heard.is_ok(), said, "{leaving:?}");
    }
}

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

    // One network that isn't there doesn't keep it from another.
    let mut media = s.core.settings().media;
    media.tvs.interface = "no such interface".into();
    media.tvs.more_interfaces = vec![loopback()];
    let at = SocketAddr::from(([127, 0, 0, 1], media.tvs.port));
    set(&s.core, media.clone()).await;
    state(&s.core, TvState::NoNetwork).await;
    let networks = s.core.media_status().await.unwrap().tvs.networks;
    let states: Vec<_> = networks.iter().map(|n| n.state).collect();
    assert_eq!(states, [TvState::NoNetwork, TvState::On]);
    assert_eq!(networks[1].address, Some(at.to_string()));
    assert!(TcpStream::connect(at).await.is_ok());

    // Without the first, the second goes on.
    media.tvs.interface = String::new();
    set(&s.core, media).await;
    state(&s.core, TvState::On).await;
    assert_eq!(s.core.media_status().await.unwrap().tvs.networks.len(), 1);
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
    // It is all there is: its folders are at the top.
    let top = tv.browse("0").await;
    assert!(!top.contains("Seedbox"), "{top}");
    // Movies, what is new of them, and the space.
    assert_eq!(top.matches(r#"parentID="0""#).count(), 3, "{top}");
    let movies = folder(&top, "Movies");
    let metadata = [
        ("ObjectID", movies),
        ("BrowseFlag", "BrowseMetadata"),
        ("Filter", "*"),
        ("StartingIndex", "0"),
        ("RequestedCount", "0"),
        ("SortCriteria", ""),
    ];
    let itself = tv.soap("Browse", &metadata).await.text();
    assert!(unescaped(&itself).contains(r#"parentID="0""#), "{itself}");
    let mut of_the_top = metadata;
    of_the_top[0].1 = "0";
    let itself = unescaped(&tv.soap("Browse", &of_the_top).await.text());
    assert!(itself.contains(r#"childCount="3""#), "{itself}");

    // Next to another server, each has a folder.
    let second = other("Second", &url, &token);
    let second = home.core.add_media_server(second).await.unwrap().id;
    let top = tv.browse("0").await;
    for name in ["Seedbox", "Second"] {
        assert!(
            top.contains(&format!("<dc:title>{name}</dc:title>")),
            "{top}"
        );
    }
    home.core.remove_media_server(&second).await.unwrap();
    let there = tv.browse(&format!("~{added}")).await;
    // What the seedbox shares itself, and not what it shows of others.
    assert_eq!(there.matches("<container").count(), 3, "{there}");
    let torrents = tv.browse(folder(&there, "Default")).await;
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
    // Names come along from the other server.
    assert!(film.ends_with("/Tom%20%26%20Jerry.mkv"), "{film}");
    subtitles_are_next_to(&tv, film, &files).await;

    // A search from the top finds it, and a server's own folder too.
    let named = r#"dc:title contains "jerry""#;
    for from in ["0", &format!("~{added}")] {
        let (found, total) = tv.find(from, named, 0).await;
        assert_eq!(total, "1");
        assert!(tv.get(&common::tv::paths(&found)[0]).await.body == files[0].1);
        let (none, total) = tv.find(from, named, 1).await;
        assert!(total == "1" && !none.contains("<item"));
    }

    // It goes away.
    stop_seedbox.send(()).unwrap();
    drop(seedbox);
    tokio::time::sleep(Duration::from_millis(300)).await;
    // What was just listed is still good.
    assert!(tv.browse("0").await.contains("Movies"));
    // Anything else can't be had: its folder says which server is missing.
    let mut two = metadata;
    (two[0].1, two[1].1, two[4].1) = ("0", "BrowseDirectChildren", "2");
    let top = unescaped(&tv.soap("Browse", &two).await.text());
    assert!(top.contains("<dc:title>Seedbox</dc:title>"), "{top}");
    // Whoever found that out waited for it: Windows takes two seconds to say that nothing listens
    // at a port. From then on it is left alone, and the rest is as quick as ever.
    let started = Instant::now();
    let top = unescaped(&tv.soap("Browse", &two).await.text());
    assert!(top.contains("<dc:title>Seedbox</dc:title>"), "{top}");
    assert!(started.elapsed() < Duration::from_secs(1));
    let other = r#"dc:title contains "spike""#;
    assert_eq!(tv.find("0", other, 0).await.1, "0");

    home.core.remove_media_server(&added).await.unwrap();
    assert!(!tv.browse("0").await.contains("Seedbox"));
    assert_eq!(tv.get(film).await.status, 404);
    tv.stop().await;
}

/// Films on the disk that belong to no torrent, next to one that does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_is_shared() {
    let (s, _) = Server::with(&films()).await;
    let folder = s.root.path().join("downloads");
    let film = data(200_000, 9);
    for (path, bytes) in [
        ("more/Alps.2020.1080p/alps.mkv", &film[..]),
        ("more/Lake.2019.1080p/lake.mkv", b"lake"),
        ("more/notes.txt", b"secret"),
    ] {
        let at = folder.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }
    let shared = |space| MediaFolder {
        path: folder.to_str().unwrap().to_owned(),
        space,
    };
    let mut media = s.core.settings().media;
    media.folders = vec![shared(DEFAULT_SPACE)];
    set(&s.core, media.clone()).await;
    let tv = Tv::start(&s.core, Vec::new()).await;

    // The torrent's own film isn't in it: the torrents aren't shared.
    let top = tv.browse("0").await;
    let movies = tv.browse(crate::folder(&top, "Movies")).await;
    assert!(
        movies.contains("<dc:title>Alps (2020)</dc:title>"),
        "{movies}"
    );
    assert!(movies.contains("<dc:title>Lake (2019)</dc:title>"));
    assert_eq!(movies.matches("<dc:title>").count(), 2, "{movies}");
    let below = tv.browse(crate::folder(&top, "downloads")).await;
    assert!(below.contains("<dc:title>more</dc:title>"), "{below}");
    assert!(!below.contains("pack"), "{below}");
    let more = tv.browse(attribute(&below, "id", 0)).await;
    assert!(more.contains("Alps 2020 1080p"), "{more}");
    let root = s.root.path().to_str().unwrap();
    assert!(!format!("{top}{movies}{below}{more}").contains(root));

    // It plays, whole and in part.
    let path = paths(&movies)[0].clone();
    assert!(tv.get(&path).await.body == film);
    let part = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nRange: bytes=199000-\r\n",
        tv.at
    );
    let r = tv.ask(&part, "").await;
    assert_eq!(r.status, 206);
    assert!(r.body == film[199_000..]);
    let status = s.core.media_status().await.unwrap().folders;
    assert_eq!((status.len(), &status[0].problem), (1, &None));
    // The two films, and the torrent's film and picture.
    assert_eq!(status[0].files, Some(4));

    // With the torrents shared too, each film is there once.
    media = s.core.settings().media;
    media.shared = everything();
    set(&s.core, media.clone()).await;
    let named = |text: &str| format!(r#"dc:title contains "{text}""#);
    assert_eq!(tv.find("0", &named("alps"), 0).await.1, "1");
    assert_eq!(tv.find("0", &named("tom and jerry"), 0).await.1, "1");

    // Gone from the disk, and then no longer shared.
    std::fs::remove_file(folder.join("more/Lake.2019.1080p/lake.mkv")).unwrap();
    let lake = paths(&movies)[1].clone();
    assert_eq!(tv.get(&lake).await.status, 404);
    media.folders.clear();
    set(&s.core, media.clone()).await;
    assert_eq!(tv.get(&path).await.status, 404);

    // One that isn't there says so, and the rest goes on.
    let mut missing = shared(DEFAULT_SPACE);
    missing.path.push_str("-none");
    media.folders = vec![missing];
    set(&s.core, media.clone()).await;
    assert!(tv.browse("0").await.contains("<dc:title>Movies</dc:title>"));
    let status = s.core.media_status().await.unwrap().folders;
    assert!(status[0].problem.is_some() && status[0].files.is_none());

    // Not by a path that could be anywhere, nor for a space that isn't there.
    for bad in [
        MediaFolder {
            path: "films".into(),
            space: DEFAULT_SPACE,
        },
        MediaFolder {
            path: folder.join("..").to_str().unwrap().to_owned(),
            space: DEFAULT_SPACE,
        },
        shared(99),
    ] {
        let mut settings = s.core.settings();
        settings.media.folders = vec![bad.clone()];
        assert!(s.core.set_settings(settings).await.is_err(), "{bad:?}");
    }
    tv.stop().await;
}

/// A deleted space's number goes to the next one, which chose to share nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_space_shares_nothing() {
    let s = Server::new().await;
    let (space, _) = s.space("films").await;
    let shared = vec![MediaShare { space, label: None }];
    let folders = vec![MediaFolder {
        path: s.root.path().to_str().unwrap().to_owned(),
        space,
    }];
    let media = MediaSettings {
        shared,
        folders,
        ..MediaSettings::default()
    };
    set(&s.core, media.clone()).await;
    s.core.delete_space(space).await.unwrap();
    let now = s.core.settings().media;
    assert!(now.shared.is_empty() && now.folders.is_empty());
    let mut settings = s.core.settings();
    settings.media = media;
    assert!(s.core.set_settings(settings).await.is_err());
}
