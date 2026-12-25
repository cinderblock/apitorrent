use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use apitorrent_import::transmission::Install;
use serde_json::{Value, json};

use super::*;

type Machine = super::Machine<Install>;

/// `me:s&cret`, as a request carries it.
const AUTHORIZATION: &str = "authorization: Basic bWU6cyZjcmV0";

/// A Transmission's RPC, as far as a take-over uses it.
struct Fake {
    /// The protocol since 4.1; before, it had one of its own.
    json_rpc: bool,
    /// It asks for a login.
    locked: bool,
    /// Answers every request with this instead.
    refuses: Option<u16>,
    /// Changes its session id after each request it accepts.
    changing: bool,
    session: u32,
    /// Id to status: 0 is stopped, 4 downloading, 6 seeding.
    torrents: BTreeMap<String, i64>,
    /// Every request it accepted: the method and its arguments.
    asked: Vec<(String, Value)>,
    logins: u32,
}

impl Fake {
    fn new(json_rpc: bool, torrents: &[(&str, i64)]) -> Self {
        Self {
            json_rpc,
            locked: false,
            refuses: None,
            changing: false,
            session: 1,
            torrents: torrents.iter().map(|&(id, s)| (id.to_owned(), s)).collect(),
            asked: Vec::new(),
            logins: 0,
        }
    }

    /// The ids of each request to stop some.
    fn stops(&self) -> Vec<&Value> {
        self.asked
            .iter()
            .filter(|(method, _)| method.ends_with("stop"))
            .map(|(_, args)| &args["ids"])
            .collect()
    }

    fn call(&mut self, method: &str, args: &Value) -> Option<Value> {
        self.asked.push((method.to_owned(), args.clone()));
        let ids: Vec<&str> = args["ids"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let [get, stop, hash, trackers, announcing] = if self.json_rpc {
            [
                "torrent_get",
                "torrent_stop",
                "hash_string",
                "tracker_stats",
                "announce_state",
            ]
        } else {
            [
                "torrent-get",
                "torrent-stop",
                "hashString",
                "trackerStats",
                "announceState",
            ]
        };
        if method == stop {
            for (id, status) in &mut self.torrents {
                if ids.contains(&id.as_str()) {
                    *status = 0;
                }
            }
            return Some(json!({}));
        }
        if method != get {
            return None;
        }
        // It answers with the fields it knows of those it was asked for.
        let fields = args["fields"].as_array()?;
        let list: Vec<Value> = self
            .torrents
            .iter()
            .filter(|(id, _)| ids.contains(&id.as_str()))
            .map(|(id, status)| {
                let mut all = serde_json::Map::new();
                all.insert(hash.to_owned(), json!(id));
                all.insert("name".to_owned(), json!("film"));
                all.insert("status".to_owned(), json!(status));
                all.insert(trackers.to_owned(), json!([{ announcing: 1 }]));
                all.retain(|k, _| fields.iter().any(|f| f == k.as_str()));
                Value::Object(all)
            })
            .collect();
        Some(json!({ "torrents": list }))
    }
}

impl Answers for Fake {
    fn answer(&mut self, target: &str, head: &str, body: &str) -> (u16, String, String) {
        let plain = |status: u16| (status, String::new(), "<h1>no</h1>".to_owned());
        if target != "/transmission/rpc" {
            return plain(404);
        }
        if let Some(status) = self.refuses {
            return plain(status);
        }
        if self.locked {
            let sent = head.lines().find(|l| l.starts_with("authorization: "));
            self.logins += u32::from(sent.is_some());
            if sent != Some(AUTHORIZATION) {
                return plain(401);
            }
        }
        let session = format!("x-transmission-session-id: s{}", self.session);
        if !head.lines().any(|l| l == session) {
            let mut headers = format!("X-Transmission-Session-Id: s{}\r\n", self.session);
            if self.json_rpc {
                headers.push_str("X-Transmission-Rpc-Version: 6.0.0\r\n");
            }
            return (409, headers, "<h1>409: Conflict</h1>".to_owned());
        }
        self.session += u32::from(self.changing);
        let request: Value = serde_json::from_str(body).unwrap();
        let method = request["method"].as_str().unwrap_or_default();
        let answer = if self.json_rpc {
            assert_eq!(request["jsonrpc"], "2.0");
            match self.call(method, &request["params"]) {
                Some(r) => json!({ "jsonrpc": "2.0", "id": request["id"], "result": r }),
                None => json!({
                    "jsonrpc": "2.0",
                    "id": request["id"],
                    "error": { "code": -32601, "message": "Method not found" },
                }),
            }
        } else {
            match self.call(method, &request["arguments"]) {
                Some(r) => json!({ "result": "success", "arguments": r }),
                None => json!({ "result": "method name not recognized" }),
            }
        };
        (200, String::new(), answer.to_string())
    }
}

/// An installation with these settings, and its daemon running or not.
fn machine(settings: &Value, running: bool) -> Machine {
    let run = |dir: &Path| format!("/usr/bin/transmission-daemon\0-g\0{}\0", dir.display());
    let m = Machine::with("transmission-daemon", running.then_some(&run));
    for d in ["torrents", "resume"] {
        std::fs::create_dir(m.dir.join(d)).unwrap();
    }
    std::fs::write(m.dir.join("settings.json"), settings.to_string()).unwrap();
    m
}

fn listening(port: u16) -> Machine {
    machine(&json!({ "rpc-port": port }), true)
}

/// What its files say about a torrent, written this long ago.
fn save(m: &Machine, id: &str, stopped: bool, minutes: u64) {
    std::fs::write(
        m.dir.join(format!("torrents/{id}.magnet")),
        format!("magnet:?xt=urn:btih:{id}"),
    )
    .unwrap();
    let resume = m.dir.join(format!("resume/{id}.resume"));
    std::fs::write(&resume, format!("d6:pausedi{}ee", i32::from(stopped))).unwrap();
    let file = std::fs::File::options().write(true).open(resume).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(minutes * 60))
        .unwrap();
}

/// In both protocols, also when the session id never lasts.
#[tokio::test]
async fn it_stops_them_and_sees_them_stopped() {
    for json_rpc in [false, true] {
        for changing in [false, true] {
            let mut fake = Fake::new(json_rpc, &[(A, 6), (B, 4)]);
            fake.changing = changing;
            let fake = shared(fake);
            let m = listening(serve(fake.clone()).await);
            assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
            let f = fake.lock().unwrap();
            // Only what it was asked to.
            assert_eq!((f.torrents[A], f.torrents[B]), (0, 4));
            assert_eq!(f.stops(), [&json!([A])]);
        }
    }
}

/// Looking says what runs, queued ones too (3 is waiting to download), and stops nothing.
/// Those it doesn't have are left out.
#[tokio::test]
async fn it_says_what_runs() {
    let fake = shared(Fake::new(true, &[(A, 3), (B, 0)]));
    let m = listening(serve(fake.clone()).await);
    let gone = "c".repeat(40);
    assert_eq!(
        m.look(&[A, B, &gone]).await,
        Ok(vec![(A.to_owned(), true), (B.to_owned(), false)])
    );
    assert!(fake.lock().unwrap().stops().is_empty());
}

/// Transmission stops answering after too many wrong logins.
#[tokio::test]
async fn a_login_is_tried_once() {
    let mut fake = Fake::new(true, &[(A, 6)]);
    fake.locked = true;
    let fake = shared(fake);
    let m = listening(serve(fake.clone()).await);
    save(&m, A, false, 60);

    let e = m.pause(&[A], None).await.unwrap_err();
    assert!(e.to_string().contains("asks for a login"), "{e}");
    let e = m.pause(&[A], Some(&login("wrong"))).await.unwrap_err();
    assert!(e.to_string().contains("refused"), "{e}");
    assert!(!e.to_string().contains("wrong"), "{e}");
    assert_eq!(fake.lock().unwrap().logins, 1);
    assert_eq!(fake.lock().unwrap().torrents[A], 6);

    assert_eq!(
        m.pause(&[A], Some(&login("s&cret"))).await,
        Ok(TakeOver::Paused)
    );
    assert_eq!(fake.lock().unwrap().torrents[A], 0);
}

/// However people copy its address.
#[tokio::test]
async fn it_is_found_at_the_address_given() {
    let fake = shared(Fake::new(true, &[(A, 6)]));
    let port = serve(fake.clone()).await;
    // Its settings say it is off.
    let m = machine(&json!({ "rpc-enabled": false }), true);
    save(&m, A, false, 60);
    for path in [
        "",
        "/",
        "/transmission",
        "/transmission/web/",
        "/transmission/rpc",
    ] {
        fake.lock().unwrap().torrents.insert(A.to_owned(), 6);
        let at = ClientLogin {
            url: Some(format!("http://127.0.0.1:{port}{path}")),
            ..ClientLogin::default()
        };
        assert_eq!(
            m.pause(&[A], Some(&at)).await,
            Ok(TakeOver::Paused),
            "{path}"
        );
        assert_eq!(fake.lock().unwrap().torrents[A], 0, "{path}");
    }
}

#[tokio::test]
async fn a_refusal_says_what_to_do() {
    for (status, want) in [
        (403, "add it to Transmission's whitelist"),
        (421, "host whitelist"),
        (404, "no Transmission at that path"),
        (500, "it answered HTTP 500"),
    ] {
        let mut fake = Fake::new(true, &[(A, 6)]);
        fake.refuses = Some(status);
        let m = listening(serve(shared(fake)).await);
        save(&m, A, false, 60);
        let e = m.pause(&[A], None).await.unwrap_err();
        assert!(e.to_string().contains(want), "{status}: {e}");
    }
}

#[tokio::test]
async fn another_transmission_is_not_believed() {
    let m = listening(serve(shared(Fake::new(true, &[(B, 6)]))).await);
    save(&m, A, false, 60);
    for e in [
        m.pause(&[A], None).await.unwrap_err(),
        m.recheck(&[A]).await.unwrap_err(),
    ] {
        assert!(e.to_string().contains("another Transmission"), "{e}");
    }
}

/// A stop is saved at once, and a start within six minutes: only a stop saved longer ago
/// than that still holds.
#[tokio::test]
async fn without_remote_access_its_files_answer() {
    let m = machine(&json!({ "rpc-enabled": false }), true);
    for (stopped, minutes) in [(false, 60), (true, 1)] {
        save(&m, A, stopped, minutes);
        for e in [
            m.pause(&[A], None).await.unwrap_err(),
            m.recheck(&[A]).await.unwrap_err(),
        ] {
            assert!(
                e.to_string().contains("remote access") && e.to_string().contains("is off"),
                "{e}"
            );
        }
    }
    save(&m, A, true, 60);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    // It has removed the other one.
    assert_eq!(m.recheck(&[A, B]).await, Ok(vec![B.to_owned()]));
}

#[tokio::test]
async fn one_that_is_not_running_is_taken_over() {
    let m = machine(&json!({}), false);
    save(&m, A, false, 60);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::NotRunning));
    // It may start again: keep asking.
    assert_eq!(m.recheck(&[A]).await, Ok(Vec::new()));
}

#[tokio::test]
async fn a_recheck_stops_what_was_resumed_there() {
    for json_rpc in [false, true] {
        let fake = shared(Fake::new(json_rpc, &[(A, 6), (B, 0)]));
        let m = listening(serve(fake.clone()).await);
        let gone = "c".repeat(40);
        assert_eq!(m.recheck(&[A, B, &gone]).await, Ok(vec![gone]));
        let f = fake.lock().unwrap();
        assert_eq!(f.torrents[A], 0);
        assert_eq!(f.stops(), [&json!([A])]);
    }
}

#[tokio::test]
async fn it_says_up_front_whether_it_can_be_asked() {
    let off = json!({ "rpc-enabled": false });
    assert_eq!(machine(&off, false).reach().await, ClientReach::NotRunning);
    assert!(matches!(
        machine(&off, true).reach().await,
        ClientReach::Unreachable { message } if message.to_string().contains("is off")
    ));
    for (locked, want) in [(false, ClientReach::Ready), (true, ClientReach::NeedsLogin)] {
        let mut fake = Fake::new(true, &[]);
        fake.locked = locked;
        assert_eq!(listening(serve(shared(fake)).await).reach().await, want);
    }
}

/// On a socket instead of a port.
#[cfg(unix)]
#[tokio::test]
async fn it_is_reached_through_its_socket() {
    let fake = shared(Fake::new(true, &[(A, 6)]));
    let port = serve(fake.clone()).await;
    let m = machine(&json!({}), true);
    let socket = m.root.path().join("rpc.sock");
    let settings = json!({ "rpc-bind-address": format!("unix:{}", socket.display()) });
    std::fs::write(m.dir.join("settings.json"), settings.to_string()).unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut to = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
            });
        }
    });
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    assert_eq!(fake.lock().unwrap().torrents[A], 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_on_another_machine_is_stopped_there() {
    let fake = shared(Fake::new(true, &[(A, 6), (B, 6)]));
    let m = listening(serve(fake.clone()).await);
    assert_eq!(m.pause_there(&[A], None).await, Ok(TakeOver::Paused));
    let f = fake.lock().unwrap();
    assert_eq!((f.torrents[A], f.torrents[B]), (0, 6));
}
