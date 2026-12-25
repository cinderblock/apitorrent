use apitorrent_text::Text;
use std::path::{Path, PathBuf};

use apitorrent_bencode::OwnedValue;
use apitorrent_metainfo::Torrent;
use apitorrent_types::{SeedLimitAction, SeedLimits};

use super::*;
use crate::system::Invocation;
#[cfg(target_os = "linux")]
use crate::system::{Places, Running};

/// A `.torrent` as qBittorrent keeps it: the info dictionary and little else. Two pieces,
/// two files.
fn metadata(name: &str) -> Vec<u8> {
    let file = |length: i64, path: &str| {
        OwnedValue::dict()
            .insert("length", length)
            .insert("path", vec![OwnedValue::from(path)])
    };
    OwnedValue::dict()
        .insert("created by", "somebody")
        .insert(
            "info",
            OwnedValue::dict()
                .insert("files", vec![file(16384, "a.bin"), file(100, "b.txt")])
                .insert("name", name)
                .insert("piece length", 16384i64)
                .insert("pieces", vec![7u8; 40]),
        )
        .to_bytes()
}

fn id_of(metadata: &[u8]) -> String {
    let t = Torrent::from_bytes(metadata).unwrap();
    hex::encode(t.info_hashes().get_v1().unwrap().0)
}

/// Resume data of a running, finished torrent.
fn resume() -> OwnedValue {
    OwnedValue::dict()
        .insert("file-format", "libtorrent resume file")
        .insert("file-version", 1i64)
        .insert("save_path", "/data/movies")
        .insert("pieces", vec![3u8, 1])
        .insert("added_time", 1_700_000_000i64)
        .insert("completed_time", 1_700_000_900i64)
        .insert("total_uploaded", 5000i64)
        .insert("total_downloaded", 400i64)
        .insert("seeding_time", 70i64)
        .insert("finished_time", 90i64)
        .insert("paused", 0i64)
        .insert("auto_managed", 1i64)
        .insert(
            "trackers",
            vec![OwnedValue::from(vec![OwnedValue::from(
                "https://tracker.example/announce",
            )])],
        )
}

/// A container's layout: config and data in one folder.
struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new(conf: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("qBittorrent/BT_backup")).unwrap();
        std::fs::write(root.path().join("qBittorrent/qBittorrent.conf"), conf).unwrap();
        Self { root }
    }

    fn dir(&self) -> PathBuf {
        self.root.path().join("qBittorrent")
    }

    /// Add a torrent; returns its id.
    #[allow(clippy::needless_pass_by_value, reason = "each call builds its own")]
    fn add(&self, name: &str, resume: OwnedValue) -> String {
        let m = metadata(name);
        let id = id_of(&m);
        let backup = self.dir().join("BT_backup");
        std::fs::write(backup.join(format!("{id}.torrent")), m).unwrap();
        std::fs::write(backup.join(format!("{id}.fastresume")), resume.to_bytes()).unwrap();
        id
    }

    fn load(&self) -> ClientState {
        let dir = self.dir();
        crate::testing::from_both(move |places| load_on(places, &dir, Which::All))
    }
}

#[test]
fn a_seeding_torrent_comes_over_whole() {
    let home = Home::new("");
    let id = home.add(
        "film",
        resume()
            .insert("qBt-category", "movies")
            .insert("qBt-savePath", "/data/movies")
            .insert("qBt-tags", vec![OwnedValue::from("hd"), "old".into()])
            .insert("qBt-firstLastPiecePriority", 1i64)
            .insert("upload_rate_limit", 2048i64)
            .insert("file_priority", vec![OwnedValue::Int(4), 0i64.into()])
            .insert(
                "mapped_files",
                vec![OwnedValue::from(""), "film/c.txt".into()],
            ),
    );
    let s = home.load();
    assert_eq!(s.warnings, Vec::<Text>::new());
    let [t] = &s.torrents[..] else {
        panic!("{:?}", s.torrents)
    };
    assert_eq!(t.id, id);
    // What it keeps beside the .torrent is put back into it.
    let whole = Torrent::from_bytes(&t.torrent).unwrap();
    assert_eq!(hex::encode(whole.info_hashes().get_v1().unwrap().0), id);
    assert_eq!(
        whole.trackers,
        [["https://tracker.example/announce".to_owned()]]
    );
    assert!(t.complete());
    assert!(!t.paused);
    assert_eq!(t.save_path.as_deref(), Some("/data/movies"));
    assert_eq!(t.move_completed, None);
    assert_eq!(t.label.as_deref(), Some("movies"));
    assert_eq!(t.queue, None);
    assert!(t.first_last);
    assert_eq!(t.max_upload_rate, Some(2048));
    assert_eq!(t.max_download_rate, None);
    assert_eq!(t.file_priorities, Some(vec![4, 0]));
    assert_eq!(t.renamed, HashMap::from([(1, "film/c.txt".to_owned())]));
    assert_eq!(t.unfinished_ending, None);
    assert_eq!(t.added_at, Some(1_700_000_000));
    assert_eq!(t.completed_at, Some(1_700_000_900));
    assert_eq!((t.total_downloaded, t.total_uploaded), (400, 5000));
    // What its seeding-time limit counts, not libtorrent's own seeding time.
    assert_eq!(t.seeding_secs, 90);
    assert_eq!(t.seed_limits, None);
    assert_eq!(t.tags, ["hd", "old"]);
    assert_eq!(t.not_carried, Vec::<Text>::new());
}

/// `paused` with `auto_managed` is only waiting its turn in the queue.
#[test]
fn stopped_is_told_from_queued() {
    let home = Home::new("[BitTorrent]\nSession\\QueueingSystemEnabled=true\n");
    let queued = home.add("queued", resume().insert("paused", 1i64));
    let stopped = home.add(
        "stopped",
        resume().insert("paused", 1i64).insert("auto_managed", 0i64),
    );
    let forced = home.add("forced", resume().insert("auto_managed", 0i64));
    let s = home.load();
    let t = |id: &str| s.torrents.iter().find(|t| t.id == id).unwrap();
    assert!(!t(&queued).paused);
    assert!(t(&stopped).paused);
    assert!(!t(&forced).paused);
    assert!(
        t(&forced).not_carried[0]
            .to_string()
            .starts_with("started outside the queue")
    );
    assert!(t(&queued).not_carried.is_empty());

    // The same, asked of its files alone.
    let install = Install::locate(&Files::here(), &home.dir()).unwrap();
    let nobody = "00".repeat(20);
    let saved = saved_states(
        &install,
        &[queued.clone(), stopped.clone(), forced.clone(), nobody],
    )
    .unwrap();
    assert_eq!(
        saved,
        HashMap::from([(queued, false), (stopped, true), (forced, false)])
    );
}

#[test]
fn the_queue_file_orders_them() {
    let home = Home::new("");
    let a = home.add("a", resume().insert("pieces", vec![0u8, 0]));
    let b = home.add("b", resume().insert("pieces", vec![0u8, 1]));
    let seed = home.add("seed", resume());
    std::fs::write(
        home.dir().join("BT_backup/queue"),
        format!("{}\n{a}\n", b.to_uppercase()),
    )
    .unwrap();
    let s = home.load();
    let order: Vec<_> = s.torrents.iter().map(|t| (t.id.clone(), t.queue)).collect();
    assert_eq!(order, [(b, Some(0)), (a, Some(1)), (seed, None)]);
}

#[test]
fn an_unfinished_torrent_moves_when_done() {
    let home = Home::new("[BitTorrent]\nSession\\DefaultSavePath=/data\n");
    std::fs::write(
        home.dir().join("categories.json"),
        r#"{"tv": {"save_path": "shows"}, "tv/new": {"save_path": ""}, "far": {"save_path": "/mnt/far"}}"#,
    )
    .unwrap();
    let unfinished = || {
        resume()
            .insert("pieces", vec![1u8, 0])
            .insert("save_path", "/incomplete")
    };
    // A folder of its own, and its category's.
    let own = home.add(
        "own",
        unfinished()
            .insert("qBt-savePath", "/data/own")
            .insert("qBt-downloadPath", "/incomplete"),
    );
    let category = home.add("category", unfinished().insert("qBt-category", "tv/new"));
    let far = home.add("far", unfinished().insert("qBt-category", "far"));
    let none = home.add("none", unfinished());
    let there = home.add("there", unfinished().insert("save_path", "/data/"));
    // Finished: it has been moved already.
    let done = home.add("done", resume().insert("qBt-savePath", "/data/own"));
    let s = home.load();
    let to = |id: &str| {
        let t = s.torrents.iter().find(|t| t.id == id).unwrap();
        t.move_completed.clone()
    };
    assert_eq!(to(&own).as_deref(), Some("/data/own"));
    assert_eq!(to(&category).as_deref(), Some("/data/shows/new"));
    assert_eq!(to(&far).as_deref(), Some("/mnt/far"));
    assert_eq!(to(&none).as_deref(), Some("/data"));
    assert_eq!(to(&there), None);
    assert_eq!(to(&done), None);
}

#[test]
fn share_limits_fall_back_to_the_category_then_to_the_global_ones() {
    let home =
        Home::new("[BitTorrent]\nSession\\GlobalMaxRatio=3\nSession\\ShareLimitAction=Remove\n");
    std::fs::write(
        home.dir().join("categories.json"),
        r#"{"c": {"save_path": "", "ratio_limit": -1, "seeding_time_limit": 60},
            "c/d": {"save_path": "", "share_limit_action": "Stop"}}"#,
    )
    .unwrap();
    let limits = |name: &str, r: OwnedValue| (name.to_owned(), home.add(name, r));
    let ids = [
        limits("global", resume()),
        limits("own", resume().insert("qBt-ratioLimit", 1500i64)),
        limits("none", resume().insert("qBt-ratioLimit", -1000i64)),
        limits("category", resume().insert("qBt-category", "c")),
        limits("nested", resume().insert("qBt-category", "c/d")),
        limits(
            "zero",
            resume()
                .insert("qBt-ratioLimit", -1000i64)
                .insert("qBt-seedingTimeLimit", 0i64),
        ),
        limits(
            "every",
            resume()
                .insert("qBt-seedingTimeLimit", 10i64)
                .insert("qBt-shareLimitsMode", "MatchAll"),
        ),
        limits(
            "super",
            resume().insert("qBt-shareLimitAction", "EnableSuperSeeding"),
        ),
    ];
    let s = home.load();
    let got = |name: &str| {
        let id = &ids.iter().find(|(n, _)| n == name).unwrap().1;
        let t = s.torrents.iter().find(|t| &t.id == id).unwrap();
        (t.seed_limits, t.not_carried.len())
    };
    let some = |ratio: f64, seed_minutes: u32, action| {
        Some(SeedLimits {
            ratio,
            seed_minutes,
            idle_minutes: 0,
            action,
        })
    };
    let remove = SeedLimitAction::Remove;
    assert_eq!(s.settings.seed_limits, some(3.0, 0, remove));
    assert_eq!(got("global"), (some(3.0, 0, remove), 0));
    assert_eq!(got("own"), (some(1.5, 0, remove), 0));
    assert_eq!(got("none"), (None, 0));
    assert_eq!(got("category"), (some(0.0, 60, remove), 0));
    assert_eq!(got("nested"), (some(0.0, 60, SeedLimitAction::Pause), 0));
    assert_eq!(got("zero"), (some(0.0, 1, remove), 0));
    // What can't be carried seeds on, and says so.
    assert_eq!(got("every"), (None, 1));
    assert_eq!(got("super"), (None, 1));
}

#[test]
fn a_magnet_still_fetching_its_metadata() {
    let home = Home::new("");
    let id = "ab".repeat(20);
    std::fs::write(
        home.dir().join(format!("BT_backup/{id}.fastresume")),
        OwnedValue::dict()
            .insert("info-hash", vec![0xab_u8; 20])
            .insert("qBt-name", "A film")
            .insert("save_path", "/data")
            .insert("auto_managed", 1i64)
            .insert(
                "trackers",
                vec![OwnedValue::from(vec![OwnedValue::from(
                    "udp://t.example:1",
                )])],
            )
            .to_bytes(),
    )
    .unwrap();
    let s = home.load();
    assert_eq!(s.torrents.len(), 1, "{:?}", s.warnings);
    assert_eq!(
        s.torrents[0].magnet.as_deref(),
        Some(
            format!("magnet:?xt=urn:btih:{id}&dn=A%20film&tr=udp%3A%2F%2Ft%2Eexample%3A1").as_str()
        )
    );
    assert!(s.torrents[0].torrent.is_empty());
}

/// Old versions keep the link, and no info-hash of its own.
#[test]
fn a_magnet_kept_as_its_link() {
    let home = Home::new("");
    let id = "ab".repeat(20);
    let uri = format!("magnet:?xt=urn:btih:{id}&dn=film");
    std::fs::write(
        home.dir().join(format!("BT_backup/{id}.fastresume")),
        OwnedValue::dict()
            .insert("qBt-magnetUri", uri.as_str())
            .insert("qBt-savePath", "/data")
            .to_bytes(),
    )
    .unwrap();
    let s = home.load();
    assert_eq!(s.torrents.len(), 1, "{:?}", s.warnings);
    assert_eq!(s.torrents[0].magnet.as_deref(), Some(uri.as_str()));
}

#[test]
fn what_cannot_be_read_is_told_and_the_rest_comes() {
    let home = Home::new("");
    home.add("fine", resume());
    let bad = "cd".repeat(20);
    std::fs::write(
        home.dir().join(format!("BT_backup/{bad}.fastresume")),
        "nonsense",
    )
    .unwrap();
    let s = home.load();
    assert_eq!(s.torrents.len(), 1);
    assert_eq!(s.warnings.len(), 1);
    assert!(
        s.warnings[0].to_string().starts_with(&bad),
        "{:?}",
        s.warnings
    );

    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(load(empty.path()), Err(Error::NotQbittorrent(_))));
    std::fs::write(empty.path().join("qBittorrent.conf"), "").unwrap();
    assert!(matches!(load(empty.path()), Err(Error::NoTorrents(_))));
}

#[test]
fn its_settings() {
    let home = Home::new(
        "[BitTorrent]\n\
         Session\\DefaultSavePath=/data/done\n\
         Session\\GlobalDLSpeedLimit=100\n\
         Session\\GlobalUPSpeedLimit=0\n\
         Session\\MaxConnections=-1\n\
         Session\\QueueingSystemEnabled=true\n\
         Session\\MaxActiveDownloads=7\n\
         Session\\MaxActiveTorrents=-1\n\
         Session\\DHTEnabled=false\n\
         Session\\Encryption=1\n\
         Session\\AnonymousModeEnabled=true\n\
         Session\\InterfaceName=wg0\n\
         [Network]\n\
         PortForwardingEnabled=false\n\
         Proxy\\Type=SOCKS5\n\
         Proxy\\IP=10.0.0.1\n\
         Proxy\\Port=@Variant(\\0\\0\\0\\x85\\x4\\x38)\n",
    );
    home.add("x", resume());
    let s = home.load();
    let c = &s.settings;
    assert_eq!(c.download_location.as_deref(), Some("/data/done"));
    assert_eq!(c.max_download_rate, Some(102_400));
    assert_eq!(c.max_upload_rate, None);
    assert_eq!(c.max_connections, None);
    assert_eq!(c.max_active_downloading, Some(7));
    assert_eq!(c.max_active_seeding, Some(3));
    assert_eq!(c.max_active_limit, None);
    assert_eq!(c.encryption.in_policy, 0);
    assert_eq!(c.discovery, [false, true, false, false]);
    let proxy = c.proxy.as_ref().expect("a proxy");
    assert_eq!(
        (proxy.kind, proxy.hostname.as_str(), proxy.port),
        (ClientProxyKind::Socks5, "10.0.0.1", 1080)
    );
    assert_eq!(proxy.username, "");
    for note in ["wg0", "anonymous mode"] {
        assert!(
            s.label_options.iter().any(|n| n.to_string().contains(note)),
            "{:?}",
            s.label_options
        );
    }
    // Nothing set is nothing changed.
    let plain = Home::new("");
    plain.add("x", resume());
    let s = plain.load();
    assert_eq!(s.settings, default_settings());
    assert_eq!(s.label_options, Vec::<Text>::new());
}

/// The tables of qBittorrent 5.2 (`dbresumedatastorage.cpp`), or with the columns an older
/// version had.
fn database(path: &Path, new: bool) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    let more = if new {
        ", download_path TEXT, stopped INTEGER NOT NULL DEFAULT 0, \
         inactive_seeding_time_limit INTEGER NOT NULL DEFAULT -2, \
         share_limit_action TEXT NOT NULL DEFAULT 'Default', \
         ssl_certificate TEXT, ssl_private_key TEXT, ssl_dh_params TEXT"
    } else {
        ", stopped INTEGER NOT NULL DEFAULT 0"
    };
    db.execute_batch(&format!(
        "CREATE TABLE torrents (id INTEGER PRIMARY KEY, torrent_id BLOB NOT NULL UNIQUE, \
         queue_position INTEGER NOT NULL DEFAULT -1, name TEXT, category TEXT, tags TEXT, \
         target_save_path TEXT, ratio_limit INTEGER NOT NULL, \
         seeding_time_limit INTEGER NOT NULL, has_outer_pieces_priority INTEGER NOT NULL, \
         operating_mode TEXT NOT NULL, libtorrent_resume_data BLOB NOT NULL, \
         metadata BLOB{more})"
    ))
    .unwrap();
    db
}

#[test]
fn the_database_store() {
    for new in [true, false] {
        let home = Home::new("[BitTorrent]\nSession\\ResumeDataStorageType=SQLite\n");
        // Left from before it was switched to the database.
        home.add("old store", resume());
        let path = home.dir().join("torrents.db");
        let db = database(&path, new);
        let mut ids = Vec::new();
        for (n, (name, place, stopped)) in [("second", 4, 0), ("seed", -1, 1), ("first", 2, 0)]
            .iter()
            .enumerate()
        {
            let m = metadata(name);
            ids.push(id_of(&m));
            db.execute(
                "INSERT INTO torrents (torrent_id, queue_position, category, tags, \
                 target_save_path, ratio_limit, seeding_time_limit, has_outer_pieces_priority, \
                 operating_mode, libtorrent_resume_data, metadata, stopped) \
                 VALUES (?, ?, 'tv', 'x,y', NULL, 2500, -2, 0, 'AutoManaged', ?, ?, ?)",
                rusqlite::params![ids[n], place, resume().to_bytes(), m, stopped],
            )
            .unwrap();
        }
        if new {
            db.execute(
                "UPDATE torrents SET ssl_certificate = 'c', ssl_private_key = 'k', \
                 ssl_dh_params = 'd' WHERE queue_position = 2",
                [],
            )
            .unwrap();
        }
        let before = listing(&home.dir());
        // Read while qBittorrent has it open, with rows still in its log.
        let s = home.load();
        assert_eq!(s.warnings, Vec::<Text>::new());
        let got: Vec<_> = s
            .torrents
            .iter()
            .map(|t| (t.id.as_str(), t.queue, t.paused))
            .collect();
        assert_eq!(
            got,
            [
                (ids[2].as_str(), Some(0), false),
                (ids[0].as_str(), Some(1), false),
                (ids[1].as_str(), None, true)
            ]
        );
        assert_eq!(s.torrents[0].label.as_deref(), Some("tv"));
        assert_eq!(s.torrents[0].seed_limits.map(|l| l.ratio), Some(2.5));
        assert_eq!(s.torrents[0].tags, ["x", "y"]);
        assert_eq!(s.torrents[0].certificate, new.then(ssl));
        assert_eq!(s.torrents[1].certificate, None);
        let install = Install::locate(&Files::here(), &home.dir()).unwrap();
        assert_eq!(
            saved_states(&install, &ids[..2]).unwrap(),
            HashMap::from([(ids[0].clone(), false), (ids[1].clone(), true)])
        );
        // Nothing was written beside it.
        assert_eq!(listing(&home.dir()), before);
        drop(db);
        assert_eq!(super::database::count(&Files::here(), &path).unwrap(), 3);
    }
}

fn ssl() -> CertificateFiles {
    CertificateFiles {
        certificate: "c".into(),
        private_key: Some("k".into()),
        dh_params: Some("d".into()),
    }
}

#[test]
fn the_certificate_of_an_ssl_torrent() {
    let home = Home::new("");
    let ssl_resume = |key: &str| {
        resume()
            .insert("qBt-sslCertificate", "c")
            .insert("qBt-sslPrivateKey", key)
            .insert("qBt-sslDhParams", "d")
    };
    home.add("with", ssl_resume("k"));
    // Half of it is of no use.
    home.add("half", ssl_resume(""));
    home.add("without", resume());
    let found: Vec<_> = (home.load().torrents)
        .into_iter()
        .filter_map(|t| t.certificate)
        .collect();
    assert_eq!(found, [ssl()]);
}

fn listing(dir: &Path) -> Vec<(String, u64)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.metadata().unwrap().len(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn every_folder_of_an_installation_leads_to_it() {
    let root = tempfile::tempdir().unwrap();
    let make = |settings: &str, data: &str| {
        let (s, d) = (root.path().join(settings), root.path().join(data));
        std::fs::create_dir_all(&s).unwrap();
        std::fs::create_dir_all(d.join("BT_backup")).unwrap();
        std::fs::write(s.join("qBittorrent.conf"), "").unwrap();
        (s, d)
    };
    // Linux's own, from either of its two.
    let (config, data) = make(
        "home/a/.config/qBittorrent",
        "home/a/.local/share/qBittorrent",
    );
    for dir in [&config, &data] {
        let i = Install::locate(&Files::here(), dir).unwrap();
        assert_eq!((&i.root, i.data.as_ref()), (&config, Some(&data)));
    }
    // A profile: itself, the folder given as `--profile`, or either half.
    let (config, data) = make("p/qBittorrent/config", "p/qBittorrent/data");
    let base = root.path().join("p/qBittorrent");
    for dir in [&base, &root.path().join("p"), &config, &data] {
        let i = Install::locate(&Files::here(), dir).unwrap();
        assert_eq!(
            (&i.root, &i.config, i.data.as_ref()),
            (&base, &config, Some(&data)),
            "{}",
            dir.display()
        );
    }
    // A container's, from the folder around it.
    let (both, _) = make("c/config/qBittorrent", "c/config/qBittorrent");
    let i = Install::locate(&Files::here(), &root.path().join("c/config")).unwrap();
    assert_eq!((&i.root, i.data.as_ref()), (&both, Some(&both)));
    assert_eq!(Install::locate(&Files::here(), root.path()), None);
}

#[cfg(target_os = "linux")]
#[test]
fn finds_the_one_that_runs() {
    let root = tempfile::tempdir().unwrap();
    let path = |p: &str| root.path().join(p);
    for user in ["a", "b"] {
        let home = path(&format!("home/{user}"));
        std::fs::create_dir_all(home.join(".config/qBittorrent")).unwrap();
        std::fs::write(
            home.join(".config/qBittorrent/qBittorrent.conf"),
            "[Preferences]\nWebUI\\Enabled=true\nWebUI\\Port=8123\n",
        )
        .unwrap();
        std::fs::create_dir_all(home.join(".local/share/qBittorrent/BT_backup")).unwrap();
    }
    let proc = path("proc/77");
    std::fs::create_dir_all(&proc).unwrap();
    std::fs::write(proc.join("cmdline"), "/usr/bin/qbittorrent-nox\0-d\0").unwrap();
    std::fs::write(
        proc.join("environ"),
        format!("HOME={}\0", path("home/b").display()),
    )
    .unwrap();
    let places = Places {
        proc: Some(path("proc")),
        home_parents: vec![path("home")],
        ..Places::default()
    };
    let found = discover::discover(&places);
    let got: Vec<_> = found
        .iter()
        .map(|f| (f.name.as_str(), f.running, f.control_port, f.torrents))
        .collect();
    assert_eq!(
        got,
        [
            ("b", true, Some(8123), Some(0)),
            ("a", false, Some(8123), Some(0))
        ]
    );
    let install = |user: &str| {
        Install::locate(
            &Files::here(),
            &path(&format!("home/{user}/.config/qBittorrent")),
        )
        .unwrap()
    };
    assert!(matches!(install("b").is_running(&places), Running::Yes(_)));
    assert!(matches!(install("a").is_running(&places), Running::No));
}

/// A lock that is held says it runs, even where its process can't be seen; on Unix, one that
/// nobody holds says it doesn't.
#[cfg(target_os = "linux")]
#[test]
fn its_lock_file_says_whether_it_runs() {
    use rustix::fs::{FlockOperation, flock};
    let home = Home::new("");
    let install = Install::locate(&Files::here(), &home.dir()).unwrap();
    let places = Places::default();
    let lock = home.dir().join("lockfile");
    std::fs::write(&lock, "").unwrap();
    assert!(matches!(install.is_running(&places), Running::No));
    {
        let f = std::fs::File::open(&lock).unwrap();
        flock(&f, FlockOperation::NonBlockingLockExclusive).unwrap();
        assert!(matches!(install.is_running(&places), Running::Maybe));
        assert!(
            discover::discover(&Places {
                candidates: vec![home.dir()],
                ..Places::default()
            })[0]
                .running
        );
    }
}

#[test]
fn where_its_web_ui_listens() {
    let nox = Invocation {
        program: PathBuf::from("/usr/bin/qbittorrent-nox"),
        ..Invocation::default()
    };
    let listens = |conf: &str, run: Option<&Invocation>| {
        web::listens(&Ini::parse(conf), run).map(|l| (l.https, l.host, l.port))
    };
    let at = |https, host: &str, port| Some((https, host.to_owned(), port));
    // Off unless turned on, but for the headless program.
    assert_eq!(listens("", None), None);
    assert_eq!(listens("", Some(&nox)), at(false, "127.0.0.1", 8080));
    assert_eq!(listens("[WebUI]\nEnabled=false\n", Some(&nox)), None);
    // As 5.2 keeps them, and as older versions did.
    assert_eq!(
        listens("[WebUI]\nEnabled=true\nAddress=*\nPort=90\n", None),
        at(false, "127.0.0.1", 90)
    );
    assert_eq!(
        listens(
            "[Preferences]\nWebUI\\Enabled=true\nWebUI\\Address=10.0.0.5\nWebUI\\HTTPS\\Enabled=true\n",
            None
        ),
        at(true, "10.0.0.5", 8080)
    );
    assert_eq!(
        listens("[WebUI]\nEnabled=true\nAddress=::\n", None),
        at(false, "[::1]", 8080)
    );
    // The command line decides over the settings.
    let moved = Invocation {
        args: vec!["--webui-port=9000".to_owned()],
        ..nox
    };
    assert_eq!(
        listens("[WebUI]\nPort=90\n", Some(&moved)),
        at(false, "127.0.0.1", 9000)
    );
    // The key is for using, not for showing.
    let l = web::listens(
        &Ini::parse("[WebUI]\nEnabled=true\nAPIKey=qbt_secret\n"),
        None,
    )
    .unwrap();
    assert_eq!(l.api_key.as_deref(), Some("qbt_secret"));
    assert!(!format!("{l:?}").contains("secret"));
}
