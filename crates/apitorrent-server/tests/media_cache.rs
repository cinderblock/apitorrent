//! Films from another server that are kept while they play, over a connection that is slow and
//! then gone.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{oneshot, watch};

use apitorrent_auth::{ClientMeta, CreateTokenRequest, TokenPurpose, TokenScope};
use apitorrent_client::SpkiHash;
use apitorrent_core::Core;
use apitorrent_proxy::testing::TestProxy;
use apitorrent_types::media::{
    ChangeMediaServerRequest, MediaAddress, MediaCacheSettings, MediaCacheStatus, MediaServer,
    MediaSettings, MediaTransport, MediaUdpOffer, MediaUdpSettings,
};
use apitorrent_types::spaces::DEFAULT_SPACE;

use common::files::*;
use common::tv::*;

const MB: usize = 1_000_000;

/// The way to a server: as fast as it is told to be, and it can be cut.
struct Line {
    url: String,
    /// Bytes a second; 0: it is cut.
    speed: watch::Sender<u32>,
    carried: Arc<AtomicU64>,
}

impl Line {
    async fn to(server: &str, speed: u32) -> Self {
        let to = server.strip_prefix("http://").unwrap().to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let line = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            speed: watch::Sender::new(speed),
            carried: Arc::default(),
        };
        let (speed, carried) = (line.speed.subscribe(), line.carried.clone());
        tokio::spawn(async move {
            while let Ok((c, _)) = listener.accept().await {
                if *speed.borrow() > 0 {
                    let (to, speed, carried) = (to.clone(), speed.clone(), carried.clone());
                    tokio::spawn(async move { carry(c, &to, speed, &carried).await });
                }
            }
        });
        line
    }

    fn cut(&self) {
        self.speed.send_replace(0);
    }

    fn mend(&self, speed: u32) {
        self.speed.send_replace(speed);
    }

    fn carried(&self) -> usize {
        usize::try_from(self.carried.load(Ordering::Relaxed)).unwrap()
    }
}

async fn carry(player: TcpStream, to: &str, speed: watch::Receiver<u32>, carried: &AtomicU64) {
    let Ok(server) = TcpStream::connect(to).await else {
        return;
    };
    let (mut from_player, mut to_player) = player.into_split();
    let (mut from_server, mut to_server) = server.into_split();
    let mut cut = speed.clone();
    let there = async {
        let _ = tokio::io::copy(&mut from_player, &mut to_server).await;
        std::future::pending::<()>().await;
    };
    let back = async {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = from_server.read(&mut buf).await {
            let speed = f64::from((*speed.borrow()).max(1));
            let length = f64::from(u32::try_from(n).unwrap());
            tokio::time::sleep(Duration::from_secs_f64(length / speed)).await;
            carried.fetch_add(n as u64, Ordering::Relaxed);
            if to_player.write_all(&buf[..n]).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = there => {}
        () = back => {}
        _ = cut.wait_for(|s| *s == 0) => {}
    }
}

/// A connection of a TV that takes a film at its own pace.
struct Player(TcpStream);

/// How much of a film may wait in a player's connection. Left to itself, Linux takes up to
/// 32 MB: a whole film of these tests, and then its server has nothing left to send.
const PLAYER_HOLDS: u32 = 256 * 1024;

impl Player {
    async fn start(tv: &Tv, path: &str, from: usize) -> Self {
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(PLAYER_HOLDS).unwrap();
        let mut c = socket.connect(tv.at).await.unwrap();
        let ask = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nRange: bytes={from}-\r\nConnection: close\r\n\r\n",
            tv.at
        );
        c.write_all(ask.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(c.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with("HTTP/1.1 206"), "{head}");
        Self(c)
    }

    async fn take(&mut self, n: usize) -> Vec<u8> {
        let mut got = vec![0; n];
        self.0.read_exact(&mut got).await.unwrap();
        got
    }
}

/// A film on a seedbox, and a server at home that shows it to a TV and keeps what plays.
struct Home {
    seedbox: Server,
    _stop: oneshot::Sender<()>,
    /// The seedbox's address, without the line.
    url: String,
    line: Line,
    home: Server,
    /// The seedbox's id at home.
    id: String,
    tv: Tv,
    film: Vec<u8>,
    paths: Vec<String>,
}

impl Home {
    async fn new(size: usize) -> Self {
        let film = data(size, 1);
        let mut files = films();
        files[0].1.clone_from(&film);
        let (seedbox, _) = Server::with(&files).await;
        let shared = MediaSettings {
            shared: everything(),
            ..MediaSettings::default()
        };
        set(&seedbox.core, shared).await;
        let (url, stop) = listening(&seedbox).await;
        let line = Line::to(&url, 100_000_000).await;

        let home = Server::new().await;
        let mut s = home.core.settings();
        s.media.cache.enabled = true;
        home.core.set_settings(s).await.unwrap();
        let added = other("Seedbox", &line.url, &media_token(&seedbox));
        let id = home.core.add_media_server(added).await.unwrap().id;
        let tv = Tv::start(&home.core, Vec::new()).await;
        until(&home.core, |s| s.folder.is_some()).await;
        let mut h = Self {
            seedbox,
            _stop: stop,
            url,
            line,
            home,
            id,
            tv,
            film,
            paths: Vec::new(),
        };
        h.paths = paths(&h.list().await);
        h
    }

    /// What is in the film's folder, looked up from the top as a TV does.
    async fn list(&self) -> String {
        let share = self.tv.browse(&format!("~{}", self.id)).await;
        let torrents = self.tv.browse(folder(&share, "Default")).await;
        self.tv.browse(attribute(&torrents, "id", 0)).await
    }

    fn path(&self) -> &str {
        &self.paths[1]
    }

    /// Give the seedbox these addresses besides its own.
    async fn also_at(&self, urls: &[&str]) -> Result<MediaServer, String> {
        let own = std::iter::once(&*self.line.url);
        let one = |url: &str| MediaAddress {
            url: url.to_owned(),
            ..MediaAddress::default()
        };
        self.only_at(own.chain(urls.iter().copied()).map(one).collect())
            .await
    }

    async fn only_at(&self, addresses: Vec<MediaAddress>) -> Result<MediaServer, String> {
        let req = ChangeMediaServerRequest {
            addresses,
            token: None,
        };
        let changed = self.home.core.change_media_server(&self.id, req).await;
        changed.map_err(|e| e.to_string())
    }

    async fn seedbox_here(&self) -> MediaServer {
        self.home
            .core
            .other_media_servers()
            .await
            .unwrap()
            .remove(0)
    }

    /// Whether the seedbox sends over UDP too.
    async fn udp(&self, enabled: bool) {
        let mut s = self.seedbox.core.settings();
        let free = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.media.udp = MediaUdpSettings {
            enabled,
            port: free.local_addr().unwrap().port(),
        };
        drop(free);
        let port = enabled.then_some(s.media.udp.port);
        self.seedbox.core.set_settings(s).await.unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let now = self.seedbox.core.media_status().await.unwrap().udp;
            if now.port == port {
                return;
            }
            assert!(Instant::now() < end, "{now:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Nothing is kept any more.
    async fn forget(&self) {
        for enabled in [false, true] {
            let mut s = self.home.core.settings();
            s.media.cache.enabled = enabled;
            self.home.core.set_settings(s).await.unwrap();
            until(&self.home.core, |s| s.folder.is_some() == enabled).await;
        }
        until(&self.home.core, |s| s.files == 0).await;
    }

    /// Play from the start for as long as it takes to count, and return what came.
    async fn play(&self) -> (Player, Vec<u8>) {
        let mut player = Player::start(&self.tv, self.path(), 0).await;
        let mut got = player.take(self.film.len() / 4 + 1).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        // More than the connection holds already.
        got.extend(player.take(self.film.len() / 5).await);
        (player, got)
    }
}

async fn until(core: &Core, right: impl Fn(&MediaCacheStatus) -> bool) -> MediaCacheStatus {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let now = core.media_status().await.unwrap().cache;
        if right(&now) {
            return now;
        }
        assert!(Instant::now() < until, "{now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn count(folder: &str) -> usize {
    std::fs::read_dir(folder).unwrap().count()
}

/// The internet goes out, and nobody who watches notices.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_goes_on_without_the_connection() {
    let h = Home::new(40 * MB).await;
    let (mut player, mut got) = h.play().await;
    // With its subtitles and its cover.
    let all = until(&h.home.core, |s| s.files == 1 && s.size >= 40_005_000).await;
    assert_eq!((all.downloading, all.problem), (0, None));
    // It came once, but for what was on its way when a slow connection's part went to another.
    let carried = h.line.carried();
    assert!((40 * MB..55 * MB).contains(&carried), "{carried}");

    h.line.cut();
    assert!(h.home.core.sending().is_open(), "a restart waits for it");
    got.extend(player.take(h.film.len() - got.len()).await);
    assert!(got == h.film);

    // It can be found and played again, with all that belongs to it.
    assert_eq!(paths(&h.list().await), h.paths);
    let mut again = Player::start(&h.tv, h.path(), 30 * MB).await;
    assert!(again.take(10 * MB).await == h.film[30 * MB..]);
    let files = films();
    for (path, file) in [(&h.paths[0], &files[2]), (&h.paths[2], &files[1])] {
        let r = h.tv.get(path).await;
        assert_eq!(r.status, 200, "{path}");
        assert!(r.body == file.1, "{path}");
    }

    // The next start knows it.
    let path = h.path().to_owned();
    h.tv.stop().await;
    h.home.core.shutdown().await.unwrap();
    let core = start(h.home.root.path()).await;
    let status = until(&core, |s| s.folder.is_some()).await;
    assert_eq!((status.files, status.downloading), (1, 0));
    let folder = status.folder.unwrap();
    assert_eq!(count(&folder), 6);
    let tv = Tv::start(&core, Vec::new()).await;
    let mut again = Player::start(&tv, &path, 0).await;
    assert!(again.take(h.film.len()).await == h.film);

    // Without its server it goes.
    core.remove_media_server(&h.id).await.unwrap();
    assert_eq!(until(&core, |s| s.files == 0).await.size, 0);
    assert_eq!(count(&folder), 0);
    tv.stop().await;
    core.shutdown().await.unwrap();
}

/// Players read a bit of every film in a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_that_is_only_looked_at_is_not_downloaded() {
    let h = Home::new(60 * MB).await;
    let mut start = Player::start(&h.tv, h.path(), 0).await;
    assert!(start.take(MB).await == h.film[..MB]);
    let mut end = Player::start(&h.tv, h.path(), 59 * MB).await;
    assert!(end.take(MB).await == h.film[59 * MB..]);
    drop((start, end));
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut start = Player::start(&h.tv, h.path(), 0).await;
    assert!(start.take(2 * MB).await == h.film[..2 * MB]);
    drop(start);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let carried = h.line.carried();
    assert!(carried < 30 * MB, "{carried}");
    let status = h.home.core.media_status().await.unwrap().cache;
    assert_eq!((status.files, status.downloading), (0, 0));
    // Offline there is nothing to show.
    h.line.cut();
    tokio::time::sleep(Duration::from_secs(21)).await;
    let r =
        h.tv.soap(
            "Browse",
            &[
                ("ObjectID", &format!("~{}", h.id)),
                ("BrowseFlag", "BrowseDirectChildren"),
                ("Filter", "*"),
                ("StartingIndex", "0"),
                ("RequestedCount", "0"),
                ("SortCriteria", ""),
            ],
        )
        .await;
    assert!(!r.text().contains("container"), "{}", r.text());
    h.tv.stop().await;
}

/// A player that is faster than the connection waits for every bit, and the film still comes
/// over the same few connections: one that is broken off loses what was on its way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_connection_carries_nothing_twice() {
    let h = Home::new(30 * MB).await;
    h.line.speed.send_replace(4_000_000);
    let mut player = Player::start(&h.tv, h.path(), 0).await;
    assert!(player.take(h.film.len()).await == h.film);
    let carried = h.line.carried();
    // Usually it is 31 MB, and a little more when the disk made it wait.
    assert!(carried < 33 * MB, "{carried}");
    h.tv.stop().await;
}

/// Skipping ahead doesn't wait for all that is skipped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_jump_comes_first() {
    let h = Home::new(100 * MB).await;
    let speed = |s: u32| h.line.speed.send_replace(s);
    speed(12_000_000);
    let (player, _) = h.play().await;
    until(&h.home.core, |s| s.downloading == 1).await;
    drop(player);
    let started = Instant::now();
    let mut there = Player::start(&h.tv, h.path(), 95 * MB).await;
    assert!(there.take(MB).await == h.film[95 * MB..96 * MB]);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    let status = h.home.core.media_status().await.unwrap().cache;
    assert_eq!(status.files, 0, "it was no jump");
    // The rest comes after it.
    speed(100_000_000);
    until(&h.home.core, |s| s.files == 1).await;
    h.line.cut();
    let mut again = Player::start(&h.tv, h.path(), 0).await;
    assert!(again.take(h.film.len()).await == h.film);
    h.tv.stop().await;
}

/// Without the copy it plays on from the seedbox.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_it_off_while_a_film_plays() {
    let h = Home::new(40 * MB).await;
    let (mut player, mut got) = h.play().await;
    let folder = until(&h.home.core, |s| s.files == 1).await.folder.unwrap();
    assert!(count(&folder) > 0);
    let mut s = h.home.core.settings();
    s.media.cache.enabled = false;
    h.home.core.set_settings(s).await.unwrap();
    until(&h.home.core, |s| s.folder.is_none()).await;
    // They are off at once, and deleted right after.
    let end = Instant::now() + Duration::from_secs(30);
    while PathBuf::from(&folder).exists() {
        assert!(Instant::now() < end, "{folder} is still there");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    got.extend(player.take(h.film.len() - got.len()).await);
    assert!(got == h.film);
    h.tv.stop().await;
}

/// Whoever owns the seedbox takes the token back: what was kept can't be played either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_token_ends_the_copies_too() {
    let h = Home::new(8 * MB).await;
    let (player, _) = h.play().await;
    until(&h.home.core, |s| s.files == 1).await;
    drop(player);
    assert_eq!(h.tv.get(h.path()).await.status, 200);
    let (auth, admin) = (&h.seedbox.auth.auth, h.seedbox.admin());
    for t in auth.list_tokens(&admin).unwrap() {
        if t.name == "home" {
            auth.revoke_token(&admin, &t.id, &ClientMeta::default())
                .unwrap();
        }
    }
    // Home notices when it asks for something.
    let top = format!("~{}", h.id);
    let asked = h
        .home
        .core
        .everything()
        .await
        .search(&top, "*", 0, 10)
        .await;
    assert!(asked.is_err());
    assert_ne!(h.tv.get(h.path()).await.status, 200);
    h.line.cut();
    let status = h.tv.get(h.path()).await.status;
    assert_ne!(status, 200, "being away changes nothing");
    h.tv.stop().await;
}

/// The seedbox gives the token a new secret, and home is told: all is as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rolled_token_can_be_put_in_place_of_the_old_one() {
    let h = Home::new(8 * MB).await;
    let (player, _) = h.play().await;
    until(&h.home.core, |s| s.files == 1).await;
    drop(player);
    let (auth, admin) = (&h.seedbox.auth.auth, h.seedbox.admin());
    let all = auth.list_tokens(&admin).unwrap();
    let token = all.iter().find(|t| t.name == "home").unwrap();
    let new = auth
        .roll_token(&admin, &token.id, &ClientMeta::default())
        .unwrap();
    let top = format!("~{}", h.id);
    let everything = h.home.core.everything().await;
    assert!(everything.search(&top, "*", 0, 10).await.is_err());
    assert_ne!(h.tv.get(h.path()).await.status, 200);

    let change = async |token: &str| {
        let req = ChangeMediaServerRequest {
            addresses: h.seedbox_here().await.addresses,
            token: Some(token.to_owned()),
        };
        h.home.core.change_media_server(&h.id, req).await
    };
    assert!(change("apt_wrong").await.is_err());
    assert!(change(" ").await.is_err());
    assert_ne!(h.tv.get(h.path()).await.status, 200);
    let changed = change(&new.token).await.unwrap();
    assert_eq!((&changed.id, changed.problem), (&h.id, None));
    let everything = h.home.core.everything().await;
    assert!(everything.search(&top, "*", 0, 10).await.is_ok());
    assert_eq!(
        h.tv.get(h.path()).await.status,
        200,
        "the copy counts again"
    );
    h.tv.stop().await;
}

/// Among downloads, the copies would be taken for some.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_the_folder_can_be() {
    let s = Server::new().await;
    let downloads = s.root.path().join("downloads").join("copies");
    let mut settings = s.core.settings();
    settings.media.cache = MediaCacheSettings {
        enabled: true,
        folder: downloads.display().to_string(),
        ..MediaCacheSettings::default()
    };
    assert!(s.core.set_settings(settings.clone()).await.is_err());
    // A disk that isn't there.
    let missing = s.root.path().join("disk");
    settings.media.cache.folder = missing.display().to_string();
    s.core.set_settings(settings).await.unwrap();
    let status = until(&s.core, |s| s.problem.is_some()).await;
    assert_eq!(status.folder, None);
    assert!(!missing.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_address_is_checked_first() {
    let h = Home::new(MB).await;
    // Nobody is there; it is there twice; it is another server; it isn't encrypted.
    let stranger = Server::new().await;
    let (strange_url, _stop) = listening(&stranger).await;
    for (bad, why) in [
        (vec!["http://127.0.0.1:1"], "can't use"),
        (vec![&*h.line.url], "twice"),
        (vec![&*h.url, &*h.url], "twice"),
        (vec![&*strange_url], "token"),
        (vec!["http://192.0.2.1"], ""),
    ] {
        let refused = h.also_at(&bad).await.unwrap_err();
        assert!(refused.contains(why), "{bad:?}: {refused}");
    }
    assert!(h.seedbox_here().await.other_urls.is_empty());

    let changed = h.also_at(&[&h.url]).await.unwrap();
    assert_eq!(changed.other_urls, [format!("{}/", h.url)]);
    assert_eq!(h.seedbox_here().await, changed);
    // What is kept already stays there, and one that was checked isn't asked again.
    h.line.cut();
    let again = h.also_at(&[&h.url]).await.unwrap();
    assert_eq!(again.other_urls, changed.other_urls);
    assert!(h.also_at(&[]).await.unwrap().other_urls.is_empty());
    // It needs one, and none is more its own than another.
    assert!(h.only_at(Vec::new()).await.is_err());
    let relay = MediaAddress {
        url: h.url.clone(),
        priority: Some(1),
        transport: Some(MediaTransport::Tcp),
        proxy: None,
    };
    let moved = h.only_at(vec![relay.clone()]).await.unwrap();
    let url = format!("{}/", h.url);
    assert_eq!(moved.addresses, [MediaAddress { url, ..relay }]);
    assert!(!paths(&h.list().await).is_empty());
    h.tv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_goes_on_by_another_address() {
    let h = Home::new(20 * MB).await;
    let relay = Line::to(&h.url, 100_000_000).await;
    h.also_at(&[&relay.url]).await.unwrap();
    let before = relay.carried();
    h.line.speed.send_replace(500_000);
    let mut player = Player::start(&h.tv, h.path(), 0).await;
    let mut got = player.take(2 * MB).await;
    h.line.cut();
    got.extend(player.take(h.film.len() - got.len()).await);
    assert!(got == h.film);
    until(&h.home.core, |s| s.files == 1).await;
    let carried = relay.carried() - before;
    assert!(carried > 12 * MB, "{carried}");

    // Folders and what isn't kept come that way too, and nothing is wrong with the server.
    let list = h.list().await;
    assert_eq!(paths(&list).len(), 3, "{list}");
    let here = h.seedbox_here().await;
    assert_eq!(here.problem, None);

    // With both gone it is.
    relay.cut();
    let lost = async {
        while h.seedbox_here().await.problem.is_none() {
            let _ = h
                .home
                .core
                .everything()
                .await
                .search("0", r#"dc:title contains "x""#, 0, 1)
                .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(40), lost);
    waited.await.unwrap();
    h.tv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_comes_through_a_proxy() {
    let h = Home::new(4 * MB).await;
    let proxy = TestProxy::socks5(Some(("me", "secret"))).await.unwrap();
    let with = |login: &str| MediaAddress {
        url: h.url.clone(),
        proxy: Some(format!("socks5h://{login}{}", proxy.addr())),
        ..MediaAddress::default()
    };
    // Without its password the proxy lets nobody in, so the address isn't taken.
    let refused = h.only_at(vec![with("")]).await.unwrap_err();
    assert!(refused.contains("can't use"), "{refused}");
    let there = h.only_at(vec![with("me:secret@")]).await.unwrap();
    let shown = with("me:*****@").proxy;
    assert_eq!(there.addresses[0].proxy, shown);

    let mut player = Player::start(&h.tv, h.path(), 0).await;
    assert!(player.take(h.film.len()).await == h.film);
    let there_too = format!("CONNECT {}", h.url.trim_start_matches("http://"));
    let asked = proxy.requests();
    assert!(
        !asked.is_empty() && asked.iter().all(|r| *r == there_too),
        "{asked:?}"
    );

    // The list as it was shown keeps the password, for this proxy and no other.
    let again = h.only_at(there.addresses.clone()).await.unwrap();
    assert_eq!(again.addresses, there.addresses);
    assert!(!paths(&h.list().await).is_empty());
    let mut moved = there.addresses;
    moved[0].proxy = Some("socks5h://me:*****@127.0.0.1:1".to_owned());
    let refused = h.only_at(moved).await.unwrap_err();
    assert!(refused.contains("password"), "{refused}");
    h.tv.stop().await;
}

/// The seedbox restarts, and nothing is kept: the TV only waits, on the same connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_that_is_passed_on_goes_on_when_its_server_is_back() {
    let h = Home::new(20 * MB).await;
    let mut s = h.home.core.settings();
    s.media.cache.enabled = false;
    h.home.core.set_settings(s).await.unwrap();
    until(&h.home.core, |s| s.folder.is_none()).await;
    let from = 1000;
    let mut player = Player::start(&h.tv, h.path(), from).await;
    let mut got = player.take(2 * MB).await;
    for _ in 0..2 {
        h.line.cut();
        tokio::time::sleep(Duration::from_secs(3)).await;
        h.line.mend(100_000_000);
        got.extend(player.take(5 * MB).await);
    }
    got.extend(player.take(h.film.len() - from - got.len()).await);
    assert!(got == h.film[from..]);
    assert_eq!(h.seedbox_here().await.problem, None);
    h.tv.stop().await;
}

/// Without its server, a film doesn't wait for good, and a token that was taken back ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_that_is_passed_on_ends_when_it_may_not_go_on() {
    let h = Home::new(20 * MB).await;
    let mut s = h.home.core.settings();
    s.media.cache.enabled = false;
    h.home.core.set_settings(s).await.unwrap();
    until(&h.home.core, |s| s.folder.is_none()).await;
    let mut player = Player::start(&h.tv, h.path(), 0).await;
    player.take(2 * MB).await;
    h.line.cut();
    h.home.core.remove_media_server(&h.id).await.unwrap();
    let mut rest = Vec::new();
    let ended = player.0.read_to_end(&mut rest);
    let ended = tokio::time::timeout(Duration::from_secs(10), ended).await;
    let _ = ended.expect("it still waits");
    assert!(rest.len() < h.film.len() - 2 * MB);
    h.tv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_comes_the_faster_way() {
    let h = Home::new(100 * MB).await;
    let relay = Line::to(&h.url, 1_500_000).await;
    h.also_at(&[&relay.url]).await.unwrap();
    h.line.speed.send_replace(400_000);
    let (own, other) = (h.line.carried(), relay.carried());
    let (player, _) = h.play().await;
    until(&h.home.core, |s| s.files == 1).await;
    let (own, other) = (h.line.carried() - own, relay.carried() - other);
    assert!(other > own, "{own} and {other}");
    let fastest = h.seedbox_here().await.fastest_url;
    assert_eq!(fastest, Some(format!("{}/", relay.url)));
    drop(player);
    h.tv.stop().await;
}

/// TCP is slow here, and UDP is not. When that is gone, everything comes over TCP again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_comes_over_udp_when_that_is_faster() {
    // It starts over TCP: until the film counts as being played, and until that way is measured and
    // its last parts have come. That is up to 35 MB, so the film has to be much larger.
    let h = Home::new(100 * MB).await;
    h.udp(true).await;
    h.line.speed.send_replace(400_000);
    let before = h.line.carried();
    let mut player = Player::start(&h.tv, h.path(), 0).await;
    assert!(player.take(h.film.len()).await == h.film);
    until(&h.home.core, |s| s.files == 1).await;
    let over_tcp = h.line.carried() - before;
    assert!(over_tcp < 50 * MB, "{over_tcp}");
    // The seedbox counts what goes either way.
    let auth = &h.seedbox.auth.auth;
    let sent = auth.media_remotes(&h.seedbox.admin()).unwrap()[0].total;
    assert!(sent >= 100 * MB as u64, "{sent}");
    let here = h.seedbox_here().await;
    assert_eq!((here.fastest_url, here.problem), (None, None));

    h.udp(false).await;
    h.forget().await;
    h.line.speed.send_replace(100_000_000);
    let before = h.line.carried();
    let mut player = Player::start(&h.tv, h.path(), 0).await;
    assert!(player.take(h.film.len()).await == h.film);
    let over_tcp = h.line.carried() - before;
    assert!(over_tcp >= 100 * MB, "{over_tcp}");
    assert_eq!(h.seedbox_here().await.problem, None);
    h.tv.stop().await;
}

/// The same token is needed, and it can be taken back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn udp_needs_the_token() {
    use apitorrent_quic::{Ask, Line as Udp};

    let h = Home::new(MB).await;
    let token = media_token(&h.seedbox);
    let at = h.url.strip_prefix("http://").unwrap().parse().unwrap();
    let offer = async |token: &str| {
        let head = format!(
            "GET /api/v1/media/shared/udp HTTP/1.1\r\nHost: {at}\r\nAuthorization: Bearer {token}\r\n"
        );
        ask(at, &head, "").await
    };
    assert_eq!(offer(&token).await.status, 404, "it is off");
    h.udp(true).await;
    assert_eq!(offer("nobody").await.status, 401);
    let offered: MediaUdpOffer = serde_json::from_slice(&offer(&token).await.body).unwrap();
    let key = SpkiHash::parse(&offered.key).unwrap();

    // The TV knows it as `~<server>~<id>`.
    let id = h.path().split('/').nth(2).unwrap();
    let id = id.split('~').nth(2).unwrap();
    let over_udp = async |id: &str, token: &str| {
        let ask = Ask {
            id: id.to_owned(),
            range: Some("bytes=10-19".into()),
            token: token.to_owned(),
        };
        let line = Udp::new("127.0.0.1");
        let offer = async { Ok((offered.port, key)) };
        let mut answer = line.ask(offer, &ask).await.unwrap();
        let mut got = Vec::new();
        while let Some(more) = answer.chunk().await.unwrap() {
            got.extend(more);
        }
        (answer.status(), got)
    };
    assert_eq!(over_udp(id, &token).await, (206, h.film[10..20].to_vec()));
    assert_eq!(over_udp("nothing", &token).await.0, 404);
    assert_eq!(over_udp(id, "nobody").await.0, 401);
    // Only a token for playing media will do.
    let whole = CreateTokenRequest {
        name: "all".into(),
        scope: TokenScope::Full,
        purpose: TokenPurpose::Api,
        expires_in_days: None,
    };
    let (auth, admin) = (&h.seedbox.auth.auth, h.seedbox.admin());
    let made = auth.create_token_in(&admin, DEFAULT_SPACE, &whole, &ClientMeta::default());
    assert_eq!(over_udp(id, &made.unwrap().token).await.0, 403);
    for t in auth.list_tokens(&admin).unwrap() {
        auth.revoke_token(&admin, &t.id, &ClientMeta::default())
            .unwrap();
    }
    assert_eq!(over_udp(id, &token).await.0, 401);
    h.tv.stop().await;
}
