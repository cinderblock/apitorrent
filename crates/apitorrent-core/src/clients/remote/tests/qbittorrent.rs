use std::collections::BTreeMap;

use apitorrent_import::line::Line;
use apitorrent_import::qbittorrent::Install;

use super::*;

type Machine = super::Machine<Install>;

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
}

impl Answers for Fake {
    fn answer(&mut self, target: &str, head: &str, body: &str) -> (u16, String, String) {
        let path = target.trim_start_matches("/api/v2/");
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let fields = if body.is_empty() { query } else { body };
        self.asked.push(format!("{path} {fields}"));
        let plain = |status, body: &str| (status, String::new(), body.to_owned());
        if path == "auth/login" {
            self.logins += 1;
            return match self.door {
                Door::Banned => plain(403, "banned"),
                _ if fields == "username=me&password=s%26cret" => (
                    200,
                    "Set-Cookie: SID=abc; HttpOnly; path=/\r\n".to_owned(),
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

/// An installation with these settings, and its qBittorrent running or not.
fn machine(conf: &str, running: bool) -> Machine {
    let run = |_: &Path| "/usr/bin/qbittorrent\0".to_owned();
    let m = Machine::with("qBittorrent", running.then_some(&run));
    std::fs::create_dir_all(m.dir.join("BT_backup")).unwrap();
    std::fs::write(m.dir.join("qBittorrent.conf"), conf).unwrap();
    m
}

fn with_web_ui(port: u16, more: &str) -> Machine {
    machine(&format!("[WebUI]\nEnabled=true\nPort={port}\n{more}"), true)
}

/// What its files say about a torrent.
fn save(m: &Machine, id: &str, stopped: bool) {
    let (paused, auto) = if stopped { (1, 0) } else { (0, 1) };
    std::fs::write(
        m.dir.join(format!("BT_backup/{id}.fastresume")),
        format!("d12:auto_managedi{auto}e6:pausedi{paused}ee"),
    )
    .unwrap();
}

#[tokio::test]
async fn it_stops_them_and_sees_them_stopped() {
    for old in [false, true] {
        let mut fake = Fake::new(Door::Open, &[(A, "uploading"), (B, "downloading")]);
        fake.old = old;
        let fake = shared(fake);
        let m = with_web_ui(serve(fake.clone()).await, "");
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
    let m = with_web_ui(serve(fake.clone()).await, "");
    save(&m, A, false);

    let e = m.pause(&[A], None).await.unwrap_err();
    assert!(e.to_string().contains("asks for a login"), "{e}");
    // One refusal is all it risks: more would have this address banned.
    let e = m.pause(&[A], Some(&login("wrong"))).await.unwrap_err();
    assert!(e.to_string().contains("refused"), "{e}");
    assert!(!e.to_string().contains("wrong"), "{e}");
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
    let m = with_web_ui(serve(fake).await, "");
    save(&m, A, false);
    let e = m.pause(&[A], Some(&login("s&cret"))).await.unwrap_err();
    assert!(e.to_string().contains("banned"), "{e}");
}

/// Its own API key goes to its own address, and nowhere else.
#[tokio::test]
async fn its_own_api_key_lets_us_in() {
    let fake = shared(Fake::new(Door::Key, &[(A, "uploading")]));
    let port = serve(fake.clone()).await;
    let m = with_web_ui(port, "APIKey=qbt_key\n");
    save(&m, A, false);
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
    assert!(e.to_string().contains("asks for a login"), "{e}");
}

#[tokio::test]
async fn one_that_keeps_running_is_seen() {
    let mut fake = Fake::new(Door::Open, &[(A, "uploading"), (B, "error")]);
    fake.stubborn = true;
    let m = with_web_ui(serve(shared(fake)).await, "");
    let install = Install::locate(&m.places.files, &m.dir).unwrap();
    let way = Install::way(Some(&install), None, None).unwrap();
    let web = Install::connect(&Line::here(), way).await.unwrap();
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
    let m = with_web_ui(serve(fake).await, "");
    save(&m, A, false);
    for e in [
        m.pause(&[A], None).await.unwrap_err(),
        m.recheck(&[A]).await.unwrap_err(),
    ] {
        assert!(e.to_string().contains("another qBittorrent"), "{e}");
    }
}

#[tokio::test]
async fn one_that_is_not_running_is_taken_over() {
    let m = machine("", false);
    save(&m, A, false);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::NotRunning));
    assert_eq!(m.pause(&[], None).await, Ok(TakeOver::Paused));
    // It may start again: keep asking.
    assert_eq!(m.recheck(&[A]).await, Ok(Vec::new()));
    let gone = m.root.path().join("gone");
    assert_eq!(
        recheck::<Install>(&m.host(), &gone, &[A.to_owned()]).await,
        Ok(Rechecked::released(vec![A.to_owned()]))
    );
}

/// With its Web UI off, what it saved decides.
#[tokio::test]
async fn without_a_web_ui_its_files_answer() {
    let m = machine("", true);
    save(&m, A, false);
    for e in [
        m.pause(&[A], None).await.unwrap_err(),
        m.recheck(&[A]).await.unwrap_err(),
    ] {
        assert!(
            e.to_string().contains("Web UI") && e.to_string().contains("is off"),
            "{e}"
        );
    }
    save(&m, A, true);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    // It has removed the other one.
    assert_eq!(m.recheck(&[A, B]).await, Ok(vec![B.to_owned()]));
    // Its torrents' folder isn't there to ask.
    std::fs::rename(m.dir.join("BT_backup"), m.dir.join("away")).unwrap();
    assert!(m.recheck(&[A]).await.is_err());
}

#[tokio::test]
async fn a_recheck_stops_what_was_resumed_there() {
    let fake = shared(Fake::new(Door::Open, &[(A, "uploading"), (B, "stoppedUP")]));
    let m = with_web_ui(serve(fake.clone()).await, "");
    let gone = "c".repeat(40);
    let ids = [A.to_owned(), B.to_owned(), gone.clone()];
    assert_eq!(
        recheck::<Install>(&m.host(), &m.dir, &ids).await,
        Ok(Rechecked {
            released: vec![gone],
            stopped: vec![A.to_owned()],
        })
    );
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
    assert_eq!(machine("", false).reach().await, ClientReach::NotRunning);
    assert!(matches!(
        machine("", true).reach().await,
        ClientReach::Unreachable { message } if message.to_string().contains("is off")
    ));
    for (door, want) in [
        (Door::Open, ClientReach::Ready),
        (Door::Login, ClientReach::NeedsLogin),
    ] {
        let port = serve(shared(Fake::new(door, &[]))).await;
        assert_eq!(with_web_ui(port, "").reach().await, want);
    }
}

/// It is asked from there, also with what its files there say about getting in.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_on_another_machine_is_stopped_there() {
    let fake = shared(Fake::new(Door::Key, &[(A, "uploading")]));
    let m = with_web_ui(serve(fake.clone()).await, "APIKey=qbt_key\n");
    save(&m, A, false);
    let there = m.elsewhere(false).await;
    let seen = look::<Install>(&there, &m.dir, &[A.to_owned()], None).await;
    assert_eq!(seen, Ok(HashMap::from([(A.to_owned(), true)])));
    assert_eq!(probe::<Install>(&there, &m.dir).await, ClientReach::Ready);
    assert_eq!(m.pause_there(&[A], None).await, Ok(TakeOver::Paused));
    assert_eq!(fake.lock().unwrap().torrents[A], "stoppedUP");
}

/// That machine connects to nothing for us: then what it saved says whether they stopped, as
/// it is at that moment.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn where_it_cannot_be_asked_its_files_there_answer() {
    let fake = shared(Fake::new(Door::Open, &[(A, "uploading")]));
    let port = serve(fake).await;
    let m = with_web_ui(port, "");
    let there = m.elsewhere(true).await;
    let ids = [A.to_owned()];
    save(&m, A, false);
    let e = pause::<Install>(&there, &m.dir, &ids, None).await;
    let e = e.unwrap_err();
    assert!(e.to_string().contains("doesn't allow connections"), "{e}");
    // At an address the user gave it is asked from here, but here is another machine.
    let given = ClientLogin {
        url: Some(format!("http://127.0.0.1:{port}")),
        ..ClientLogin::default()
    };
    let e = pause::<Install>(&there, &m.dir, &ids, Some(&given)).await;
    assert!(
        e.unwrap_err()
            .to_string()
            .contains("doesn't allow connections")
    );
    save(&m, A, true);
    let done = pause::<Install>(&there, &m.dir, &ids, None).await;
    assert_eq!(done, Ok(TakeOver::Paused));
}

/// Its process isn't seen there, and nothing says that all processes are.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_that_may_run_there_is_not_taken_over() {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let m = machine(&format!("[WebUI]\nEnabled=true\nPort={port}\n"), false);
    save(&m, A, false);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::NotRunning));
    let e = m.pause_there(&[A], None).await.unwrap_err();
    assert!(e.to_string().contains("nothing answers"), "{e}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_lost_connection_is_no_answer() {
    let m = machine("", false);
    save(&m, A, true);
    let machine = Arc::new(Folder::new(Path::new("/")));
    let host = Host::other(machine.clone(), m.root.path()).await.unwrap();
    machine
        .lost
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let e = pause::<Install>(&host, &m.dir, &[A.to_owned()], None).await;
    assert!(e.unwrap_err().to_string().contains("connection was lost"));
}
