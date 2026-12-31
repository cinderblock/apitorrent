use apitorrent_text::Text;
use std::collections::HashMap;

use apitorrent_bencode::OwnedValue;
use apitorrent_types::{SeedLimitAction, SeedLimits};

use super::*;
use crate::files::Files;
use crate::system::{Places, Running};
use crate::{ClientEncryption, ClientProxyKind};

const KIND: ClientKind = ClientKind::Utorrent;

/// Two pieces of 32 KiB, the second cut short: `a.bin` is the first, and `b.txt` has the rest.
fn metadata(name: &str) -> Vec<u8> {
    let file = |length: i64, path: &str| {
        OwnedValue::dict()
            .insert("length", length)
            .insert("path", vec![OwnedValue::from(path)])
    };
    torrent(
        OwnedValue::dict()
            .insert("files", vec![file(32768, "a.bin"), file(20000, "b.txt")])
            .insert("name", name)
            .insert("piece length", 32768i64)
            .insert("pieces", vec![7u8; 40]),
    )
}

fn single(name: &str) -> Vec<u8> {
    torrent(
        OwnedValue::dict()
            .insert("length", 100i64)
            .insert("name", name)
            .insert("piece length", 32768i64)
            .insert("pieces", vec![7u8; 20]),
    )
}

fn torrent(info: OwnedValue) -> Vec<u8> {
    OwnedValue::dict()
        .insert("announce", "https://tracker.example/announce")
        .insert("info", info)
        .to_bytes()
}

fn id_of(metadata: &[u8]) -> String {
    let t = Torrent::from_bytes(metadata).unwrap();
    t.info_hashes().get_v1().unwrap().to_hex()
}

/// The entry of a running, finished torrent.
fn item(metadata: &[u8], path: &str) -> OwnedValue {
    OwnedValue::dict()
        .insert("info", hex::decode(id_of(metadata)).unwrap())
        .insert("path", path)
        .insert("added_on", 1_700_000_000i64)
        .insert("completed_on", 1_700_000_900i64)
        .insert("downloaded", 400i64)
        .insert("uploaded", 5000i64)
        .insert("seedtime", 90i64)
        .insert("started", 2i64)
        .insert("order", -1i64)
        .insert("have", vec![0b11u8])
        .insert("prio", vec![8u8, 8])
        .insert(
            "trackers",
            vec![OwnedValue::from("https://tracker.example/announce")],
        )
}

struct Home {
    root: tempfile::TempDir,
    list: OwnedValue,
}

impl Home {
    #[allow(clippy::needless_pass_by_value, reason = "each call builds its own")]
    fn new(settings: OwnedValue) -> Self {
        let home = Self {
            root: tempfile::tempdir().unwrap(),
            list: OwnedValue::dict()
                .insert(".fileguard", "0123456789")
                .insert("rec", OwnedValue::dict()),
        };
        home.write("settings.dat", &settings.to_bytes());
        home
    }

    fn dir(&self) -> &Path {
        self.root.path()
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.dir().join(name), bytes).unwrap();
    }

    fn list(&mut self, key: &str, item: OwnedValue) {
        self.list = std::mem::replace(&mut self.list, OwnedValue::dict()).insert(key, item);
        self.write("resume.dat", &self.list.to_bytes());
    }

    /// Add a torrent with its `.torrent` file.
    fn add(&mut self, metadata: &[u8], item: OwnedValue) {
        self.write("film.torrent", metadata);
        self.list("film.torrent", item);
    }

    fn load(&self) -> ClientState {
        let dir = self.dir().to_path_buf();
        crate::testing::from_both(move |places| load_on(KIND, places, &dir, Which::All))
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

fn empty() -> OwnedValue {
    OwnedValue::dict()
}

#[test]
fn a_seeding_torrent_comes_over_whole() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    home.add(
        &m,
        item(&m, r"D:\movies\film")
            .insert("label", "movies")
            .insert(
                "labels",
                vec![OwnedValue::from("movies"), "hd".into(), "old".into()],
            )
            .insert("upspeed", 2048i64)
            .insert("ulslots", 9i64)
            .insert("max_connections", 50i64)
            .insert("superseed", 1i64)
            .insert("started", 1i64)
            .insert("run_program", "notify.exe"),
    );
    let t = home.one();
    assert_eq!(t.id, id_of(&m));
    assert_eq!(t.torrent, m);
    assert!(t.complete());
    assert!(!t.paused);
    assert_eq!(t.save_path.as_deref(), Some(r"D:\movies"));
    assert_eq!(t.renamed, HashMap::new());
    assert_eq!(t.file_priorities, Some(vec![4, 4]));
    assert_eq!(t.trackers, None);
    assert_eq!(t.label.as_deref(), Some("movies"));
    assert_eq!(t.queue, None);
    assert_eq!(t.added_at, Some(1_700_000_000));
    assert_eq!(t.completed_at, Some(1_700_000_900));
    assert_eq!((t.total_downloaded, t.total_uploaded), (400, 5000));
    assert_eq!(t.seeding_secs, 90);
    assert_eq!((t.max_download_rate, t.max_upload_rate), (None, Some(2048)));
    // 50 is the setting's, so it isn't its own.
    assert_eq!((t.max_connections, t.max_upload_slots), (None, Some(9)));
    assert!(t.super_seed);
    assert_eq!(t.seed_limits, None);
    assert_eq!(t.tags, ["hd", "old"], "its other labels");
    assert_eq!(
        t.not_carried,
        [
            "started outside the queue (apitorrent's queue manages every torrent)",
            "a program it runs when it finishes",
        ]
    );
}

/// `have` has the lowest bit first, and only what is checked counts.
#[test]
fn an_unfinished_torrent_keeps_its_progress() {
    let mut home = Home::new(empty().insert("append_incomplete", 1i64));
    let m = metadata("film");
    let unfinished = item(&m, "/srv/new/film")
        .insert("order", 3i64)
        .insert("started", 3i64)
        .insert("have", vec![0b01u8]);
    home.add(&m, unfinished.clone());
    let t = home.one();
    assert_eq!(t.pieces, Some(vec![1, 0]));
    assert_eq!(t.queue, Some(3));
    assert!(t.paused);
    // The setting says the unfinished one has the ending.
    assert_eq!(t.unfinished_ending.as_deref(), Some(".!ut"));
    assert_eq!(t.renamed, HashMap::from([(1, "film/b.txt.!ut".to_owned())]));

    // Its own list of them goes first.
    home.add(&m, unfinished.clone().insert("suffixes", vec![0b01u8]));
    assert_eq!(
        home.one().renamed,
        HashMap::from([(0, "film/a.bin.!ut".to_owned())])
    );

    home.add(&m, unfinished.insert("hashed", vec![0u8]));
    assert_eq!(home.one().pieces, Some(vec![0, 0]));
}

#[test]
fn files_on_disk_decide_which_are_unfinished() {
    let mut home = Home::new(empty().insert("append_incomplete", 1i64));
    let m = metadata("film");
    let data = home.dir().join("data");
    std::fs::create_dir_all(data.join("film")).unwrap();
    std::fs::write(data.join("film/a.bin.!ut"), b"").unwrap();
    std::fs::write(data.join("film/b.txt"), b"").unwrap();
    home.add(
        &m,
        item(&m, &data.join("film").to_string_lossy()).insert("have", vec![0u8]),
    );
    assert_eq!(
        home.one().renamed,
        HashMap::from([(0, "film/a.bin.!ut".to_owned())])
    );
}

#[test]
fn renamed_and_moved_files_are_followed() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    let target = |i: i64, path: &str| OwnedValue::List(vec![i.into(), path.into()]);

    // Another name for its folder is another path for every file.
    home.add(
        &m,
        item(&m, r"D:\The film\").insert("targets", vec![target(1, r"notes\c.txt")]),
    );
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some(r"D:\"));
    assert_eq!(
        t.renamed,
        HashMap::from([
            (0, "The film/a.bin".to_owned()),
            (1, "The film/notes/c.txt".to_owned()),
        ])
    );

    // An absolute path beside it is still in the save path.
    home.add(
        &m,
        item(&m, r"D:\new\film").insert("targets", vec![target(1, r"d:\New\other\c.txt")]),
    );
    let t = home.one();
    assert_eq!(t.renamed, HashMap::from([(1, "other/c.txt".to_owned())]));
    assert!(t.complete() && !t.paused);

    // One that isn't would look missing.
    home.add(
        &m,
        item(&m, r"D:\new\film").insert("targets", vec![target(1, r"E:\c.txt")]),
    );
    let t = home.one();
    assert!(t.paused);
    assert_eq!(t.pieces, None);
    assert_eq!(
        t.not_carried,
        ["1 of its files is in a folder apart from the others, so it comes in paused"]
    );

    // The path of a single file is the file's.
    let m = single("film.mkv");
    home.add(
        &m,
        item(&m, "/srv/new/My film.mkv").insert("prio", vec![12u8]),
    );
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/srv/new"));
    assert_eq!(t.renamed, HashMap::from([(0, "My film.mkv".to_owned())]));
    assert_eq!(t.file_priorities, Some(vec![7]));
}

/// The part of a shared piece that is a skipped file's may be in µTorrent's part file, where
/// the engine finds it.
#[test]
fn a_piece_shared_with_a_skipped_file_is_kept() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    home.add(&m, item(&m, "/srv/film").insert("prio", vec![8u8, 128]));
    let t = home.one();
    assert_eq!(t.file_priorities, Some(vec![4, 0]));
    assert_eq!(t.pieces, Some(vec![1, 1]));
}

/// With pad files in between, every other byte is one's.
#[test]
fn priorities_come_in_pairs_for_newer_torrents() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    home.add(
        &m,
        item(&m, "/srv/film").insert("prio", vec![2u8, 128, 9, 128]),
    );
    assert_eq!(home.one().file_priorities, Some(vec![1, 7]));
    home.add(&m, item(&m, "/srv/film").insert("prio", vec![8u8; 9]));
    let t = home.one();
    assert!(t.paused);
    assert_eq!(t.file_priorities, None);
    assert_eq!(t.not_carried.len(), 1);
}

#[test]
fn trackers_come_over_when_they_were_changed() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    home.add(
        &m,
        item(&m, "/srv/film").insert(
            "trackers",
            vec![
                OwnedValue::from("udp://new.example:1"),
                vec![OwnedValue::from("https://a.example/x"), "".into()].into(),
            ],
        ),
    );
    assert_eq!(
        home.one().trackers,
        Some(vec![
            vec!["udp://new.example:1".to_owned()],
            vec!["https://a.example/x".to_owned()],
        ])
    );
}

#[test]
fn a_magnet_link_comes_over_as_one() {
    let mut home = Home::new(empty());
    let id = "c".repeat(40);
    let uri = format!("magnet:?xt=urn:btih:{id}&dn=film");
    home.list(
        &uri,
        OwnedValue::dict()
            .insert("info", hex::decode(&id).unwrap())
            .insert("path", r"D:\new")
            .insert("started", 2i64),
    );
    let t = home.one();
    assert_eq!((t.id, t.magnet), (id, Some(uri)));
    assert_eq!(t.save_path.as_deref(), Some(r"D:\new"));
    assert!(!t.paused);
}

/// Neither is skipped without a word when its entry lacks the id.
#[test]
fn entries_without_an_id_are_still_torrents() {
    let mut home = Home::new(empty());
    let id = "c".repeat(40);
    let uri = format!("magnet:?xt=urn:btih:{id}&dn=film");
    home.list(&uri, empty().insert("started", 2i64));
    let m = metadata("film");
    home.write("film.torrent", &m);
    home.list("film.torrent", empty().insert("path", "/srv/film"));
    home.list("gone.torrent", empty().insert("path", "/srv/gone"));
    let s = home.load();
    let mut ids: Vec<&str> = s.torrents.iter().map(|t| t.id.as_str()).collect();
    ids.sort_unstable();
    let mut want = [id.clone(), id_of(&m)];
    want.sort_unstable();
    assert_eq!(ids, want);
    assert_eq!(s.warnings, ["gone.torrent: its .torrent file isn't there"]);

    let install = Install::locate(&Files::here(), home.dir()).unwrap();
    assert_eq!(listed(&install, &want).unwrap(), want);
}

/// An emoji is two halves there, each encoded by itself.
#[test]
fn names_outside_the_basic_plane_are_read() {
    let halves = b"film \xed\xa0\xbc\xed\xb6\x95 two\xff";
    assert_eq!(text(halves), "film \u{1f195} two\u{fffd}");
    assert_eq!(text("film \u{1f195}".as_bytes()), "film \u{1f195}");

    let mut home = Home::new(empty());
    let m = metadata("film \u{1f195}");
    home.write("film \u{1f195}.torrent", &m);
    let path = [b"/srv/".as_slice(), b"film \xed\xa0\xbc\xed\xb6\x95"].concat();
    home.list = empty().insert(
        b"film \xed\xa0\xbc\xed\xb6\x95.torrent".to_vec(),
        item(&m, "").insert("path", path),
    );
    home.write("resume.dat", &home.list.to_bytes());
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/srv"));
    assert_eq!(t.renamed, HashMap::new());
}

#[test]
fn torrent_files_kept_apart_are_found() {
    let apart = tempfile::tempdir().unwrap();
    let m = metadata("film");
    std::fs::write(apart.path().join("film.torrent"), &m).unwrap();
    let mut home = Home::new(
        empty()
            .insert("dir_torrent_files_flag", 1i64)
            .insert("dir_torrent_files", &*apart.path().to_string_lossy()),
    );
    home.list("film.torrent", item(&m, "/srv/film"));
    assert_eq!(home.one().torrent, m);
}

#[test]
fn what_cant_be_read_is_said() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    home.list("gone.torrent", item(&m, "/srv/film"));
    home.add(&metadata("other"), item(&m, "/srv/film"));
    let s = home.load();
    assert_eq!(s.torrents, Vec::new());
    assert_eq!(
        s.warnings,
        [
            "film.torrent: its .torrent file is for another torrent",
            "gone.torrent: its .torrent file isn't there",
        ]
    );

    std::fs::remove_file(home.dir().join("settings.dat")).unwrap();
    assert!(
        home.load().warnings[0]
            .to_string()
            .starts_with("settings.dat couldn't be read")
    );
    home.write("resume.dat", b"d3:");
    let e = load(KIND, home.dir()).unwrap_err().to_string();
    assert!(e.contains("resume.dat"), "{e}");
    let e = load(KIND, Path::new("/nowhere")).unwrap_err().to_string();
    assert!(e.contains("isn't a µTorrent folder"), "{e}");
}

#[test]
fn seeding_goals_become_limits() {
    let stops = || {
        empty()
            .insert("seed_prio_limitul_flag", 1i64)
            .insert("seed_prio_limitul", 0i64)
    };
    let limits = |ratio: f64, seed_minutes: u32| SeedLimits {
        ratio,
        seed_minutes,
        idle_minutes: 0,
        action: SeedLimitAction::Pause,
    };
    let m = metadata("film");
    let seeding = || item(&m, "/srv/film");

    // It goes on seeding at its goal, unless it is set to stop.
    let mut home = Home::new(empty());
    home.add(&m, seeding());
    assert_eq!(home.one().seed_limits, None);
    assert_eq!(home.load().settings.seed_limits, None);

    let mut home = Home::new(stops());
    home.add(&m, seeding());
    assert_eq!(home.one().seed_limits, Some(limits(2.0, 0)));
    assert_eq!(home.load().settings.seed_limits, Some(limits(2.0, 0)));

    let own = |ratio: i64, seconds: i64, seeds: i64| {
        seeding()
            .insert("override_seedsettings", 1i64)
            .insert("wanted_ratio", ratio)
            .insert("wanted_seedtime", seconds)
            .insert("wanted_seednum", seeds)
    };
    for (item, want) in [
        (own(1500, 0, 0), Some(limits(1.5, 0))),
        (own(0, 90, 0), Some(limits(0.0, 2))),
        (own(0, 0, 0), Some(limits(0.0, 1))),
        (own(-1, 60, 0), None),
    ] {
        home.add(&m, item);
        assert_eq!(home.one().seed_limits, want);
    }
    // All have to be reached there, and any one is enough here.
    for (item, note) in [
        (
            own(1500, 3600, 0),
            "stop after a ratio of 1.5 and 60 minutes of seeding",
        ),
        (own(0, 0, 3), "stop after 3 other seeds"),
    ] {
        home.add(&m, item);
        let t = home.one();
        assert_eq!(t.seed_limits, None);
        assert_eq!(t.not_carried, [note]);
    }
}

#[test]
fn finished_downloads_move_where_it_moves_them() {
    let moves = |defaults: i64| {
        empty()
            .insert("dir_active_download_flag", 1i64)
            .insert("dir_active_download", r"D:\new")
            .insert("dir_completed_download_flag", 1i64)
            .insert("dir_completed_download", r"D:\done")
            .insert("dir_add_label", 1i64)
            .insert("move_if_defdir", defaults)
    };
    let m = metadata("film");
    let to = |settings: OwnedValue, path: &str, have: u8| {
        let mut home = Home::new(settings);
        home.add(
            &m,
            item(&m, path)
                .insert("have", vec![have])
                .insert("label", "tv"),
        );
        home.one().move_completed
    };
    let done = Some(r"D:\done\tv".to_owned());
    assert_eq!(to(moves(1), r"D:\new\film", 1), done);
    assert_eq!(to(moves(1), r"E:\film", 1), None);
    assert_eq!(to(moves(0), r"E:\film", 1), done);
    assert_eq!(to(moves(0), r"D:\new\film", 3), None);
}

#[test]
fn settings_come_over() {
    let home = Home::new(
        empty()
            .insert("dir_active_download_flag", 1i64)
            .insert("dir_active_download", r"D:\new")
            .insert("dir_autoload", r"D:\watched")
            .insert("max_ul_rate", 10i64)
            .insert("max_dl_rate", -1i64)
            .insert("conns_globally", 300i64)
            .insert("conns_per_torrent", 80i64)
            .insert("max_active_torrent", 20i64)
            .insert("dht", 0i64)
            .insert("encryption_mode", 2i64)
            .insert("encryption_allow_legacy", 0i64)
            .insert("proxy.type", 2i64)
            .insert("proxy.proxy", "proxy.example")
            .insert("proxy.port", 1080i64)
            .insert("dir_completed_download_flag", 1i64)
            .insert("dir_completed_download", r"D:\done")
            .insert("proxy.auth", 1i64)
            .insert("proxy.username", "me")
            .insert("proxy.password", "s3cret")
            .insert("proxy.p2p", 1i64)
            .insert("seed_prio_limitul_flag", 1i64)
            .insert("seed_prio_limitul", 5i64)
            .insert("sched_enable", 1i64)
            .insert("finish_cmd", "notify.exe"),
    );
    home.write("ipfilter.dat", b"");
    let s = home.load();
    let c = &s.settings;
    assert_eq!(c.download_location.as_deref(), Some(r"D:\new"));
    assert_eq!(c.move_completed.as_deref(), Some(r"D:\done"));
    assert_eq!(
        (c.max_upload_rate, c.max_download_rate),
        (Some(10240), None)
    );
    assert_eq!(c.max_connections, Some(300));
    assert_eq!(c.max_active_downloading, Some(5));
    assert_eq!(c.max_active_limit, Some(20));
    assert_eq!(c.discovery, [false, true, true, true]);
    assert_eq!(
        c.encryption,
        ClientEncryption {
            in_policy: 0,
            out_policy: 0,
            level: 2
        }
    );
    let proxy = c.proxy.as_ref().unwrap();
    assert_eq!(proxy.kind, ClientProxyKind::Socks5);
    assert_eq!(
        (proxy.hostname.as_str(), proxy.port),
        ("proxy.example", 1080)
    );
    assert_eq!((&*proxy.username, &*proxy.password), ("me", "s3cret"));
    assert!(proxy.proxy_peer_connections && !proxy.proxy_hostnames);
    assert_eq!(
        s.label_options,
        [
            "uploading at 5 KiB/s once a torrent has seeded enough",
            "at most 80 peers for each torrent",
            "its IP filter",
            "its schedule",
            "a program it runs when a torrent finishes",
        ]
    );
    assert_eq!(default_settings().max_active_limit, Some(8));
}

#[test]
fn paths_are_read_as_they_were_written() {
    assert_eq!(split(r"C:\a\b"), (r"C:\a", "b"));
    assert_eq!(split(r"C:\b\"), (r"C:\", "b"));
    assert_eq!(split("/b"), ("/", "b"));
    assert_eq!(split(r"/a/b\c"), ("/a", r"b\c"));
    assert_eq!(split("b.torrent"), ("", "b.torrent"));
    assert_eq!(under(r"C:\", r"c:\a\b").as_deref(), Some("a/b"));
    assert_eq!(under("/a", "/ab/c"), None);
    assert_eq!(under("/a", "/A/c"), None);
    assert_eq!(under("/a", "/a"), None);
}

/// A `/proc`, and a home folder with a Wine prefix.
struct Machine {
    root: tempfile::TempDir,
    places: Places,
}

impl Machine {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("proc")).unwrap();
        let places = Places {
            proc: Some(root.path().join("proc")),
            ..Places::default()
        };
        Self { root, places }
    }

    /// A folder with settings in it, and a torrent.
    fn install(&self, at: &str) -> PathBuf {
        let dir = self.root.path().join(at);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.dat"), b"de").unwrap();
        std::fs::write(dir.join("resume.dat"), b"d9:a.torrentd4:info1:xee").unwrap();
        dir
    }

    fn run(&self, pid: u32, command: &str) {
        let dir = self.root.path().join(format!("proc/{pid}"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("cmdline"), command.replace('|', "\0")).unwrap();
        let home = self.root.path().join("home").display().to_string();
        std::fs::write(dir.join("environ"), format!("HOME={home}\0")).unwrap();
    }

    fn runs(&self, kind: ClientKind, dir: &Path) -> bool {
        matches!(discover::running(kind, &self.places, dir), Running::Yes(_))
    }
}

#[test]
fn a_server_is_found_by_its_settings_folder() {
    let mut m = Machine::new();
    let one = m.install("srv/one");
    let two = m.install("srv/two");
    m.places.candidates = vec![one.clone(), two.clone(), m.root.path().join("proc")];
    m.run(
        7,
        &format!("/opt/utserver|-settingspath|{}|-daemon|", one.display()),
    );
    assert!(m.runs(KIND, &one));
    assert!(!m.runs(KIND, &two));
    assert!(!m.runs(ClientKind::Bittorrent, &one));
    let found: Vec<_> = discover::discover(KIND, &m.places)
        .into_iter()
        .map(|f| (f.name, f.running, f.torrents, f.problem))
        .collect();
    assert_eq!(
        found,
        [
            ("one".to_owned(), true, Some(1), None),
            ("two".to_owned(), false, Some(1), None),
        ]
    );
}

/// The folder it is started from goes first, when it has settings.
#[test]
fn one_beside_its_settings_uses_those() {
    let m = Machine::new();
    let dir = m.install("apps/uTorrent");
    m.run(7, &format!("{}/uTorrent.exe|", dir.display()));
    assert!(m.runs(KIND, &dir));
    let m = Machine::new();
    let dir = m.install("apps/uTorrent");
    m.run(
        7,
        &format!("{}/updates/3.6.0_1/utorrentie.exe|", dir.display()),
    );
    assert!(m.runs(KIND, &dir));
}

#[cfg(target_os = "linux")]
#[test]
fn one_under_wine_is_seen() {
    let m = Machine::new();
    let dir = m.install("home/.wine/drive_c/users/me/AppData/Roaming/BitTorrent");
    m.run(7, r"C:\Program Files\BitTorrent\BitTorrent.exe|/MINIMIZED|");
    assert!(m.runs(ClientKind::Bittorrent, &dir));
    assert!(!m.runs(KIND, &dir));
}

#[test]
fn only_its_own_programs_count() {
    let m = Machine::new();
    let dir = m.install("apps/uTorrent");
    for (pid, other) in [
        "uTorrentView.exe",
        "rtorrent",
        "utweb.exe",
        "uTorrent.torrent.txt",
    ]
    .iter()
    .enumerate()
    {
        m.run(
            u32::try_from(pid).unwrap() + 1,
            &format!("{}/{other}|", dir.display()),
        );
    }
    // The last one looks like one of its versions.
    assert!(m.runs(KIND, &dir));
    std::fs::remove_file(m.root.path().join("proc/4/cmdline")).unwrap();
    assert!(!m.runs(KIND, &dir));
    m.run(9, &format!("{}/uTorrent (1).exe|", dir.display()));
    assert!(m.runs(KIND, &dir));
}

#[test]
fn its_list_says_what_it_has() {
    let mut home = Home::new(empty());
    let m = metadata("film");
    home.add(&m, item(&m, "/srv/film"));
    let install = Install::locate(&Files::here(), home.dir()).unwrap();
    let ids = [id_of(&m), "b".repeat(40)];
    assert_eq!(listed(&install, &ids).unwrap(), [id_of(&m)]);
}
