use std::collections::BTreeMap;

use apitorrent_import::biglybt::{Biglybt, Vuze};
use serde_json::{Value, json};

use super::*;

/// Its plugin for remote control, as far as a take-over uses it.
struct Fake {
    /// It asks for a login.
    locked: bool,
    /// Answers every request with this instead.
    refuses: Option<u16>,
    /// Id to the client's own state: 50 is downloading, 60 seeding, 65 stopping, 70 stopped,
    /// 75 queued.
    torrents: BTreeMap<String, i64>,
    /// The ids of each request to stop some.
    stops: Vec<Value>,
}

impl Fake {
    fn new(torrents: &[(&str, i64)]) -> Self {
        Self {
            locked: false,
            refuses: None,
            torrents: torrents.iter().map(|&(id, s)| (id.to_owned(), s)).collect(),
            stops: Vec::new(),
        }
    }
}

impl Answers for Fake {
    fn answer(&mut self, target: &str, head: &str, body: &str) -> (u16, String, String) {
        assert_eq!(target, "/transmission/rpc");
        let plain = |status: u16| (status, String::new(), "no".to_owned());
        if let Some(status) = self.refuses {
            return plain(status);
        }
        if self.locked && !head.contains("authorization: Basic ") {
            return plain(401);
        }
        if !head.contains("x-transmission-session-id: s1") {
            let session = "X-Transmission-Session-Id: s1\r\n".to_owned();
            return (409, session, "no".to_owned());
        }
        let request: Value = serde_json::from_str(body).unwrap();
        let args = &request["arguments"];
        // One that isn't in capitals it doesn't know.
        let asked = |id: &str| {
            let id = id.to_uppercase();
            args["ids"].as_array().unwrap().iter().any(|i| *i == id)
        };
        let list: Vec<Value> = self
            .torrents
            .iter_mut()
            .filter(|(id, _)| asked(id))
            .map(|(id, state)| {
                // Stopping takes it a moment.
                if *state == 65 {
                    *state = 70;
                    return json!({
                        "hashString": id.to_uppercase(), "name": "film",
                        "status": 0, "status.biglybt": 65, "trackerStats": [],
                    });
                }
                let status = match *state {
                    50 => 4,
                    60 => 6,
                    70 => 0,
                    _ => 3,
                };
                json!({
                    "hashString": id.to_uppercase(), "name": "film",
                    "status": status, "status.biglybt": *state, "trackerStats": [],
                })
            })
            .collect();
        let answer = match request["method"].as_str().unwrap() {
            "torrent-get" => json!({ "torrents": list }),
            "torrent-stop" => {
                self.stops.push(args["ids"].clone());
                for (id, state) in &mut self.torrents {
                    if asked(id) && *state != 70 {
                        *state = 65;
                    }
                }
                json!({})
            }
            other => panic!("{other}"),
        };
        let answer = json!({ "result": "success", "arguments": answer });
        (200, String::new(), answer.to_string())
    }
}

/// An installation with these settings and these torrents on its list, and the client running
/// or not.
fn machine<I: Installation>(settings: &str, ids: &[&str], running: bool) -> Machine<I> {
    let class = "com.biglybt.ui.Main";
    let run = |dir: &Path| {
        format!(
            "java\0-cp\0x.jar\0-Dbiglybt.config.path={}\0{class}\0",
            dir.display()
        )
    };
    let m = Machine::with("BiglyBT", running.then_some(&run));
    std::fs::write(m.dir.join("biglybt.config"), format!("d{settings}e")).unwrap();
    let mut list = b"d9:downloadsl".to_vec();
    for id in ids {
        let byte = u8::from_str_radix(&id[..2], 16).unwrap();
        list.extend_from_slice(b"d5:statei70e12:torrent_hash20:");
        list.extend_from_slice(&[byte; 20]);
        list.push(b'e');
    }
    list.extend_from_slice(b"ee");
    std::fs::write(m.dir.join("downloads.config"), list).unwrap();
    m
}

fn listening(port: u16, ids: &[&str]) -> Machine<Biglybt> {
    machine(&format!("19:Plugin.xmwebui.Porti{port}e"), ids, true)
}

#[tokio::test]
async fn it_stops_them_and_sees_them_stopped() {
    let fake = shared(Fake::new(&[(A, 60), (B, 50)]));
    let m = listening(serve(fake.clone()).await, &[A, B]);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    let f = fake.lock().unwrap();
    // It said 0 while it was still stopping, and wasn't believed.
    assert_eq!((f.torrents[A], f.torrents[B]), (70, 50));
    assert_eq!(f.stops, [json!([A.to_uppercase()])]);
}

#[tokio::test]
async fn it_says_what_runs() {
    let fake = shared(Fake::new(&[(A, 75), (B, 70)]));
    let m = listening(serve(fake.clone()).await, &[A, B]);
    assert_eq!(
        m.look(&[A, B, &"c".repeat(40)]).await,
        Ok(vec![(A.to_owned(), true), (B.to_owned(), false)])
    );
    assert!(fake.lock().unwrap().stops.is_empty());
}

#[tokio::test]
async fn a_recheck_stops_what_was_resumed_there() {
    let fake = shared(Fake::new(&[(A, 60), (B, 70)]));
    let m = listening(serve(fake.clone()).await, &[A, B]);
    let gone = "c".repeat(40);
    assert_eq!(m.recheck(&[A, B, &gone]).await, Ok(vec![gone]));
    assert_eq!(fake.lock().unwrap().stops, [json!([A.to_uppercase()])]);
}

/// Without the plugin it has to be closed, even where its files have them stopped: those are
/// minutes behind.
#[tokio::test]
async fn without_its_plugin_it_has_to_be_closed() {
    for (settings, want) in [
        ("", "isn't installed"),
        ("21:Plugin.xmwebui.Enablei0e", "is off"),
    ] {
        let m = machine::<Biglybt>(settings, &[A], true);
        for e in [
            m.pause(&[A], None).await.unwrap_err(),
            m.recheck(&[A]).await.unwrap_err(),
        ] {
            assert!(
                e.to_string().contains(want) && e.to_string().contains("Or close BiglyBT"),
                "{e}"
            );
        }
        assert!(matches!(
            m.reach().await,
            ClientReach::Unreachable { message } if message.to_string().contains(want)
        ));
    }
    let closed = machine::<Biglybt>("", &[A], false);
    assert_eq!(closed.pause(&[A], None).await, Ok(TakeOver::NotRunning));
    assert_eq!(closed.reach().await, ClientReach::NotRunning);
}

#[tokio::test]
async fn a_refusal_says_what_to_do() {
    let mut fake = Fake::new(&[(A, 60)]);
    fake.locked = true;
    let m = listening(serve(shared(fake)).await, &[A]);
    assert_eq!(m.reach().await, ClientReach::NeedsLogin);
    assert_eq!(
        m.pause(&[A], Some(&login("s&cret"))).await,
        Ok(TakeOver::Paused)
    );
    for (status, want) in [(403, "access list"), (404, "no BiglyBT at that path")] {
        let mut fake = Fake::new(&[(A, 60)]);
        fake.refuses = Some(status);
        let m = listening(serve(shared(fake)).await, &[A]);
        let e = m.pause(&[A], None).await.unwrap_err();
        assert!(
            e.to_string().contains(want) && !e.to_string().contains("Transmission"),
            "{e}"
        );
    }
}

#[tokio::test]
async fn another_one_is_not_believed() {
    let m = listening(serve(shared(Fake::new(&[(B, 60)]))).await, &[A]);
    let e = m.pause(&[A], None).await.unwrap_err();
    assert!(e.to_string().contains("another BiglyBT"), "{e}");
}

/// Its plugin doesn't pass a stop on to a magnet link without its metadata, so that one is
/// told apart from the others.
#[tokio::test]
async fn a_magnet_link_goes_on_until_it_is_closed() {
    let m = machine::<Biglybt>(
        &format!(
            "27:MagnetPlugin.active.magnetsd1:md4:hash20:{}ee",
            "b".repeat(20)
        ),
        &[A],
        false,
    );
    let origin = apitorrent_types::ImportOrigin::here(
        apitorrent_types::ClientKind::Biglybt,
        m.dir.to_string_lossy().into_owned(),
    );
    let magnet = "62".repeat(20);
    let held =
        crate::clients::until_closed(&Host::here(), &origin, &[A.to_owned(), magnet.clone()]).await;
    assert_eq!(held.into_iter().collect::<Vec<_>>(), [magnet]);
}

/// A BiglyBT that runs says nothing about a Vuze.
#[tokio::test]
async fn vuze_is_told_apart() {
    let m = machine::<Vuze>("", &[A], true);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::NotRunning));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_on_another_machine_is_stopped_there() {
    let fake = shared(Fake::new(&[(A, 60), (B, 50)]));
    let m = listening(serve(fake.clone()).await, &[A, B]);
    assert_eq!(m.pause_there(&[A], None).await, Ok(TakeOver::Paused));
    let f = fake.lock().unwrap();
    assert_eq!((f.torrents[A], f.torrents[B]), (70, 50));
}
