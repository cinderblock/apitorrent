use apitorrent_bencode::OwnedValue;
use apitorrent_text::Text;
use apitorrent_types::{SeedLimitAction, SeedLimits};

use super::*;
use crate::system::Invocation;
#[cfg(target_os = "linux")]
use crate::system::{Places, Running};
use crate::{ClientEncryption, ClientProxyKind};
use rpc::{Listens, listens};

/// Two pieces of two blocks each, the second cut short: `a.bin` is the first, and `b.txt`
/// has the rest.
fn metadata(name: &str) -> Vec<u8> {
    let file = |length: i64, path: &str| {
        OwnedValue::dict()
            .insert("length", length)
            .insert("path", vec![OwnedValue::from(path)])
    };
    OwnedValue::dict()
        .insert("announce", "https://tracker.example/announce")
        .insert(
            "info",
            OwnedValue::dict()
                .insert("files", vec![file(32768, "a.bin"), file(20000, "b.txt")])
                .insert("name", name)
                .insert("piece length", 32768i64)
                .insert("pieces", vec![7u8; 40]),
        )
        .to_bytes()
}

fn id_of(metadata: &[u8]) -> String {
    let t = Torrent::from_bytes(metadata).unwrap();
    t.info_hashes().get_v1().unwrap().to_hex()
}

fn progress(blocks: &[u8]) -> OwnedValue {
    OwnedValue::dict().insert("blocks", blocks)
}

/// Resume data of a running, finished torrent.
fn resume() -> OwnedValue {
    OwnedValue::dict()
        .insert("destination", "/data/movies")
        .insert("added_date", 1_700_000_000i64)
        .insert("done_date", 1_700_000_900i64)
        .insert("downloaded", 400i64)
        .insert("uploaded", 5000i64)
        .insert("seeding_time_seconds", 90i64)
        .insert("max_peers", 50i64)
        .insert("paused", 0i64)
        .insert("progress", progress(b"all"))
}

struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new(settings: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        for d in ["torrents", "resume"] {
            std::fs::create_dir(root.path().join(d)).unwrap();
        }
        std::fs::write(root.path().join("settings.json"), settings).unwrap();
        Self { root }
    }

    fn dir(&self) -> &Path {
        self.root.path()
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.dir().join(name), bytes).unwrap();
    }

    /// Add a torrent; returns its id.
    #[allow(clippy::needless_pass_by_value, reason = "each call builds its own")]
    fn add(&self, name: &str, resume: OwnedValue) -> String {
        let m = metadata(name);
        let id = id_of(&m);
        self.write(&format!("torrents/{id}.torrent"), &m);
        self.write(&format!("resume/{id}.resume"), &resume.to_bytes());
        id
    }

    fn load(&self) -> ClientState {
        let dir = self.dir().to_path_buf();
        crate::testing::from_both(move |places| load_on(places, &dir, Which::All))
    }

    /// The only torrent there is.
    fn one(&self) -> ClientTorrent {
        let s = self.load();
        assert_eq!(s.warnings, Vec::<Text>::new());
        let [t] = &s.torrents[..] else {
            panic!("{:?}", s.torrents)
        };
        t.clone()
    }
}

#[test]
fn a_seeding_torrent_comes_over_whole() {
    let home = Home::new("{}");
    let id = home.add(
        "film",
        resume()
            .insert("max_peers", 30i64)
            .insert("sequential_download", 1i64)
            .insert(
                "labels",
                vec![OwnedValue::from("movies"), "hd".into(), "old".into()],
            )
            .insert("group", "slow")
            .insert("bandwidth_priority", 1i64)
            .insert("dnd", vec![OwnedValue::Int(0), 1i64.into()])
            .insert("priority", vec![OwnedValue::Int(1), 0i64.into()])
            .insert(
                "files",
                vec![OwnedValue::from("film/a.bin"), "film/c.txt".into()],
            )
            .insert(
                "speed_limit_up",
                OwnedValue::dict()
                    .insert("speed_Bps", 2048i64)
                    .insert("use_speed_limit", 1i64)
                    .insert("use_global_speed_limit", 0i64),
            )
            .insert(
                "speed_limit_down",
                OwnedValue::dict()
                    .insert("speed_Bps", 9i64)
                    .insert("use_speed_limit", 0i64)
                    .insert("use_global_speed_limit", 1i64),
            ),
    );
    let t = home.one();
    assert_eq!(t.id, id);
    assert_eq!(t.torrent, metadata("film"));
    assert!(t.complete());
    assert!(!t.paused);
    assert_eq!(t.save_path.as_deref(), Some("/data/movies"));
    assert_eq!(t.move_completed, None);
    assert_eq!(t.label.as_deref(), Some("movies"));
    assert!(t.sequential);
    assert_eq!(t.max_connections, Some(30));
    assert_eq!(t.max_upload_rate, Some(2048));
    assert_eq!(t.max_download_rate, None);
    assert_eq!(t.file_priorities, Some(vec![7, 0]));
    assert_eq!(t.renamed, HashMap::from([(1, "film/c.txt".to_owned())]));
    assert_eq!(t.unfinished_ending, None);
    assert_eq!(t.added_at, Some(1_700_000_000));
    assert_eq!(t.completed_at, Some(1_700_000_900));
    assert_eq!((t.total_downloaded, t.total_uploaded), (400, 5000));
    assert_eq!(t.seeding_secs, 90);
    assert_eq!(t.seed_limits, None);
    assert_eq!(t.tags, ["hd", "old"], "its other labels");
    assert_eq!(
        t.not_carried,
        [
            "the bandwidth group slow",
            "high bandwidth priority",
            "going over the global speed limits",
        ]
    );
}

/// Up to 3.0: other file names, dashes in keys, and limits in kB/s.
#[test]
fn an_older_installation_reads_the_same() {
    let home = Home::new(r#"{"ratio-limit-enabled": true, "ratio-limit": 1.5}"#);
    let m = metadata("film");
    let id = id_of(&m);
    let stem = format!("film.{}", &id[..16]);
    home.write(&format!("torrents/{stem}.torrent"), &m);
    home.write(
        &format!("resume/{stem}.resume"),
        &OwnedValue::dict()
            .insert("destination", "/data")
            .insert("added-date", 1_500_000_000i64)
            .insert("seeding-time-seconds", 7i64)
            .insert("max-peers", 50i64)
            .insert("paused", 1i64)
            .insert("progress", progress(b"all"))
            .insert(
                "speed-limit-down",
                OwnedValue::dict()
                    .insert("speed", 20i64)
                    .insert("use-speed-limit", 1i64)
                    .insert("use-global-speed-limit", 1i64),
            )
            .to_bytes(),
    );
    let t = home.one();
    assert_eq!(t.id, id);
    assert!(t.paused);
    assert_eq!(t.added_at, Some(1_500_000_000));
    assert_eq!(t.seeding_secs, 7);
    assert_eq!(t.max_connections, None);
    assert_eq!(t.max_download_rate, Some(20_000));
    assert_eq!(t.seed_limits.unwrap().ratio, 1.5);
    assert_eq!(t.not_carried, Vec::<Text>::new());

    // The same torrent under its new name, with the old file left beside it.
    home.add("film", resume());
    assert!(!home.one().paused);
}

#[test]
fn its_seed_limit_is_its_own_the_settings_or_none() {
    let home = Home::new(r#"{"seed_ratio_limited": true, "seed_ratio_limit": 3.0}"#);
    let limit = |mode: i64, ratio: &str| {
        resume().insert(
            "seed_ratio_limit",
            OwnedValue::dict()
                .insert("ratio_mode", mode)
                .insert("seed_ratio_limit", ratio),
        )
    };
    let own = home.add("own", limit(1, "0.500000"));
    let at_once = home.add("at once", limit(1, "0.000000"));
    let follows = home.add("follows", limit(0, "0.500000"));
    let none = home.add("none", limit(2, "0.500000"));
    let idle = home.add(
        "idle",
        resume().insert(
            "idle_limit",
            OwnedValue::dict()
                .insert("idle_mode", 1i64)
                .insert("idle_limit", 45i64),
        ),
    );
    let unsaved = home.add("unsaved", resume());
    std::fs::remove_file(home.dir().join(format!("resume/{unsaved}.resume"))).unwrap();
    let s = home.load();
    let t = |id: &str| s.torrents.iter().find(|t| t.id == id).unwrap();
    let at = |ratio: f64, seed_minutes: u32| {
        Some(SeedLimits {
            ratio,
            seed_minutes,
            idle_minutes: 0,
            action: SeedLimitAction::Pause,
        })
    };
    assert_eq!(t(&own).seed_limits, at(0.5, 0));
    // No ratio at all is no limit here.
    assert_eq!(t(&at_once).seed_limits, at(0.0, 1));
    assert_eq!(t(&follows).seed_limits, at(3.0, 0));
    assert_eq!(t(&none).seed_limits, None);
    assert_eq!(t(&unsaved).seed_limits, at(3.0, 0));
    assert_eq!(
        t(&idle).not_carried,
        ["stop after 45 minutes without activity"]
    );
}

/// It counts blocks of 16 KiB: a piece is there when all of its are.
#[test]
fn blocks_become_pieces() {
    let home = Home::new("{}");
    for (blocks, want) in [
        (&b"all"[..], vec![1, 1]),
        (b"none", vec![0, 0]),
        (&[0b1100_0000], vec![1, 0]),
        (&[0b1011_0000], vec![0, 1]),
        (&[0b0111_0000], vec![0, 1]),
        (&[0b1111_0000], vec![1, 1]),
        (&[], vec![0, 0]),
    ] {
        home.add("film", resume().insert("progress", progress(blocks)));
        assert_eq!(home.one().pieces, Some(want), "{blocks:?}");
    }
}

#[test]
fn unfinished_files_have_its_ending() {
    let half = || resume().insert("progress", progress(&[0b1100_0000]));
    // Its folder can't be seen from here: the settings and the pieces say which.
    let home = Home::new("{}");
    home.add("film", half());
    let t = home.one();
    assert_eq!(t.unfinished_ending.as_deref(), Some(".part"));
    assert_eq!(
        t.renamed,
        HashMap::from([(1, "film/b.txt.part".to_owned())])
    );
    home.write("settings.json", br#"{"rename_partial_files": false}"#);
    let t = home.one();
    assert_eq!((t.unfinished_ending, t.renamed), (None, HashMap::new()));

    // It can: what is there decides.
    let data = home.dir().join("data");
    std::fs::create_dir_all(data.join("film")).unwrap();
    std::fs::write(data.join("film/a.bin.part"), "").unwrap();
    std::fs::write(data.join("film/b.txt"), "").unwrap();
    home.add("film", half().insert("destination", data.to_str().unwrap()));
    let t = home.one();
    assert_eq!(t.unfinished_ending.as_deref(), Some(".part"));
    assert_eq!(
        t.renamed,
        HashMap::from([(0, "film/a.bin.part".to_owned())])
    );
}

#[test]
fn an_unfinished_torrent_moves_when_done() {
    let home = Home::new("{}");
    let data = home.dir().join("data");
    let resume = |blocks: &[u8], destination: &str| {
        resume()
            .insert("progress", progress(blocks))
            .insert("destination", destination)
            .insert("incomplete_dir", "/incomplete")
    };
    home.add("film", resume(b"none", "/data"));
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/incomplete"));
    assert_eq!(t.move_completed.as_deref(), Some("/data"));

    // Done, so it has moved.
    home.add("film", resume(b"all", "/data"));
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/data"));
    assert_eq!(t.move_completed, None);

    // Its files were in the other folder before it started.
    std::fs::create_dir_all(data.join("film")).unwrap();
    std::fs::write(data.join("film/a.bin.part"), "").unwrap();
    let data = data.to_str().unwrap();
    home.add("film", resume(b"none", data));
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some(data));
    assert_eq!(t.move_completed, None);
}

#[test]
fn magnet_links_still_without_metadata() {
    let home = Home::new("{}");
    let new = "ab".repeat(20);
    let uri = format!("magnet:?xt=urn:btih:{new}&dn=film");
    home.write(&format!("torrents/{new}.magnet"), uri.as_bytes());
    home.write(&format!("resume/{new}.resume"), &resume().to_bytes());
    // As they were kept up to 3.0.
    let old = "cd".repeat(20);
    home.write(
        "torrents/show.cdcdcdcdcdcdcdcd.torrent",
        &OwnedValue::dict()
            .insert("announce", "https://tracker.example/announce")
            .insert(
                "magnet-info",
                OwnedValue::dict()
                    .insert("info_hash", vec![0xcdu8; 20])
                    .insert("display-name", "a show"),
            )
            .to_bytes(),
    );
    let s = home.load();
    assert_eq!(s.warnings, Vec::<Text>::new());
    let t = |id: &str| s.torrents.iter().find(|t| t.id == id).unwrap();
    assert_eq!(t(&new).magnet.as_deref(), Some(uri.as_str()));
    assert!(!t(&new).paused);
    let m = Magnet::parse(t(&old).magnet.as_deref().unwrap()).unwrap();
    assert_eq!(m.info_hashes.get_v1().unwrap().to_hex(), old);
    assert_eq!(m.display_name.as_deref(), Some("a show"));
    assert_eq!(m.trackers, ["https://tracker.example/announce"]);
    // It has no resume data.
    assert!(t(&old).paused);
    assert!(t(&old).not_carried[0].to_string().starts_with("its state"));
}

#[test]
fn the_queue_file_orders_them() {
    let home = Home::new("{}");
    let [a, b, c] = ["a", "b", "c"].map(|n| home.add(n, resume()));
    home.write(
        "queue.json",
        serde_json::json!([format!("{b}.torrent"), format!("{a}.torrent")])
            .to_string()
            .as_bytes(),
    );
    let s = home.load();
    let order: Vec<_> = s.torrents.iter().map(|t| (t.id.clone(), t.queue)).collect();
    assert_eq!(order, [(b, Some(0)), (a, Some(1)), (c, None)]);
}

/// One bad file costs only its own torrent.
#[test]
fn what_cannot_be_read_is_said() {
    let home = Home::new("{ not json");
    let good = home.add("good", resume());
    home.write("torrents/bad.torrent", b"nonsense");
    let cut = home.add("cut", resume());
    home.write(&format!("resume/{cut}.resume"), b"d4:");
    home.write("queue.json", b"{}");
    let s = home.load();
    let ids: Vec<_> = s.torrents.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, [good.as_str()]);
    let said: Vec<String> = s.warnings.iter().map(ToString::to_string).collect();
    for want in ["settings", "queue.json: ", "bad.torrent: ", &cut] {
        assert!(said.iter().any(|w| w.contains(want)), "{want}: {said:?}");
    }
    let e = load(&home.dir().join("nowhere")).unwrap_err();
    assert!(e.to_string().contains("isn't a Transmission folder"));
}

#[test]
fn its_defaults() {
    let s = default_settings();
    assert_eq!(s.max_download_rate, None);
    assert_eq!(s.max_upload_rate, None);
    assert_eq!(s.max_connections, Some(200));
    assert_eq!(s.max_active_downloading, Some(5));
    assert_eq!(s.max_active_seeding, None);
    assert!(s.dont_count_slow);
    assert_eq!(s.seed_limits, None);
    assert_eq!(s.encryption, ClientEncryption::default());
    assert_eq!(s.discovery, [true; 4]);
    assert!(s.proxy.is_none());
    assert_eq!(Settings::default().notes(), Vec::<Text>::new());
}

/// With dashes, as most versions write them, and with underscores.
#[test]
fn its_settings_in_either_spelling() {
    let dashed = r#"{
        "download-dir": "/data",
        "speed-limit-down-enabled": true, "speed-limit-down": 500,
        "speed-limit-up-enabled": false, "speed-limit-up": 100,
        "peer-limit-global": 300, "peer-limit-per-torrent": 60,
        "download-queue-enabled": false,
        "seed-queue-enabled": true, "seed-queue-size": 4,
        "queue-stalled-enabled": false,
        "ratio-limit-enabled": true, "ratio-limit": 2.5,
        "idle-seeding-limit-enabled": true, "idle-seeding-limit": 30,
        "incomplete-dir-enabled": true, "incomplete-dir": "/incomplete",
        "encryption": 2,
        "dht-enabled": false, "lpd-enabled": true, "port-forwarding-enabled": false,
        "blocklist-enabled": true,
        "bind-address-ipv4": "10.0.0.5", "bind-address-ipv6": "::",
        "script-torrent-done-enabled": true
    }"#;
    let keys_with_underscores: String = {
        let v: serde_json::Map<String, serde_json::Value> = serde_json::from_str(dashed).unwrap();
        let v: serde_json::Map<_, _> = v
            .into_iter()
            .map(|(k, v)| (k.replace('-', "_"), v))
            .collect();
        serde_json::Value::from(v).to_string()
    };
    for text in [dashed, &keys_with_underscores] {
        let home = Home::new(text);
        let s = home.load();
        assert_eq!(s.warnings, Vec::<Text>::new());
        let n = &s.settings;
        assert_eq!(n.download_location.as_deref(), Some("/data"));
        assert_eq!(n.max_download_rate, Some(500_000));
        assert_eq!(n.max_upload_rate, None);
        assert_eq!(n.max_connections, Some(300));
        assert_eq!(n.max_active_downloading, None);
        assert_eq!(n.max_active_seeding, Some(4));
        assert!(!n.dont_count_slow);
        assert_eq!(n.seed_limits.as_ref().unwrap().ratio, 2.5);
        assert_eq!(n.encryption.in_policy, 0);
        assert_eq!(n.discovery, [false, true, false, false]);
        assert_eq!(
            s.label_options,
            [
                "stop after 30 minutes without activity",
                "keeps unfinished downloads in /incomplete",
                "at most 60 peers for each torrent",
                "using only the address 10.0.0.5",
                "its blocklist",
                "a script it runs when a torrent finishes",
            ]
        );
    }
}

#[test]
fn its_proxy() {
    let with = |url: &str| {
        let home = Home::new(&serde_json::json!({ "proxy_url": url }).to_string());
        let s = home.load();
        (s.settings.proxy, s.label_options)
    };
    let (p, notes) = with("socks5h://me:p%40ss@proxy.example:9050");
    let p = p.unwrap();
    assert_eq!(p.kind, ClientProxyKind::Socks5);
    assert_eq!((p.hostname.as_str(), p.port), ("proxy.example", 9050));
    assert_eq!((p.username.as_str(), p.password.as_str()), ("me", "p@ss"));
    assert!(p.proxy_hostnames && p.proxy_tracker_connections);
    assert!(!p.proxy_peer_connections);
    assert!(notes.is_empty());

    let (p, _) = with("10.0.0.1:3128");
    let p = p.unwrap();
    assert_eq!((p.kind, p.port), (ClientProxyKind::Http, 3128));

    // What can't come over is said without the password.
    let (p, notes) = with("https://me:secret@proxy.example");
    assert!(p.is_none());
    assert_eq!(notes, ["its proxy (of type https)"]);
}

#[test]
fn it_is_found_from_any_of_its_folders() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("config/transmission-daemon");
    for d in ["torrents", "resume"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for from in [
        dir.clone(),
        dir.join("torrents"),
        dir.join("resume"),
        root.path().join("config"),
    ] {
        let found = Install::locate(&Files::here(), &from).map(|i| i.dir);
        assert_eq!(found.as_ref(), Some(&dir), "{}", from.display());
    }
    assert_eq!(Install::locate(&Files::here(), root.path()), None);

    // Another program's settings.json isn't its, and a new one of its own is.
    let other = root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("settings.json"), r#"{"theme": "dark"}"#).unwrap();
    assert_eq!(Install::locate(&Files::here(), &other), None);
    std::fs::write(
        other.join("settings.json"),
        r#"{"download-dir": "/d", "peer-limit-global": 1, "peer-limit-per-torrent": 1}"#,
    )
    .unwrap();
    assert!(Install::locate(&Files::here(), &other).is_some());
}

#[cfg(target_os = "linux")]
#[test]
fn finds_the_one_that_runs() {
    let root = tempfile::tempdir().unwrap();
    let path = |p: &str| root.path().join(p);
    for (user, name) in [("a", "transmission-daemon"), ("b", "transmission")] {
        let dir = path(&format!("home/{user}/.config/{name}"));
        std::fs::create_dir_all(dir.join("torrents")).unwrap();
        std::fs::create_dir_all(dir.join("resume")).unwrap();
        std::fs::write(dir.join("torrents/x.torrent"), "").unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"rpc-enabled": true, "rpc-port": 8123}"#,
        )
        .unwrap();
    }
    for (pid, program) in [(77, "transmission-gtk"), (78, "transmission-remote")] {
        let proc = path(&format!("proc/{pid}"));
        std::fs::create_dir_all(&proc).unwrap();
        std::fs::write(proc.join("cmdline"), format!("/usr/bin/{program}\0")).unwrap();
        let user = if pid == 77 { "b" } else { "a" };
        std::fs::write(
            proc.join("environ"),
            format!("HOME={}\0", path(&format!("home/{user}")).display()),
        )
        .unwrap();
    }
    let places = Places {
        proc: Some(path("proc")),
        home_parents: vec![path("home")],
        ..Places::default()
    };
    let found = discover::discover(&places);
    let got: Vec<_> = found
        .iter()
        .map(|f| {
            (
                PathBuf::from(&f.config_dir),
                f.running,
                f.control_port,
                f.torrents,
            )
        })
        .collect();
    let daemon = path("home/a/.config/transmission-daemon");
    let desktop = path("home/b/.config/transmission");
    assert_eq!(
        got,
        [
            (desktop.clone(), true, Some(8123), Some(1)),
            (daemon.clone(), false, Some(8123), Some(1)),
        ]
    );
    let running = |dir| {
        Install {
            dir,
            files: Files::here(),
        }
        .is_running(&places)
    };
    assert!(matches!(running(desktop), Running::Yes(_)));
    assert!(matches!(running(daemon), Running::No));
}

/// A lock that is held says it runs. Only newer versions hold it, so one nobody holds says
/// nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_held_lock_says_it_runs() {
    use rustix::fs::{FlockOperation, flock};
    let home = Home::new("{}");
    let install = Install::locate(&Files::here(), home.dir()).unwrap();
    home.write("lock", b"");
    let places = Places::default();
    let free = matches!(install.is_running(&places), Running::Maybe);
    let f = std::fs::File::open(home.dir().join("lock")).unwrap();
    flock(&f, FlockOperation::NonBlockingLockExclusive).unwrap();
    assert!(!free);
    assert!(matches!(install.is_running(&places), Running::Maybe));
}

#[test]
fn where_it_listens() {
    let at = |settings: &str, daemon: bool, run: Option<&Invocation>| {
        let home = Home::new(settings);
        listens(
            &Settings::read(&Files::here(), home.dir()).unwrap(),
            daemon,
            run,
        )
    };
    let tcp = |host: &str, port: u16| {
        Some(Listens::Tcp {
            secure: false,
            host: host.to_owned(),
            port,
            path: "/transmission/".to_owned(),
        })
    };
    // On in the daemon unless turned off, and off in the others unless turned on.
    assert_eq!(at("{}", true, None), tcp("127.0.0.1", 9091));
    assert_eq!(at("{}", false, None), None);
    assert_eq!(at(r#"{"rpc-enabled": false}"#, true, None), None);
    assert_eq!(
        at(
            r#"{"rpc_enabled": true, "rpc_port": 90, "rpc_bind_address": "0.0.0.0"}"#,
            false,
            None
        ),
        tcp("127.0.0.1", 90)
    );
    assert_eq!(
        at(
            r#"{"rpc-bind-address": "unix:/run/t.sock", "rpc-url": "/t/"}"#,
            true,
            None
        ),
        Some(Listens::Unix {
            socket: PathBuf::from("/run/t.sock"),
            path: "/t/".to_owned()
        })
    );
    // The daemon's command line decides over its settings.
    let run = Invocation {
        program: PathBuf::from("/usr/bin/transmission-daemon"),
        args: ["-p", "9000", "-r", "10.0.0.5"].map(str::to_owned).to_vec(),
        ..Invocation::default()
    };
    assert_eq!(
        at(r#"{"rpc-port": 90}"#, true, Some(&run)),
        tcp("10.0.0.5", 9000)
    );
}
