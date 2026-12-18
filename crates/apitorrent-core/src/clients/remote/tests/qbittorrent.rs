use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use apitorrent_import::qbittorrent::Install;

use super::super::*;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// How a [`Fake`] lets callers in.
#[derive(Clone, Copy, PartialEq)]
enum Door {
    /// Anyone (its "bypass for localhost").
    Open,
    Login,
    Key,
    Banned,
}

/// A qBittorrent's Web API, as far as a take-over uses it.
struct Fake {
    door: Door,
    /// 5.x has `torrents/stop`; before, it was `torrents/pause`.
    old: bool,
    /// Never does what it is asked.
    stubborn: bool,
    /// Id to state.
    torrents: BTreeMap<String, &'static str>,
    /// Every request: its path, and its form or query.
    asked: Vec<String>,
    logins: u32,
}

type Shared = Arc<Mutex<Fake>>;

impl Fake {
    fn new(door: Door, torrents: &[(&str, &'static str)]) -> Self {
        Self {
            door,
            old: false,
            stubborn: false,
            torrents: torrents
                .iter()
                .map(|(id, s)| ((*id).to_owned(), *s))
                .collect(),
            asked: Vec::new(),
            logins: 0,
        }
    }

    /// Status, an extra header line, body.
    fn answer(&mut self, path: &str, fields: &str, head: &str) -> (u16, &'static str, String) {
        self.asked.push(format!("{path} {fields}"));
        let plain = |status, body: &str| (status, "", body.to_owned());
        if path == "auth/login" {
            self.logins += 1;
            return match self.door {
                Door::Banned => plain(403, "banned"),
                _ if fields == "username=me&password=s%26cret" => (
                    200,
                    "Set-Cookie: SID=abc; HttpOnly; path=/\r\n",
                    "Ok.".to_owned(),
                ),
                _ => plain(200, "Fails."),
            };
        }
        let head = head.to_ascii_lowercase();
        let let_in = match self.door {
            Door::Open => true,
            Door::Key => head.contains("authorization: bearer qbt_key"),
            Door::Login | Door::Banned => head.contains("cookie: sid=abc"),
        };
        if !let_in {
            return plain(403, "Forbidden");
        }
        let hashes: Vec<String> = fields
            .split_once('=')
            .map(|(_, v)| v.split("%7C").map(str::to_owned).collect())
            .unwrap_or_default();
        match path {
            "app/version" => plain(200, if self.old { "v4.6.7" } else { "v5.1.2" }),
            "torrents/info" => {
                let list: Vec<_> = self
                    .torrents
                    .iter()
                    .filter(|(id, _)| hashes.contains(id))
                    .map(|(id, s)| serde_json::json!({ "hash": id, "name": "film", "state": s }))
                    .collect();
                plain(200, &serde_json::Value::from(list).to_string())
            }
            "torrents/stop" if self.old => plain(404, ""),
            "torrents/stop" | "torrents/pause" => {
                if !self.stubborn {
                    let stopped = if self.old { "pausedUP" } else { "stoppedUP" };
                    for (id, s) in &mut self.torrents {
                        if hashes.contains(id) {
                            *s = stopped;
                        }
                    }
                }
                plain(200, "")
            }
            "torrents/trackers" => plain(200, r#"[{"url":"** [DHT] **","status":2}]"#),
            "auth/logout" => plain(200, ""),
            _ => plain(404, ""),
        }
    }
}

/// Serve `fake` on a port of its own; returns the port.
async fn serve(fake: Shared) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let fake = fake.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let (head, body) = loop {
                    if tcp.read_buf(&mut got).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length: usize = head
                        .lines()
                        .find_map(|l| {
                            let (name, value) = l.split_once(": ")?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.parse().ok())?
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let target = head.split(' ').nth(1).unwrap_or_default();
                let path = target.trim_start_matches("/api/v2/");
                let (path, query) = path.split_once('?').unwrap_or((path, ""));
                let fields = if body.is_empty() { query } else { &body };
                let (status, header, answer) = fake.lock().unwrap().answer(path, fields, &head);
                let _ = tcp
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\n{header}Content-Length: {}\r\n\
                             Connection: close\r\n\r\n{answer}",
                            answer.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    port
}

/// A machine with one installation, and its qBittorrent running or not.
struct Machine {
    root: tempfile::TempDir,
    places: Places,
}

impl Machine {
    fn new(conf: &str, running: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("home/.config/qBittorrent");
        std::fs::create_dir_all(dir.join("BT_backup")).unwrap();
        std::fs::write(dir.join("qBittorrent.conf"), conf).unwrap();
        let proc = root.path().join("proc");
        std::fs::create_dir_all(&proc).unwrap();
        if running {
            let p = proc.join("12");
            std::fs::create_dir(&p).unwrap();
            std::fs::write(p.join("cmdline"), "/usr/bin/qbittorrent\0").unwrap();
            let home = root.path().join("home");
            std::fs::write(
                p.join("environ"),
                format!(
                    "HOME={0}\0XDG_CONFIG_HOME={0}/.config\0APPDATA={0}/.config\0",
                    home.display()
                ),
            )
            .unwrap();
        }
        Self {
            places: Places {
                proc: Some(proc),
                ..Places::default()
            },
            root,
        }
    }

    fn with_web_ui(port: u16, more: &str) -> Self {
        Self::new(&format!("[WebUI]\nEnabled=true\nPort={port}\n{more}"), true)
    }

    fn dir(&self) -> std::path::PathBuf {
        self.root.path().join("home/.config/qBittorrent")
    }

    /// What its files say about a torrent.
    fn save(&self, id: &str, stopped: bool) {
        let (paused, auto) = if stopped { (1, 0) } else { (0, 1) };
        std::fs::write(
            self.dir().join(format!("BT_backup/{id}.fastresume")),
            format!("d12:auto_managedi{auto}e6:pausedi{paused}ee"),
        )
        .unwrap();
    }

    async fn pause(&self, ids: &[&str], login: Option<&ClientLogin>) -> Result<TakeOver, String> {
        let ids: Vec<String> = ids.iter().map(|&i| i.to_owned()).collect();
        pause_on::<Install>(&self.places, &self.dir(), &ids, login).await
    }

    async fn recheck(&self, ids: &[&str]) -> Result<Vec<String>, String> {
        let ids: Vec<String> = ids.iter().map(|&i| i.to_owned()).collect();
        recheck_on::<Install>(&self.places, &self.dir(), &ids).await
    }
}

fn login(password: &str) -> ClientLogin {
    ClientLogin {
        url: None,
        username: "me".to_owned(),
        password: password.to_owned(),
    }
}

fn shared(fake: Fake) -> Shared {
    Arc::new(Mutex::new(fake))
}

#[tokio::test]
async fn it_stops_them_and_sees_them_stopped() {
    for old in [false, true] {
        let mut fake = Fake::new(Door::Open, &[(A, "uploading"), (B, "downloading")]);
        fake.old = old;
        let fake = shared(fake);
        let m = Machine::with_web_ui(serve(fake.clone()).await, "");
        assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
        let f = fake.lock().unwrap();
        assert_eq!(f.torrents[A], if old { "pausedUP" } else { "stoppedUP" });
        // Only what it was asked to.
        assert_eq!(f.torrents[B], "downloading");
        assert_eq!(f.logins, 0);
    }
}

#[tokio::test]
async fn a_login_is_used_once_and_ended() {
    let fake = shared(Fake::new(Door::Login, &[(A, "stalledUP")]));
    let m = Machine::with_web_ui(serve(fake.clone()).await, "");
    m.save(A, false);

    let e = m.pause(&[A], None).await.unwrap_err();
    assert!(e.contains("asks for a login"), "{e}");
    // One refusal is all it risks: more would have this address banned.
    let e = m.pause(&[A], Some(&login("wrong"))).await.unwrap_err();
    assert!(e.contains("refused"), "{e}");
    assert!(!e.contains("wrong"), "{e}");
    assert_eq!(fake.lock().unwrap().logins, 1);
    assert_eq!(fake.lock().unwrap().torrents[A], "stalledUP");

    assert_eq!(
        m.pause(&[A], Some(&login("s&cret"))).await,
        Ok(TakeOver::Paused)
    );
    let f = fake.lock().unwrap();
    assert_eq!((f.logins, f.torrents[A]), (2, "stoppedUP"));
    assert!(f.asked.last().unwrap().starts_with("auth/logout"));
}

#[tokio::test]
async fn a_banned_address_is_told_so() {
    let fake = shared(Fake::new(Door::Banned, &[(A, "stalledUP")]));
    let m = Machine::with_web_ui(serve(fake).await, "");
    m.save(A, false);
    let e = m.pause(&[A], Some(&login("s&cret"))).await.unwrap_err();
    assert!(e.contains("banned"), "{e}");
}

/// Its own API key goes to its own address, and nowhere else.
#[tokio::test]
async fn its_own_api_key_lets_us_in() {
    let fake = shared(Fake::new(Door::Key, &[(A, "uploading")]));
    let port = serve(fake.clone()).await;
    let m = Machine::with_web_ui(port, "APIKey=qbt_key\n");
    m.save(A, false);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    fake.lock()
        .unwrap()
        .torrents
        .insert(A.to_owned(), "uploading");
    let elsewhere = ClientLogin {
        url: Some(format!("http://127.0.0.1:{port}")),
        ..ClientLogin::default()
    };
    let e = m.pause(&[A], Some(&elsewhere)).await.unwrap_err();
    assert!(e.contains("asks for a login"), "{e}");
}

#[tokio::test]
async fn one_that_keeps_running_is_seen() {
    let mut fake = Fake::new(Door::Open, &[(A, "uploading"), (B, "error")]);
    fake.stubborn = true;
    let m = Machine::with_web_ui(serve(shared(fake)).await, "");
    let install = Install::locate(&m.dir()).unwrap();
    let web = Install::connect(Some(&install), None, None).await.unwrap();
    let ids = [A.to_owned(), B.to_owned()];
    web.stop(&ids).await.unwrap();
    let running = wait_until_stopped(&web, &ids, Duration::from_millis(1))
        .await
        .unwrap();
    let running: Vec<_> = running.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(running, [A]);
}

/// The Web API answers, and it isn't this installation's.
#[tokio::test]
async fn another_qbittorrent_is_not_believed() {
    let fake = shared(Fake::new(Door::Open, &[(B, "uploading")]));
    let m = Machine::with_web_ui(serve(fake).await, "");
    m.save(A, false);
    for e in [
        m.pause(&[A], None).await.unwrap_err(),
        m.recheck(&[A]).await.unwrap_err(),
    ] {
        assert!(e.contains("another qBittorrent"), "{e}");
    }
}

#[tokio::test]
async fn one_that_is_not_running_is_taken_over() {
    let m = Machine::new("", false);
    m.save(A, false);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::NotRunning));
    assert_eq!(m.pause(&[], None).await, Ok(TakeOver::Paused));
    // It may start again: keep asking.
    assert_eq!(m.recheck(&[A]).await, Ok(Vec::new()));
    let gone = m.root.path().join("gone");
    assert_eq!(
        recheck_on::<Install>(&m.places, &gone, &[A.to_owned()]).await,
        Ok(vec![A.to_owned()])
    );
}

/// With its Web UI off, what it saved decides.
#[tokio::test]
async fn without_a_web_ui_its_files_answer() {
    let m = Machine::new("", true);
    m.save(A, false);
    for e in [
        m.pause(&[A], None).await.unwrap_err(),
        m.recheck(&[A]).await.unwrap_err(),
    ] {
        assert!(e.contains("Web UI") && e.contains("is off"), "{e}");
    }
    m.save(A, true);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    // It has removed the other one.
    assert_eq!(m.recheck(&[A, B]).await, Ok(vec![B.to_owned()]));
    // Its torrents' folder isn't there to ask.
    std::fs::rename(m.dir().join("BT_backup"), m.dir().join("away")).unwrap();
    assert!(m.recheck(&[A]).await.is_err());
}

#[tokio::test]
async fn a_recheck_stops_what_was_resumed_there() {
    let fake = shared(Fake::new(Door::Open, &[(A, "uploading"), (B, "stoppedUP")]));
    let m = Machine::with_web_ui(serve(fake.clone()).await, "");
    let gone = "c".repeat(40);
    assert_eq!(m.recheck(&[A, B, &gone]).await, Ok(vec![gone]));
    let f = fake.lock().unwrap();
    assert_eq!(f.torrents[A], "stoppedUP");
    let stops: Vec<_> = f
        .asked
        .iter()
        .filter(|a| a.starts_with("torrents/stop"))
        .collect();
    assert_eq!(stops, [&format!("torrents/stop hashes={A}")]);
}

#[tokio::test]
async fn it_says_up_front_whether_it_can_be_asked() {
    let reach = async |m: &Machine| probe_on::<Install>(&m.places, &m.dir()).await;
    assert_eq!(
        reach(&Machine::new("", false)).await,
        ClientReach::NotRunning
    );
    assert!(matches!(
        reach(&Machine::new("", true)).await,
        ClientReach::Unreachable { message } if message.contains("is off")
    ));
    for (door, want) in [
        (Door::Open, ClientReach::Ready),
        (Door::Login, ClientReach::NeedsLogin),
    ] {
        let port = serve(shared(Fake::new(door, &[]))).await;
        assert_eq!(reach(&Machine::with_web_ui(port, "")).await, want);
    }
}
