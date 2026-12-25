//! Whole moves from a qBittorrent on another machine, stopped at every step. The machine is a
//! folder here, and the qBittorrent a fake of its Web API.

use apitorrent_text::Text;
use std::collections::{BTreeMap, VecDeque};
use std::fs;

use apitorrent_bencode::OwnedValue;
use apitorrent_engine::SessionConfig;
use apitorrent_import::machine::Machine;
use apitorrent_import::testing::Folder;
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_ssh::ConnectError;
use apitorrent_types::moves::RemoteMachine;
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{Job, TorrentState, TorrentSummary};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::{CoreConfig, Key};

const PIECE: usize = 16 << 10;
const CONFIG: &str = "/home/me/.config/qBittorrent";

/// No piece of it is in any other: a piece that is here already isn't downloaded, so an
/// unfinished torrent would have more than it had there.
fn data(len: usize, seed: &str) -> Vec<u8> {
    (0..len.div_ceil(32))
        .flat_map(|i| Sha256::digest(format!("{seed} {i}")))
        .take(len)
        .collect()
}

/// When a connection breaks.
#[derive(Clone, Copy, Debug)]
enum Breaks {
    /// It can't be made: the login is refused.
    Refused,
    /// The machine doesn't answer.
    Silent,
    /// After this many requests.
    Requests(usize),
    /// After this many bytes.
    Bytes(usize),
}

/// What is true of a torrent there.
struct There {
    id: String,
    files: Vec<(String, Vec<u8>)>,
    save: &'static str,
}

/// The other machine, and this one.
struct World {
    root: tempfile::TempDir,
    /// The qBittorrent's torrents, by id: whether they run.
    client: Arc<Mutex<BTreeMap<String, bool>>>,
    /// The next connections, in order. After these, all work.
    connections: Arc<Mutex<VecDeque<Breaks>>>,
    /// The last machine that was connected to.
    last: Arc<Mutex<Option<Arc<Folder>>>>,
}

impl World {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let client: Arc<Mutex<BTreeMap<String, bool>>> = Arc::default();
        let port = serve(client.clone()).await;
        let w = Self {
            root,
            client,
            connections: Arc::default(),
            last: Arc::default(),
        };
        let dir = w.there(CONFIG);
        fs::create_dir_all(dir.join("BT_backup")).unwrap();
        fs::write(
            dir.join("qBittorrent.conf"),
            format!(
                "[BitTorrent]\nSession\\DefaultSavePath=/home/me/downloads\n\
                 [Preferences]\nWebUI\\Enabled=true\nWebUI\\Port={port}\n"
            ),
        )
        .unwrap();
        let proc = w.there("/proc/12");
        fs::create_dir_all(&proc).unwrap();
        fs::write(proc.join("cmdline"), "/usr/bin/qbittorrent-nox\0").unwrap();
        fs::write(proc.join("environ"), "HOME=/home/me\0").unwrap();
        w
    }

    fn there(&self, path: &str) -> PathBuf {
        let there = self.root.path().join("there");
        there.join(path.trim_start_matches('/'))
    }

    fn here(&self) -> PathBuf {
        self.root.path().join("here/downloads")
    }

    fn key(&self, t: &There) -> Key {
        assert!(self.client.lock().unwrap().contains_key(&t.id));
        Key::new(DEFAULT_SPACE, t.id.clone())
    }

    /// A torrent of two files in `save`, of which it has the pieces that `has` says. With
    /// `skipped`, it skips the second.
    fn torrent(
        &self,
        name: &str,
        save: &'static str,
        runs: bool,
        has: impl Fn(usize) -> bool,
        skipped: bool,
    ) -> There {
        let files = [
            ("a.bin", data(90_000, &format!("{name} a"))),
            ("b.bin", data(70_000, &format!("{name} b"))),
        ];
        let mut b = TorrentBuilder::new(name, Version::V1).piece_length(PIECE as u64);
        for (file, bytes) in &files {
            b = b.file(FileSource::from_bytes(&[*file], bytes.clone()));
        }
        let bytes = b.build().unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let id = t.info.info_hashes().get_v1().unwrap().to_hex();
        let count = usize::try_from(t.info.piece_count()).unwrap();
        let folder = self.there(save).join(name);
        fs::create_dir_all(&folder).unwrap();
        let mut at = 0;
        for (i, (file, bytes)) in files.iter().enumerate() {
            let mut now = bytes.clone();
            for (n, b) in now.iter_mut().enumerate() {
                if !has((at + n) / PIECE) {
                    *b = 0;
                }
            }
            at += bytes.len();
            if !(skipped && i == 1) {
                fs::write(folder.join(file), now).unwrap();
            }
        }
        let pieces: Vec<u8> = (0..count).map(|p| u8::from(has(p))).collect();
        let resume = OwnedValue::dict()
            .insert("save_path", save)
            .insert("pieces", pieces)
            .insert("auto_managed", i64::from(runs))
            .insert("paused", i64::from(!runs))
            .insert(
                "file_priority",
                vec![
                    OwnedValue::from(1i64),
                    OwnedValue::from(i64::from(!skipped)),
                ],
            );
        let backup = self.there(CONFIG).join("BT_backup");
        fs::write(backup.join(format!("{id}.torrent")), &bytes).unwrap();
        fs::write(backup.join(format!("{id}.fastresume")), resume.to_bytes()).unwrap();
        self.client.lock().unwrap().insert(id.clone(), runs);
        There {
            id,
            files: files
                .into_iter()
                .map(|(n, b)| (format!("{name}/{n}"), b))
                .collect(),
            save,
        }
    }

    async fn core(&self) -> Core {
        Core::start(CoreConfig {
            data_dir: self.root.path().join("here/data"),
            download_dir: self.root.path().join("here/other"),
            session: SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..SessionConfig::default()
            },
        })
        .await
        .unwrap()
    }

    /// Sign in; returns the connection's id.
    fn connect(&self, core: &Core) -> String {
        let there = self.root.path().join("there");
        let (connections, last) = (self.connections.clone(), self.last.clone());
        let target = RemoteMachine {
            host: "old-box".into(),
            port: 22,
            username: "me".into(),
        };
        let connection =
            Connection::new(DEFAULT_SPACE, target, "SHA256:x".into(), None, move || {
                let next = connections.lock().unwrap().pop_front();
                let mut folder = Folder::new(&there);
                match next {
                    Some(Breaks::Refused) => {
                        let e = ConnectError::Refused;
                        return Box::pin(async { Err(e) });
                    }
                    Some(Breaks::Silent) => {
                        let e = ConnectError::Unreachable(Text::raw("no answer"));
                        return Box::pin(async { Err(e) });
                    }
                    Some(Breaks::Requests(n)) => folder.requests_left = n.into(),
                    Some(Breaks::Bytes(n)) => folder.breaks_after = n.into(),
                    None => {}
                }
                let folder = Arc::new(folder);
                *last.lock().unwrap() = Some(folder.clone());
                Box::pin(async move { Ok(folder as Arc<dyn Machine>) })
            });
        core.keep(Arc::new(connection))
    }

    fn breaks(&self, when: &[Breaks]) {
        *self.connections.lock().unwrap() = when.iter().copied().collect();
    }

    fn request(&self, core: &Core) -> MoveRequest {
        MoveRequest {
            connection: self.connect(core),
            config_dir: CONFIG.into(),
            destination: self.here().to_string_lossy().into_owned(),
            filter: apitorrent_types::ImportFilter::default(),
            options: apitorrent_types::ImportOptions::default(),
            login: None,
        }
    }

    async fn start(&self, core: &Core) -> Result<Move, CoreError> {
        core.start_move(DEFAULT_SPACE, ClientKind::Qbittorrent, self.request(core))
            .await
    }

    /// Nothing runs in both places.
    fn never_both(&self, core: &Core) {
        for (id, &runs) in &*self.client.lock().unwrap() {
            let here = core.store().get(&Key::new(DEFAULT_SPACE, id.clone()));
            assert!(
                !(runs && here.is_some_and(|t| t.state != TorrentState::Paused)),
                "{id} runs there and here"
            );
        }
    }
}

/// A qBittorrent's Web API, as far as a take-over uses it. It lets anyone in.
async fn serve(torrents: Arc<Mutex<BTreeMap<String, bool>>>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let torrents = torrents.clone();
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
                    let head = head.to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "));
                    if body.len() >= length.map_or(0, |l| l.parse().unwrap()) {
                        break (head, body.to_owned());
                    }
                };
                let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let mut all = torrents.lock().unwrap().clone();
                let (status, answer) = if target.ends_with("app/version") {
                    (200, "v5.1.2".to_owned())
                } else if target.contains("torrents/info") {
                    all.retain(|id, _| target.contains(id) || body.contains(id));
                    let state = |r| if r { "uploading" } else { "stoppedUP" };
                    let list = all.iter().map(
                        |(id, &r)| serde_json::json!({ "hash": id, "name": "x", "state": state(r) }),
                    );
                    (200, serde_json::Value::from_iter(list).to_string())
                } else if target.ends_with("torrents/stop") {
                    for (id, runs) in &mut *torrents.lock().unwrap() {
                        *runs &= !body.contains(id);
                    }
                    (200, String::new())
                } else {
                    (404, String::new())
                };
                let answer = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = tcp.write_all(answer.as_bytes()).await;
            });
        }
    });
    port
}

/// Wait until the move's job has ended.
async fn ended(core: &Core, m: &Move) -> Job {
    let id = m.job.expect("it has a job");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let job = core.job(DEFAULT_SPACE, id).unwrap();
        if job.outcome.is_some() {
            return job;
        }
        assert!(tokio::time::Instant::now() < deadline, "{job:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Wait until the engine is done with a torrent's start.
async fn settled(core: &Core, key: &Key) -> TorrentSummary {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        core.refresh();
        let t = core.store().get(key).unwrap();
        if t.state != TorrentState::Checking {
            return t;
        }
        assert!(tokio::time::Instant::now() < deadline, "{t:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// What came over is where it belongs, and nothing else is left behind.
fn files_are_here(w: &World, t: &There) {
    let sub = t.save.strip_prefix("/home/me/downloads").unwrap();
    let save = w.here().join(sub.trim_start_matches('/'));
    for (name, bytes) in &t.files {
        assert!(fs::read(save.join(name)).unwrap() == *bytes, "{name}");
    }
    assert!(!w.here().join(".apitorrent-moving").exists());
}

fn states(m: &Move) -> Vec<MoveState> {
    m.torrents.iter().map(|t| t.state).collect()
}

/// Three kinds of torrents: one that runs, one that was stopped, and one that isn't finished
/// and skips a file.
struct Three {
    runs: There,
    stopped: There,
    half: There,
}

impl Three {
    fn new(w: &World) -> Self {
        let tv = "/home/me/downloads/tv";
        Self {
            runs: w.torrent("runs", "/home/me/downloads", true, |_| true, false),
            stopped: w.torrent("stopped", tv, false, |_| true, false),
            half: w.torrent("half", tv, true, |p| p < 3, true),
        }
    }

    async fn are_here(&self, w: &World, core: &Core) {
        let runs = settled(core, &w.key(&self.runs)).await;
        assert_eq!(runs.state, TorrentState::Seeding, "{runs:?}");
        let stopped = settled(core, &w.key(&self.stopped)).await;
        assert_eq!(stopped.state, TorrentState::Paused, "{stopped:?}");
        assert!((stopped.progress - 1.0).abs() < 1e-6, "{stopped:?}");
        let half = settled(core, &w.key(&self.half)).await;
        assert_eq!(half.state, TorrentState::Downloading, "{half:?}");
        // Exactly the pieces it had.
        assert_eq!(half.pieces_have, 3, "{half:?}");
        for t in [&self.runs, &self.stopped] {
            files_are_here(w, t);
        }
        let there = w.client.lock().unwrap();
        assert!(there.values().all(|&runs| !runs), "all stopped there");
    }

    /// Nothing there changed.
    fn are_there(&self, w: &World) {
        for t in [&self.runs, &self.stopped] {
            for (name, bytes) in &t.files {
                assert!(fs::read(w.there(t.save).join(name)).unwrap() == *bytes);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn torrents_move_one_by_one_as_they_were() {
    let w = World::new().await;
    let three = Three::new(&w);
    let core = w.core().await;
    let m = w.start(&core).await.unwrap();
    assert_eq!(m.torrents.len(), 3);
    let job = ended(&core, &m).await;
    assert_eq!(job.outcome, Some(JobOutcome::Move));
    let m = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
    assert_eq!(states(&m), [MoveState::Here; 3], "{m:?}");
    assert!(m.is_done() && m.job.is_none());
    three.are_here(&w, &core).await;
    three.are_there(&w);
    let left = core.find_leftovers_now(Duration::ZERO).await;
    assert_eq!(
        (
            left.found,
            left.error.as_ref().map(ToString::to_string).as_deref()
        ),
        (0, None),
        "{left:?}"
    );

    // Clearing the move away changes nothing here, and moving again finds them all here.
    core.forget_move(DEFAULT_SPACE, m.id).await.unwrap();
    assert!(core.moves(DEFAULT_SPACE).await.unwrap().is_empty());
    let again = w.start(&core).await.unwrap();
    ended(&core, &again).await;
    let again = core.get_move(DEFAULT_SPACE, again.id).await.unwrap();
    assert_eq!(states(&again), [MoveState::Failed; 3], "{again:?}");
    three.are_here(&w, &core).await;
    core.shutdown().await.unwrap();

    // And they start here as they were.
    let core = w.core().await;
    three.are_here(&w, &core).await;
    core.shutdown().await.unwrap();
}

/// The connection breaks at any point, and a new one carries on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_can_break_at_any_byte() {
    for n in [
        1, 700, 5_000, 40_000, 100_000, 170_000, 250_000, 330_000, 370_000,
    ] {
        let w = World::new().await;
        let three = Three::new(&w);
        let core = w.core().await;
        // The first is for the list.
        w.breaks(&[Breaks::Requests(usize::MAX)]);
        let req = w.request(&core);
        let m = core
            .start_move(DEFAULT_SPACE, ClientKind::Qbittorrent, req)
            .await;
        let m = m.unwrap();
        w.breaks(&[Breaks::Bytes(n), Breaks::Silent, Breaks::Bytes(n / 2)]);
        // What it is on breaks.
        w.last.lock().unwrap().as_ref().unwrap().break_now();
        let job = ended(&core, &m).await;
        let m = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
        assert_eq!(states(&m), [MoveState::Here; 3], "{n}: {job:?} {m:?}");
        three.are_here(&w, &core).await;
        core.shutdown().await.unwrap();
    }
}

/// apitorrent stops at any step, and the move goes on after the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_can_stop_at_any_step_and_go_on() {
    const MANY: usize = 1_000_000;
    let w = World::new().await;
    let _three = Three::new(&w);
    let core = w.core().await;
    w.breaks(&[Breaks::Requests(MANY)]);
    let m = w.start(&core).await.unwrap();
    ended(&core, &m).await;
    core.shutdown().await.unwrap();
    let left = w.last.lock().unwrap().as_ref().unwrap().requests_left();
    let steps = MANY - left;
    println!("{steps} requests");

    let mut broke = 0;
    // The environment can ask for every one of them.
    let every = std::env::var_os("APITORRENT_TEST_EVERY_STEP").is_some();
    for n in (0..steps).step_by(if every { 1 } else { steps.div_ceil(12) }) {
        let began = std::time::Instant::now();
        let w = World::new().await;
        let three = Three::new(&w);
        let core = w.core().await;
        w.breaks(&[Breaks::Requests(n), Breaks::Refused]);
        let Ok(m) = w.start(&core).await else {
            // It broke while the torrents were listed: nothing has begun.
            assert!(core.moves(DEFAULT_SPACE).await.unwrap().is_empty());
            core.shutdown().await.unwrap();
            continue;
        };
        let job = ended(&core, &m).await;
        w.never_both(&core);
        three.are_there(&w);
        core.shutdown().await.unwrap();
        drop(core);
        if job.outcome == Some(JobOutcome::Move) {
            // Some runs need fewer requests.
            continue;
        }
        assert!(
            matches!(job.outcome, Some(JobOutcome::Failed { .. })),
            "{job:?}"
        );
        broke += 1;

        let core = w.core().await;
        w.breaks(&[]);
        let left = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
        assert!(!left.is_done() && left.job.is_none(), "{n}: {left:?}");
        let req = ResumeMoveRequest {
            connection: w.connect(&core),
            ..ResumeMoveRequest::default()
        };
        let m = core.resume_move(DEFAULT_SPACE, m.id, req).await.unwrap();
        let job = ended(&core, &m).await;
        let m = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
        assert_eq!(states(&m), [MoveState::Here; 3], "{n}: {job:?} {m:?}");
        three.are_here(&w, &core).await;
        core.shutdown().await.unwrap();
        println!("{n}: {:?}", began.elapsed());
    }
    assert!(broke > 6, "{broke}");
}

/// The user stops it, and clears it away: what is there still runs there, and no copy stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_move_leaves_them_there() {
    let w = World::new().await;
    let three = Three::new(&w);
    let core = w.core().await;
    // It can't go on, so it is still trying when it is cancelled.
    w.breaks(&[
        Breaks::Bytes(100_000),
        Breaks::Silent,
        Breaks::Silent,
        Breaks::Silent,
    ]);
    let m = w.start(&core).await.unwrap();
    let busy = w.start(&core).await.unwrap_err();
    assert!(matches!(busy, CoreError::Busy(_)), "{busy:?}");
    assert!(core.forget_move(DEFAULT_SPACE, m.id).await.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.cancel_job(DEFAULT_SPACE, m.job.unwrap()).unwrap();
    let job = ended(&core, &m).await;
    assert_eq!(job.outcome, Some(JobOutcome::Cancelled));
    let m = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
    assert_eq!(states(&m), [MoveState::Waiting; 3], "{m:?}");
    assert!(w.client.lock().unwrap()[&three.runs.id], "still runs there");
    core.forget_move(DEFAULT_SPACE, m.id).await.unwrap();
    assert!(!w.here().join(".apitorrent-moving").exists());
    three.are_there(&w);
    core.shutdown().await.unwrap();
}

/// One that can't be copied stays there, running; the others move. Once it is put right, it
/// moves too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_torrent_stays_and_the_others_move() {
    let w = World::new().await;
    let three = Three::new(&w);
    let path = w.there(three.runs.save).join("runs/a.bin");
    let right = fs::read(&path).unwrap();
    let mut wrong = right.clone();
    wrong[20_000] ^= 1;
    fs::write(&path, wrong).unwrap();
    let core = w.core().await;
    let m = w.start(&core).await.unwrap();
    ended(&core, &m).await;
    let m = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
    let failed = m.torrents.iter().find(|t| t.id == three.runs.id).unwrap();
    assert_eq!(failed.state, MoveState::Failed);
    let why = failed.reason.as_ref().unwrap().to_string();
    assert!(why.contains("damaged"), "{why}");
    assert!(!failed.stopped_there);
    assert!(w.client.lock().unwrap()[&three.runs.id], "still runs there");
    let here = m.torrents.iter().filter(|t| t.state == MoveState::Here);
    assert_eq!(here.count(), 2, "{m:?}");

    fs::write(&path, right).unwrap();
    let req = ResumeMoveRequest {
        connection: w.connect(&core),
        login: None,
        retry: true,
    };
    let m = core.resume_move(DEFAULT_SPACE, m.id, req).await.unwrap();
    ended(&core, &m).await;
    three.are_here(&w, &core).await;
    core.shutdown().await.unwrap();
}

/// Files that were copied here some other way are used where they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_that_are_here_already_are_checked_and_kept() {
    let w = World::new().await;
    let three = Three::new(&w);
    let to = w.here().join("runs");
    fs::create_dir_all(&to).unwrap();
    for (name, bytes) in &three.runs.files {
        fs::write(w.here().join(name), bytes).unwrap();
    }
    let core = w.core().await;
    let m = w.start(&core).await.unwrap();
    ended(&core, &m).await;
    three.are_here(&w, &core).await;
    core.shutdown().await.unwrap();

    // Others with the same names are never written over.
    let w = World::new().await;
    let three = Three::new(&w);
    let file = w.here().join("runs/a.bin");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "mine").unwrap();
    let core = w.core().await;
    let m = w.start(&core).await.unwrap();
    ended(&core, &m).await;
    let m = core.get_move(DEFAULT_SPACE, m.id).await.unwrap();
    let failed = m.torrents.iter().find(|t| t.id == three.runs.id).unwrap();
    assert_eq!(failed.state, MoveState::Failed, "{failed:?}");
    assert_eq!(fs::read(&file).unwrap(), b"mine");
    assert!(w.client.lock().unwrap()[&three.runs.id], "still runs there");
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_cannot_be_moved_is_refused_before_anything_happens() {
    let w = World::new().await;
    Three::new(&w);
    let core = w.core().await;
    let start = |req| core.start_move(DEFAULT_SPACE, ClientKind::Qbittorrent, req);
    let relative = MoveRequest {
        destination: "downloads".into(),
        ..w.request(&core)
    };
    let e = start(relative).await.unwrap_err().to_string();
    assert!(e.contains("full path"), "{e}");
    let unknown = MoveRequest {
        connection: "guess".into(),
        ..w.request(&core)
    };
    let e = start(unknown).await.unwrap_err().to_string();
    assert!(e.contains("Sign in again"), "{e}");
    let none = MoveRequest {
        filter: apitorrent_types::ImportFilter {
            labels: vec!["nothing has this".into()],
            ..apitorrent_types::ImportFilter::default()
        },
        ..w.request(&core)
    };
    let e = start(none).await.unwrap_err().to_string();
    assert!(e.contains("no torrents"), "{e}");
    assert!(core.moves(DEFAULT_SPACE).await.unwrap().is_empty());
    core.shutdown().await.unwrap();
}

/// A key made for a machine is this machine's own secret, and goes once it isn't needed.
#[tokio::test]
async fn the_key_for_a_machine_is_kept_until_it_is_not_needed() {
    let w = World::new().await;
    let core = w.core().await;
    let machine = RemoteMachine {
        host: " old-box ".into(),
        port: 22,
        username: "me".into(),
    };
    let key = core.machine_key(DEFAULT_SPACE, &machine).await.unwrap();
    assert!(key.authorized_line.contains("ssh-ed25519 "));
    assert_eq!(
        core.machine_key(DEFAULT_SPACE, &machine).await.unwrap(),
        key
    );
    let dir = w.root.path().join("here/data/machine-keys");
    let files: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&files[0].path())), (0o700, 0o600));
    }
    let machine = RemoteMachine {
        host: "old-box".into(),
        ..machine
    };
    core.drop_key(DEFAULT_SPACE, &machine).await.unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    core.shutdown().await.unwrap();
}

#[test]
fn the_folder_that_holds_them_all() {
    let at = |default: Option<&str>, paths: &[&str]| {
        let mut state = ClientState::new(ClientKind::Qbittorrent);
        state.settings.download_location = default.map(str::to_owned);
        state.torrents = paths
            .iter()
            .map(|p| apitorrent_import::ClientTorrent {
                save_path: Some((*p).to_owned()),
                ..apitorrent_import::ClientTorrent::new(String::new(), Vec::new())
            })
            .collect();
        common_base(&state)
    };
    assert_eq!(at(Some("/d"), &["/d/tv", "/d/tv/x"]), "/d");
    assert_eq!(at(Some("/other"), &["/d/tv", "/d/films"]), "/d");
    assert_eq!(at(None, &["/d/tv"]), "/d/tv");
    assert_eq!(at(None, &["/d/tv", "/data"]), "/");
}
