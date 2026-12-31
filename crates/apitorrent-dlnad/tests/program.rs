//! The program, run as a person would, between a real server and a TV.

#[path = "../../apitorrent-remux/tests/made_up/mod.rs"]
mod made_up;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use apitorrent_auth::{
    Auth, AuthConfig, ClientMeta, CreateTokenRequest, PasswordCost, PasswordMode, SetupToken,
    TokenPurpose, TokenScope,
};
use apitorrent_core::{Core, CoreConfig};
use apitorrent_dlna::description::path;
use apitorrent_engine::SessionConfig;
use apitorrent_proxy::testing::TestProxy;
use apitorrent_server::{
    AuthMode, BasePaths, ServeError, Server, ServerConfig, SpaceHosts, TrustedProxies, WebUi,
};
use apitorrent_types::media::MediaFolder;
use apitorrent_types::spaces::DEFAULT_SPACE;

const PATIENCE: Duration = Duration::from_secs(30);
const FILM: usize = 24_000_000;

fn data(len: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()[0]
    };
    (0..len).map(next).collect()
}

const SUBTITLES: &[u8] = b"1\n00:00:01,000 --> 00:00:02,000\nHi\n";

/// An apitorrent that shares a folder with a film.
struct Upstream {
    core: Core,
    url: String,
    token: String,
    /// Not really a film.
    film: Vec<u8>,
    /// One that players can play.
    proper: made_up::Film,
    stop: oneshot::Sender<()>,
    server: JoinHandle<Result<(), ServeError>>,
}

impl Upstream {
    async fn start(dir: &Path) -> Self {
        let films = dir.join("films");
        std::fs::create_dir_all(&films).unwrap();
        let film = data(FILM);
        std::fs::write(films.join("Some.Film.2011.1080p.mkv"), &film).unwrap();
        let (proper, _) = made_up::film(20, 20_000, made_up::Index::Blocks);
        std::fs::write(films.join("The.Proper.Film.2012.mkv"), &proper.0).unwrap();
        std::fs::write(films.join("The.Proper.Film.2012.en.srt"), SUBTITLES).unwrap();
        let core = Core::start(CoreConfig {
            data_dir: dir.join("data"),
            download_dir: dir.join("downloads"),
            session: SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..SessionConfig::default()
            },
        })
        .await
        .unwrap();
        let mut settings = core.settings();
        settings.media.folders = vec![MediaFolder {
            path: films.to_str().unwrap().to_owned(),
            space: DEFAULT_SPACE,
        }];
        core.set_settings(settings).await.unwrap();

        let setup = Arc::new(Mutex::new(String::new()));
        let seen = setup.clone();
        let mut config = AuthConfig::new(dir.join("data/auth.db"));
        config.password_mode = PasswordMode::Fallback;
        config.password_cost = PasswordCost {
            memory_kib: 256,
            iterations: 1,
            parallelism: 1,
        };
        config.on_setup_token = Some(Arc::new(move |t: &SetupToken| {
            seen.lock().unwrap().clone_from(&t.token);
        }));
        let auth = Auth::open(config).unwrap();
        let (setup, meta) = (setup.lock().unwrap().clone(), ClientMeta::default());
        let session = auth
            .setup_with_password(&setup, "sam", None, "correct horse battery staple", &meta)
            .unwrap();
        let admin = auth.authenticate_session(&session.secret).unwrap().unwrap();
        let request = CreateTokenRequest {
            name: "TVs".into(),
            scope: TokenScope::Full,
            purpose: TokenPurpose::Media,
            expires_in_days: None,
        };
        let made = auth.create_token_in(&admin, DEFAULT_SPACE, &request, &meta);
        let token = made.unwrap().token;

        let config = ServerConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            interfaces_in_settings: false,
            public_hosts: Vec::new(),
            base_paths: BasePaths::default(),
            web_ui: WebUi::None,
            auth: AuthMode::Enabled(auth),
            trusted_proxies: TrustedProxies::default(),
            allow_insecure_lan: false,
            plugins: None,
            updates: None,
            space_hosts: SpaceHosts::default(),
        };
        let server = Server::bind(core.clone(), config, None).await.unwrap();
        let url = format!("http://{}", server.addresses().await[0]);
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        Self {
            core,
            url,
            token,
            film,
            proper,
            stop,
            server,
        }
    }

    async fn end(self) {
        let _ = self.stop.send(());
        self.server.await.unwrap().unwrap();
        self.core.shutdown().await.unwrap();
    }
}

fn program(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_apitorrent-dlnad"));
    c.args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Windows can't open sockets without it.
    if let Some(root) = std::env::var_os("SystemRoot") {
        c.env("SystemRoot", root);
    }
    c
}

/// What it prints when it ends by itself, and whether it was content.
async fn ends(args: &[&str]) -> (bool, String) {
    let ended = tokio::time::timeout(PATIENCE, program(args).output()).await;
    let ended = ended.expect("it ends").unwrap();
    let mut text = String::from_utf8(ended.stdout).unwrap();
    text += &String::from_utf8(ended.stderr).unwrap();
    (ended.status.success(), text)
}

/// The program, running with a config file.
struct Running {
    child: Child,
    at: SocketAddr,
    log: Arc<Mutex<String>>,
}

impl Running {
    async fn start(config: &Path, port: u16) -> Self {
        Self::start_with(config, port, &[]).await
    }

    async fn start_with(config: &Path, port: u16, variables: &[(&str, String)]) -> Self {
        let mut child = program(&["--config", config.to_str().unwrap()])
            .envs(variables.iter().map(|(name, value)| (name, value)))
            .spawn()
            .unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let to = log.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                *to.lock().unwrap() += &(line + "\n");
            }
        });
        let at = SocketAddr::from(([127, 0, 0, 1], port));
        let until = Instant::now() + PATIENCE;
        while TcpStream::connect(at).await.is_err() {
            let log = log.lock().unwrap().clone();
            assert!(child.try_wait().unwrap().is_none(), "it ended: {log}");
            assert!(Instant::now() < until, "it doesn't listen: {log}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Self { child, at, log }
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    /// Wait until it logs this.
    #[cfg(not(unix))]
    async fn says(&self, what: &str) {
        let until = Instant::now() + PATIENCE;
        while !self.log().contains(what) {
            assert!(Instant::now() < until, "no {what:?}: {}", self.log());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn stop(mut self) {
        #[cfg(unix)]
        {
            let pid = self.child.id().unwrap().to_string();
            let sent = Command::new("kill").arg(pid).status().await.unwrap();
            assert!(sent.success());
            let ended = tokio::time::timeout(PATIENCE, self.child.wait()).await;
            assert!(ended.expect("it ends").unwrap().success(), "{}", self.log());
        }
        // Here it can only be ended at once, so what it keeps has to be written down already.
        #[cfg(not(unix))]
        self.child.kill().await.unwrap();
    }

    /// Ask for something, and read the head of the answer.
    async fn ask(&self, first: &str, body: &str) -> (String, TcpStream) {
        // Not much may wait in the connection, or a whole film would.
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(256 * 1024).unwrap();
        let mut c = socket.connect(self.at).await.unwrap();
        let request = format!(
            "{first}\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            self.at,
            body.len()
        );
        c.write_all(request.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(c.read_u8().await.unwrap());
        }
        (String::from_utf8(head).unwrap(), c)
    }

    async fn get(&self, path: &str) -> (String, Vec<u8>) {
        let (head, mut c) = self.ask(&format!("GET {path} HTTP/1.1"), "").await;
        let mut body = Vec::new();
        c.read_to_end(&mut body).await.unwrap();
        (head, body)
    }

    /// What is in a folder.
    async fn browse(&self, id: &str) -> String {
        let service = apitorrent_dlna::CONTENT_DIRECTORY;
        let body = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\">\
             <s:Body><u:Browse xmlns:u=\"{service}\"><ObjectID>{id}</ObjectID>\
             <BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>*</Filter>\
             <StartingIndex>0</StartingIndex><RequestedCount>0</RequestedCount>\
             <SortCriteria></SortCriteria></u:Browse></s:Body></s:Envelope>"
        );
        let first = format!(
            "POST {} HTTP/1.1\r\nUser-Agent: Test TV/1.0\r\nSOAPAction: \"{service}#Browse\"",
            path::CONTENT_DIRECTORY_CONTROL
        );
        let (head, mut c) = self.ask(&first, &body).await;
        let mut text = String::new();
        c.read_to_string(&mut text).await.unwrap();
        assert!(head.starts_with("HTTP/1.1 200"), "{head}{text}");
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
    }

    /// The paths of a film's formats and its size in each, found from the top as a TV does.
    async fn formats(&self, title: &str) -> Option<Vec<(String, Option<u64>)>> {
        let top = self.browse("0").await;
        let movies = self.browse(id_of(&top, "Movies")?).await;
        let (_, film) = movies.split_once(&format!("<dc:title>{title}"))?;
        let (film, _) = film.split_once("</item>")?;
        let of = |res: &str| {
            let (about, url) = res.split_once(&format!(">http://{}", self.at))?;
            // Not its subtitles.
            about.contains(":video/").then_some(())?;
            let size = about.split_once("size=\"").and_then(|(_, s)| {
                let (size, _) = s.split_once('"')?;
                size.parse().ok()
            });
            Some((url.split('<').next()?.to_owned(), size))
        };
        Some(film.split("<res ").skip(1).filter_map(of).collect())
    }

    /// Wait until a film is there.
    async fn shows(&self, title: &str) -> Vec<(String, Option<u64>)> {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(formats) = self.formats(title).await {
                return formats;
            }
            let top = self.browse("0").await;
            assert!(Instant::now() < until, "{top}{}", self.log());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

fn endings_of(formats: &[(String, Option<u64>)]) -> Vec<&str> {
    let paths = formats.iter().map(|(path, _)| path);
    paths.filter_map(|p| p.rsplit('.').next()).collect()
}

/// The id of the folder in a list that is called `title`.
fn id_of<'a>(list: &'a str, title: &str) -> Option<&'a str> {
    let (before, _) = list.split_once(&format!("<dc:title>{title}</dc:title>"))?;
    let (_, id) = before.rsplit_once("<container id=\"")?;
    id.split('"').next()
}

struct Home {
    dir: tempfile::TempDir,
    port: u16,
}

impl Home {
    async fn new() -> Self {
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self {
            dir: tempfile::tempdir().unwrap(),
            port: free.local_addr().unwrap().port(),
        }
    }

    /// Write the config file. `more` is the end of it.
    fn config(&self, up: &Upstream, token: &str, more: &str) -> PathBuf {
        let all = apitorrent_netif::interfaces();
        let own = all.into_iter().find(|i| i.loopback && i.up);
        let text = format!(
            "upstream:\n  urls: ['{}']\n  token: {token}\ntv:\n  interfaces: ['{}']\n  name: Den\n  port: {}\n{more}",
            up.url,
            own.expect("a loopback interface").name,
            self.port
        );
        let file = self.dir.path().join("apitorrent-dlnad.yml");
        std::fs::write(&file, text).unwrap();
        file
    }

    /// The folders of copies in the data folder.
    fn copies(&self) -> Vec<PathBuf> {
        let data = self.dir.path().join("apitorrent-dlnad-data");
        let all = std::fs::read_dir(data).unwrap().map(|e| e.unwrap().path());
        let named = |p: &PathBuf| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("apitorrent-dlnad-"))
        };
        all.filter(named).collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tv_plays_from_a_server_and_from_the_copy_when_that_is_gone() {
    let there = tempfile::tempdir().unwrap();
    let up = Upstream::start(there.path()).await;
    let home = Home::new().await;
    let config = home.config(
        &up,
        &up.token,
        "cache:\n  max-size: 1 GiB\n  min-free-space: 1 MB\n",
    );
    let tv = Running::start(&config, home.port).await;

    let (_, about) = tv.get(path::DEVICE).await;
    let about = String::from_utf8(about).unwrap();
    assert!(
        about.contains("<friendlyName>Den</friendlyName>"),
        "{about}"
    );
    let (film, _) = tv.shows("Some Film").await.swap_remove(0);

    // It counts as playing after a few seconds, and is copied whole then.
    let (head, mut c) = tv.ask(&format!("GET {film} HTTP/1.1"), "").await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let mut got = vec![0; FILM / 2];
    c.read_exact(&mut got).await.unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    c.read_to_end(&mut got).await.unwrap();
    assert!(got == up.film);
    let part = format!("GET {film} HTTP/1.1\r\nRange: bytes=1000-1999");
    let (head, mut c) = tv.ask(&part, "").await;
    let mut some = Vec::new();
    c.read_to_end(&mut some).await.unwrap();
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert!(some == up.film[1000..2000]);
    // Where it can be asked to stop, it writes down what it has then.
    #[cfg(not(unix))]
    tv.says("all of a film is kept").await;
    tv.stop().await;

    // After a restart it is the same server to a TV, and has the film without the other one.
    let bytes = up.film.clone();
    up.end().await;
    let tv = Running::start(&config, home.port).await;
    assert!(tv.log().contains("can't be reached now"), "{}", tv.log());
    let (_, again) = tv.get(path::DEVICE).await;
    assert_eq!(String::from_utf8(again).unwrap(), about);
    let (head, got) = tv.get(&film).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}{}", tv.log());
    assert!(got == bytes);
    tv.stop().await;

    // Without a limit nothing is kept, also not what was.
    assert_eq!(home.copies().len(), 1);
    let settings = std::fs::read_to_string(&config).unwrap();
    let (without, _) = settings.split_once("cache:").unwrap();
    std::fs::write(&config, without).unwrap();
    let tv = Running::start(&config, home.port).await;
    assert_eq!(home.copies(), Vec::<PathBuf>::new());
    let (head, _) = tv.get(&film).await;
    assert!(head.starts_with("HTTP/1.1 503"), "{head}");
    tv.stop().await;
}

/// With copies and without them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_as_mp4() {
    let there = tempfile::tempdir().unwrap();
    let up = Upstream::start(there.path()).await;
    let expected = {
        let mut film = up.proper.clone();
        let plan = made_up::now(apitorrent_remux::Plan::new(&mut film)).unwrap();
        let length = plan.length();
        let mut reader = apitorrent_remux::Reader::new(Arc::new(plan), film);
        let mut all = Vec::new();
        while (all.len() as u64) < length {
            all.extend(made_up::now(reader.read(all.len() as u64, 1 << 20)).unwrap());
        }
        all
    };
    let size = Some(expected.len() as u64);
    let copies = "cache:\n  max-size: 1 GiB\n  min-free-space: 1 MB\n";
    for copies in ["", copies] {
        let home = Home::new().await;
        let config = home.config(&up, &up.token, copies);
        let tv = Running::start(&config, home.port).await;
        let formats = tv.shows("The Proper Film").await;
        let [(mkv, _), (mp4, None)] = formats.as_slice() else {
            panic!("{formats:?}");
        };
        assert!(mkv.ends_with("/The.Proper.Film.2012.mkv"), "{mkv}");
        assert!(mp4.ends_with("/The.Proper.Film.2012.mp4"), "{mp4}");
        // Subtitles are next to both, by their name and by the film's.
        for film in [mkv, mp4] {
            let (stem, _) = film.rsplit_once('.').unwrap();
            for ending in ["srt", "en.srt"] {
                let (head, got) = tv.get(&format!("{stem}.{ending}")).await;
                assert!(head.starts_with("HTTP/1.1 200"), "{head}{}", tv.log());
                assert!(head.contains("text/srt") && got == SUBTITLES, "{head}");
            }
            let (head, _) = tv.get(&format!("{stem}.de.srt")).await;
            assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        }

        // Its end first, as some players do.
        let from = expected.len() - 1000;
        let part = format!("GET {mp4} HTTP/1.1\r\nUser-Agent: Box/1\r\nRange: bytes={from}-");
        let (head, mut c) = tv.ask(&part, "").await;
        let mut end = Vec::new();
        c.read_to_end(&mut end).await.unwrap();
        assert!(head.starts_with("HTTP/1.1 206"), "{head}{}", tv.log());
        assert!(end == expected[from..]);
        let (head, all) = tv.get(mp4).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}{}", tv.log());
        assert!(
            head.contains("video/mp4") && head.contains("DLNA.ORG_CI=1"),
            "{head}"
        );
        assert!(all == expected);
        let (head, _) = tv.ask(&format!("HEAD {mp4} HTTP/1.1"), "").await;
        let length = format!("content-length: {}\r\n", expected.len());
        assert!(head.contains(&length), "{head}");
        assert!(tv.log().contains("Box/1"), "{}", tv.log());
        // Now that its size is known, TVs are told.
        assert_eq!(tv.shows("The Proper Film").await[1].1, size);

        // One that can't be an MP4 is offered as one until somebody asks for it.
        let (unfit, _) = tv.shows("Some Film").await.swap_remove(1);
        let (head, _) = tv.get(&unfit).await;
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        assert_eq!(tv.shows("Some Film").await.len(), 1);
        tv.stop().await;

        let settings = std::fs::read_to_string(&config).unwrap();
        for (mp4, endings) in [("first", &["mp4", "mkv"][..]), ("off", &["mkv"])] {
            let settings = settings.replace("tv:", &format!("tv:\n  mp4: {mp4}"));
            std::fs::write(&config, settings).unwrap();
            let tv = Running::start(&config, home.port).await;
            let formats = tv.shows("The Proper Film").await;
            assert_eq!(endings_of(&formats), endings);
            tv.stop().await;
        }
        // This TV says "Test TV". Another one's setting isn't for it.
        for (name, endings) in [("test tv", &["mp4", "mkv"][..]), ("other", &["mkv"])] {
            let own = format!("tv:\n  mp4: off\n  players: [{{name: {name}, mp4: first}}]");
            std::fs::write(&config, settings.replace("tv:", &own)).unwrap();
            let tv = Running::start(&config, home.port).await;
            let formats = tv.shows("The Proper Film").await;
            assert_eq!(endings_of(&formats), endings);
            let log = tv.log();
            assert_eq!(log.contains("mp4=\"first\""), endings.len() == 2, "{log}");
            // Any player gets the MP4, since the one that browses may do it for another.
            let (head, _) = tv.ask(&format!("HEAD {mp4} HTTP/1.1"), "").await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            tv.stop().await;
        }
        let settings = settings.replace("tv:", "tv:\n  subtitles: false");
        std::fs::write(&config, settings).unwrap();
        let tv = Running::start(&config, home.port).await;
        for (film, _) in tv.shows("The Proper Film").await {
            let (stem, _) = film.rsplit_once('.').unwrap();
            let (head, _) = tv.get(&format!("{stem}.srt")).await;
            assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        }
        tv.stop().await;
    }
    up.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_says_which_addresses_work_and_uses_one_that_does() {
    let there = tempfile::tempdir().unwrap();
    let up = Upstream::start(there.path()).await;
    let home = Home::new().await;
    let settings = std::fs::read_to_string(home.config(&up, &up.token, "")).unwrap();
    let relay = up.url.replace("127.0.0.1", "localhost");
    let nobody = {
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}", free.local_addr().unwrap())
    };
    let config = home.dir.path().join("apitorrent-dlnad.yml");
    let with = |first: &str| {
        let one = |url: &str| {
            let priority = if url == first { ", priority: 1" } else { "" };
            format!("{{url: '{url}'{priority}}}")
        };
        let all = [&up.url, &relay, &nobody].map(|u| one(u)).join(", ");
        let text = settings.replacen(&format!("'{}'", up.url), &all, 1);
        std::fs::write(&config, text).unwrap();
    };
    // One that doesn't work holds up nothing.
    for (first, works) in [(&relay, true), (&nobody, false)] {
        with(first);
        let tv = Running::start(&config, home.port).await;
        let log = tv.log();
        let said = |url: &str| {
            let line = log.lines().find(|l| l.contains(&format!("url={url}/ ")));
            line.unwrap_or_else(|| panic!("nothing of {url}: {log}"))
        };
        assert!(said(&up.url).contains("server address works"), "{log}");
        assert!(said(&relay).contains("server address works"), "{log}");
        assert!(said(&nobody).contains("doesn't work"), "{log}");
        assert_eq!(said(&relay).contains("priority=1"), works, "{log}");
        assert_eq!(said(&nobody).contains("priority=1"), !works, "{log}");
        let (film, _) = tv.shows("Some Film").await.swap_remove(0);
        let (head, got) = tv.get(&film).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(got == up.film);
        tv.stop().await;
    }
    up.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_goes_through_a_proxy() {
    let there = tempfile::tempdir().unwrap();
    let up = Upstream::start(there.path()).await;
    let home = Home::new().await;
    let own = TestProxy::socks5(Some(("me", "hidden"))).await.unwrap();
    let systems = TestProxy::http(None).await.unwrap();
    let config = home.config(&up, &up.token, "");
    let all = format!(
        "{{url: '{}', priority: 1, proxy: 'socks5h://me:hidden@{}'}}, {{url: 'https://seedbox.invalid', proxy: system}}",
        up.url,
        own.addr()
    );
    let text = std::fs::read_to_string(&config).unwrap();
    let text = text.replacen(&format!("'{}'", up.url), &all, 1);
    std::fs::write(&config, text).unwrap();
    let set = format!("http://{}", systems.addr());
    let tv = Running::start_with(&config, home.port, &[("HTTPS_PROXY", set.clone())]).await;
    let (film, _) = tv.shows("Some Film").await.swap_remove(0);
    let (_, got) = tv.get(&film).await;
    assert!(got == up.film);
    let to = format!("CONNECT {}", up.url.trim_start_matches("http://"));
    let asked = own.requests();
    assert!(asked.iter().all(|r| *r == to), "{asked:?}");
    let asked = systems.requests();
    assert!(!asked.is_empty(), "the system's proxy wasn't asked");
    assert!(
        asked.iter().all(|r| r == "CONNECT seedbox.invalid:443"),
        "{asked:?}"
    );
    // It says which one each goes through, without the password.
    let log = tv.log();
    let said = |url: &str| {
        log.lines()
            .find(|l| l.contains(&format!("url={url}/ ")))
            .unwrap()
    };
    let (first, second) = (said(&up.url), said("https://seedbox.invalid"));
    assert!(
        first.contains("works") && first.contains(&format!("socks5h://{}", own.addr())),
        "{log}"
    );
    assert!(
        second.contains("doesn't work") && second.contains(&set),
        "{log}"
    );
    assert!(!log.contains("hidden"), "{log}");
    tv.stop().await;

    // Without one, `system` goes straight there, and says so.
    let text = home.config(&up, &up.token, "");
    let direct = std::fs::read_to_string(&text).unwrap();
    let system = format!("{{url: '{}', proxy: system}}", up.url);
    std::fs::write(
        &config,
        direct.replacen(&format!("'{}'", up.url), &system, 1),
    )
    .unwrap();
    let tv = Running::start(&config, home.port).await;
    let log = tv.log();
    assert!(
        log.contains("the system has none for this address"),
        "{log}"
    );
    tv.shows("Some Film").await;
    tv.stop().await;
    up.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_says_what_is_missing_or_wrong() {
    let (fine, text) = ends(&["--example"]).await;
    assert!(fine && text.contains("upstream:"), "{text}");
    let (fine, text) = ends(&[]).await;
    assert!(!fine && text.contains("--example"), "{text}");

    let there = tempfile::tempdir().unwrap();
    let up = Upstream::start(there.path()).await;
    let home = Home::new().await;
    let config = home.config(&up, "not-the-token", "");
    let (fine, text) = ends(&["--config", config.to_str().unwrap()]).await;
    assert!(!fine && text.contains("doesn't accept the token"), "{text}");
    assert!(!text.contains("not-the-token"), "{text}");
    up.end().await;
}
