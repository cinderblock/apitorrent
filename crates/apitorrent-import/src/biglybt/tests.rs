use apitorrent_bencode::OwnedValue;
use apitorrent_text::Text;
use data_encoding::BASE32_NOPAD;

use super::*;
use crate::remote::{AskError, Installation as _};
#[cfg(target_os = "linux")]
use crate::system::{Invocation, Uses};
use crate::system::{Places, Running};
use crate::transmission::rpc::Listens;
use crate::{ClientEncryption, ClientProxyKind};

/// Three pieces: `a.bin` is the first, `sub/b"c.txt` the second, and `d.txt` the third.
fn metadata(name: &str) -> OwnedValue {
    let file = |path: &[&str]| {
        OwnedValue::dict().insert("length", 32768i64).insert(
            "path",
            path.iter()
                .map(|p| OwnedValue::from(*p))
                .collect::<Vec<_>>(),
        )
    };
    OwnedValue::dict()
        .insert("announce", "https://tracker.example/announce")
        .insert(
            "info",
            OwnedValue::dict()
                .insert(
                    "files",
                    vec![
                        file(&["a.bin"]),
                        file(&["sub", "b\"c.txt"]),
                        file(&["d.txt"]),
                    ],
                )
                .insert("name", name)
                .insert("piece length", 32768i64)
                .insert("pieces", vec![7u8; 60]),
        )
}

fn one_file(name: &str) -> OwnedValue {
    OwnedValue::dict()
        .insert("announce", "https://tracker.example/announce")
        .insert(
            "info",
            OwnedValue::dict()
                .insert("length", 40000i64)
                .insert("name", name)
                .insert("piece length", 32768i64)
                .insert("pieces", vec![7u8; 40]),
        )
}

fn hash_of(torrent: &OwnedValue) -> Vec<u8> {
    let t = Torrent::from_bytes(&torrent.to_bytes()).unwrap();
    t.info_hashes().get_v1().unwrap().0.to_vec()
}

fn texts_of(all: &[&str]) -> OwnedValue {
    all.iter()
        .map(|t| OwnedValue::from(*t))
        .collect::<Vec<_>>()
        .into()
}

fn resume(pieces: &[u8]) -> OwnedValue {
    OwnedValue::dict().insert(
        "data",
        OwnedValue::dict()
            .insert("resume data", pieces)
            .insert("valid", 1i64),
    )
}

/// A download that waits for its turn.
fn entry() -> OwnedValue {
    OwnedValue::dict()
        .insert("save_dir", "/data/films")
        .insert("save_file", "film")
        .insert("torrent", "/nowhere/film.torrent")
        .insert("persistent", 1i64)
        .insert("state", 75i64)
        .insert("position", 1i64)
        .insert("creationTime", 1_700_000_000_123i64)
}

/// A folder of its, with what is put in it.
struct Home {
    root: tempfile::TempDir,
    kind: ClientKind,
    downloads: Vec<OwnedValue>,
}

impl Home {
    fn new() -> Self {
        let home = Self {
            root: tempfile::tempdir().unwrap(),
            kind: ClientKind::Biglybt,
            downloads: Vec::new(),
        };
        std::fs::create_dir(home.dir().join("active")).unwrap();
        home.write(DOWNLOADS, &OwnedValue::dict());
        home.settings(OwnedValue::dict());
        home
    }

    fn dir(&self) -> &Path {
        self.root.path()
    }

    fn write(&self, name: &str, value: &OwnedValue) {
        std::fs::write(self.dir().join(name), value.to_bytes()).unwrap();
    }

    #[allow(clippy::needless_pass_by_value, reason = "each call builds its own")]
    fn settings(&self, settings: OwnedValue) {
        self.write("biglybt.config", &settings);
    }

    /// Add a download with this state in its `.dat`; returns its id.
    #[allow(clippy::needless_pass_by_value, reason = "each call builds its own")]
    fn add(&mut self, torrent: &OwnedValue, item: OwnedValue, dat: OwnedValue) -> String {
        let hash = hash_of(torrent);
        let id = hex::encode(&hash);
        self.write(&format!("active/{}.dat", id.to_uppercase()), &dat);
        self.downloads.push(item.insert("torrent_hash", hash));
        self.write(
            DOWNLOADS,
            &OwnedValue::dict().insert("downloads", self.downloads.clone()),
        );
        id
    }

    fn load(&self) -> ClientState {
        let (kind, dir) = (self.kind, self.dir().to_path_buf());
        crate::testing::from_both(move |places| load_on(kind, places, &dir, Which::All))
    }

    fn one(&self) -> ClientTorrent {
        let s = self.load();
        assert_eq!(s.warnings, Vec::<Text>::new());
        let [t] = &s.torrents[..] else {
            panic!("{:?}", s.torrents)
        };
        t.clone()
    }
}

/// What is read of one download with three files.
fn read_one(item: OwnedValue, attributes: OwnedValue, pieces: &[u8]) -> ClientTorrent {
    let mut home = Home::new();
    let torrent = metadata("film");
    let dat = torrent
        .clone()
        .insert("attributes", attributes)
        .insert("resume", resume(pieces));
    home.add(&torrent, item, dat);
    home.one()
}

#[test]
fn a_seeding_torrent_comes_over_whole() {
    let mut home = Home::new();
    let torrent = metadata("film");
    let dat = torrent
        .clone()
        .insert("announce", "dht://ABC.dht/announce")
        .insert(
            "announce-list",
            vec![
                texts_of(&["https://b.example/announce", "https://a.example/announce"]),
                texts_of(&["dht://ABC.dht/announce"]),
            ],
        )
        .insert("azureus_properties", OwnedValue::dict())
        .insert("resume", resume(&[1, 1, 1]))
        .insert(
            "attributes",
            OwnedValue::dict()
                .insert("category", "movies")
                .insert("flags", 0x2000i64)
                .insert("networks", texts_of(&["Public", "I2P"]))
                .insert("peersources", texts_of(&["Tracker", "DHT", "PeerExchange"]))
                .insert(
                    "parameters",
                    OwnedValue::dict()
                        .insert("max.peers", 30i64)
                        .insert("max.uploads", 4i64)
                        .insert("sr.max", 1500i64)
                        .insert("stats.download.completed.time", 1_700_000_900_000i64),
                ),
        );
    let item = entry()
        .insert("downloaded", 400i64)
        .insert("uploaded", 5000i64)
        .insert("secondsOnlySeeding", 90i64)
        .insert("maxul", 2048i64)
        .insert("maxdl", 0i64);
    let id = home.add(&torrent, item, dat);
    // In two tags, the second made first.
    let of = |name: &str| {
        OwnedValue::dict().insert("n", name).insert(
            "o",
            vec![OwnedValue::from(
                BASE32_NOPAD.encode(&hash_of(&torrent)).as_str(),
            )],
        )
    };
    home.write(
        "tag.config",
        &OwnedValue::dict().insert(
            "3",
            OwnedValue::dict()
                .insert(
                    "12",
                    of("hd").insert("c", OwnedValue::dict().insert("rl.up", 10240i64)),
                )
                .insert("5", of("old"))
                .insert("c", OwnedValue::dict()),
        ),
    );
    home.write(
        "categories.config",
        &OwnedValue::dict().insert(
            "categories",
            vec![
                OwnedValue::dict()
                    .insert("name", "movies")
                    .insert("maxdown", 2048i64),
            ],
        ),
    );

    let t = home.one();
    assert_eq!(t.id, id);
    assert!(t.complete() && !t.paused && t.sequential);
    assert_eq!(t.save_path.as_deref(), Some("/data/films"));
    assert_eq!(t.label.as_deref(), Some("movies"));
    assert_eq!(t.tags, ["old", "hd"]);
    assert_eq!(t.not_carried, Vec::<Text>::new());
    assert_eq!(t.queue, None);
    assert_eq!(
        (t.added_at, t.completed_at),
        (Some(1_700_000_000), Some(1_700_000_900))
    );
    assert_eq!(
        (t.total_downloaded, t.total_uploaded, t.seeding_secs),
        (400, 5000, 90)
    );
    assert_eq!((t.max_download_rate, t.max_upload_rate), (None, Some(2048)));
    // Four slots is what every torrent has.
    assert_eq!((t.max_connections, t.max_upload_slots), (Some(30), None));
    assert_eq!(t.seed_limits, Some(settings::at_ratio(1.5)));
    // The trackers as they are now, without its own way to say DHT.
    let now = vec![vec![
        "https://b.example/announce".to_owned(),
        "https://a.example/announce".to_owned(),
    ]];
    let kept = Torrent::from_bytes(&t.torrent).unwrap();
    assert_eq!(hex::encode(kept.info_hashes().get_v1().unwrap().0), id);
    assert_eq!(trackers(&kept), now);
    assert!(!t.torrent.windows(7).any(|w| w == b"azureus"));
    // `"` can't be in a name there; here it would be `_`.
    assert_eq!(
        t.renamed.get(&1).map(String::as_str),
        Some("film/sub/b'c.txt")
    );
    assert_eq!(
        home.load().label_options,
        [
            "tag hd: at most 10 KiB/s up together",
            "category movies: at most 2 KiB/s down together"
        ]
    );
}

/// The original is used while it is there, and what changed since is said apart.
#[test]
fn the_original_torrent_file_is_kept() {
    let mut home = Home::new();
    let torrent = metadata("film");
    let path = home.dir().join("film.torrent");
    std::fs::write(&path, torrent.to_bytes()).unwrap();
    let item = entry().insert("torrent", path.to_str().unwrap());
    home.add(&torrent, item.clone(), torrent.clone());
    let t = home.one();
    assert_eq!(t.torrent, torrent.to_bytes());
    assert_eq!((t.trackers, t.pieces), (None, None));

    let mut home = Home::new();
    let dat = torrent
        .clone()
        .insert("announce", "https://new.example/announce");
    home.add(&torrent, item.clone(), dat);
    assert_eq!(
        home.one().trackers,
        Some(vec![vec!["https://new.example/announce".to_owned()]])
    );

    // Another torrent's file is not used.
    std::fs::write(&path, b"de").unwrap();
    let mut home = Home::new();
    home.add(&torrent, item, torrent.clone());
    assert_eq!(home.one().torrent, torrent.to_bytes());
}

#[test]
fn what_is_stopped_there_comes_in_paused() {
    let paused = |item: OwnedValue| {
        let t = read_one(item, OwnedValue::dict(), &[0, 0, 0]);
        (t.paused, t.not_carried.len())
    };
    assert_eq!(paused(entry()), (false, 0));
    assert_eq!(paused(entry().insert("state", 0i64)), (false, 0));
    assert_eq!(paused(entry().insert("state", 70i64)), (true, 0));
    let failed = entry().insert("state", 70i64).insert("errorType", 2i64);
    assert_eq!(paused(failed), (true, 1));
    assert_eq!(paused(entry().insert("forceStart", 1i64)), (false, 1));
    // Only through I2P: here it would go over the open internet.
    let hidden = OwnedValue::dict().insert("networks", texts_of(&["I2P"]));
    let t = read_one(entry(), hidden, &[0, 0, 0]);
    assert!(t.paused);
    assert_eq!(t.not_carried, ["using only I2P, so it comes in paused"]);
}

#[test]
fn files_have_their_own_priorities() {
    let of = |item: OwnedValue| read_one(item, OwnedValue::dict(), &[1, 0, 0]).file_priorities;
    assert_eq!(of(entry()), None);
    let by_priority = OwnedValue::dict()
        .insert("0", "1")
        .insert("-1", "0")
        .insert("2", "2-900");
    assert_eq!(
        of(entry().insert("file_priorities_c", by_priority)),
        Some(vec![4, 0, 7])
    );
    let list = vec![OwnedValue::Int(-2), (-1i64).into(), 0i64.into()];
    assert_eq!(
        of(entry().insert("file_priorities", list)),
        Some(vec![1, 4, 0])
    );
    let normal = OwnedValue::dict().insert("-1", "0-2");
    assert_eq!(of(entry().insert("file_priorities_c", normal)), None);
}

#[test]
fn renamed_and_moved_files_are_followed() {
    let links = |links: &[&str]| OwnedValue::dict().insert("filelinks2", texts_of(links));
    let t = read_one(
        entry().insert("save_file", "Film (2020)"),
        links(&[
            "0\n/data/films/Film (2020)/a.bin\n/data/films/Film (2020)/new/a.mkv",
            "-1\n/data/films/Film (2020)/d.txt\n/data/films/e.txt",
            "1\n/data/films/Film (2020)/sub/b'c.txt\n",
        ]),
        &[1, 1, 1],
    );
    let names: Vec<&str> = (0..3).map(|i| t.renamed[&i].as_str()).collect();
    assert_eq!(
        names,
        ["Film (2020)/new/a.mkv", "Film (2020)/sub/b'c.txt", "e.txt"]
    );
    assert!(t.complete() && !t.paused);

    // One in another folder would look missing here.
    let apart = links(&["0\n/data/films/film/a.bin\n/other/a.bin"]);
    let t = read_one(entry(), apart.clone(), &[1, 1, 1]);
    assert!(t.paused && t.pieces.is_none());
    assert!(
        t.not_carried[0]
            .to_string()
            .starts_with("1 of its files is in a folder apart")
    );
    // It makes no difference for a skipped one.
    let skipped = entry().insert("file_priorities_c", OwnedValue::dict().insert("0", "0"));
    let t = read_one(skipped, apart, &[1, 1, 1]);
    assert_eq!((t.paused, t.pieces), (false, Some(vec![0, 1, 1])));
}

#[test]
fn a_single_file_is_where_its_link_says() {
    let mut home = Home::new();
    let torrent = one_file("a.iso");
    let links = texts_of(&["0\n/data/films/a.iso\n/data/isos/b.iso"]);
    let dat = torrent
        .clone()
        .insert("attributes", OwnedValue::dict().insert("filelinks2", links));
    home.add(&torrent, entry().insert("save_file", "a.iso"), dat);
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/data/isos"));
    assert_eq!(t.renamed[&0], "b.iso");
}

#[test]
fn unfinished_files_keep_their_ending() {
    let data = tempfile::tempdir().unwrap();
    let save = data.path().to_str().unwrap().to_owned();
    std::fs::create_dir(data.path().join("film")).unwrap();
    for name in ["a.bin", "d.txt.az!"] {
        std::fs::write(data.path().join("film").join(name), b"x").unwrap();
    }
    let sep = std::path::MAIN_SEPARATOR;
    let link = |i: usize, name: &str| {
        format!("{i}\n{save}{sep}film{sep}{name}\n{save}{sep}film{sep}{name}.az!")
    };
    let t = read_one(
        entry().insert("save_dir", save.as_str()),
        OwnedValue::dict()
            .insert("incompfilesuffix", ".az!")
            // The first has finished since this was saved.
            .insert(
                "filelinks2",
                texts_of(&[&link(0, "a.bin"), &link(2, "d.txt")]),
            ),
        &[1, 0, 0],
    );
    assert_eq!(t.unfinished_ending.as_deref(), Some(".az!"));
    assert_eq!(t.renamed.get(&0), None);
    assert_eq!(t.renamed[&2], "film/d.txt.az!");
}

/// Only files kept as they are can be used as they are.
#[test]
fn pieces_kept_in_another_order_are_not_used() {
    let of = |types: &[&str], skipped: &str, pieces: &[u8]| {
        let skipped = OwnedValue::dict().insert("0", skipped);
        let t = read_one(
            entry().insert("file_priorities_c", skipped),
            OwnedValue::dict().insert("storetypes", texts_of(types)),
            pieces,
        );
        (t.paused, t.pieces)
    };
    assert_eq!(
        of(&["L", "L", "C"], "2", &[1, 0, 1]),
        (false, Some(vec![1, 0, 0]))
    );
    assert_eq!(of(&["R", "L", "L"], "2", &[1, 0, 0]), (true, None));
    // Put in order when it finished.
    assert_eq!(
        of(&["R", "R", "R"], "9", &[1, 1, 1]),
        (false, Some(vec![1, 1, 1]))
    );
}

#[test]
fn where_it_goes_once_it_finishes() {
    let torrent = metadata("film");
    let moves = |attributes: OwnedValue, pieces: &[u8]| {
        let mut home = Home::new();
        home.settings(
            OwnedValue::dict()
                .insert("Move Completed When Done", 1i64)
                .insert("Completed Files Directory", "/data/done")
                .insert("Default save path", "/data"),
        );
        let dat = torrent
            .clone()
            .insert("attributes", attributes)
            .insert("resume", resume(pieces));
        home.add(&torrent, entry(), dat);
        home.one().move_completed
    };
    let none = OwnedValue::dict;
    assert_eq!(moves(none(), &[1, 0, 0]).as_deref(), Some("/data/done"));
    assert_eq!(moves(none(), &[1, 1, 1]), None);
    let own = none().insert("moc.dir", "/data/own");
    assert_eq!(moves(own, &[1, 0, 0]).as_deref(), Some("/data/own"));
    assert_eq!(moves(none().insert("flags", 4i64), &[1, 0, 0]), None);
}

#[test]
fn archived_downloads_and_magnet_links_come_too() {
    let home = Home::new();
    std::fs::create_dir(home.dir().join("dlarchive")).unwrap();
    let torrent = metadata("old");
    let hash = hash_of(&torrent);
    let id = hex::encode(&hash);
    home.write(
        &format!("dlarchive/{}.dat", id.to_uppercase()),
        &torrent.clone().insert("resume", resume(&[1, 1, 1])),
    );
    home.write(
        ARCHIVED,
        &OwnedValue::dict().insert(
            "stubs",
            vec![
                OwnedValue::dict()
                    .insert("hash", hash.clone())
                    .insert("name", "old")
                    .insert("cat", "attic")
                    .insert("gm", entry().insert("torrent_hash", hash)),
            ],
        ),
    );
    let magnet = |byte: u8, args: &str, state: i64| {
        OwnedValue::dict()
            .insert("hash", vec![byte; 20])
            .insert("args", args)
            .insert("added", 1_700_000_000_000i64)
            .insert("ss", state)
            .insert("tags", texts_of(&["new"]))
    };
    let links = [
        (0xAA, format!("xt=urn:btih:{}&dn=one", "aa".repeat(20)), 3),
        (0xBB, String::new(), 1),
    ];
    let mut active = OwnedValue::dict();
    for (byte, args, state) in &links {
        active = active.insert(
            BASE32_NOPAD.encode(&[*byte; 20]).into_bytes(),
            magnet(*byte, args, *state),
        );
    }
    home.settings(OwnedValue::dict().insert("MagnetPlugin.active.magnets", active));

    let s = home.load();
    assert_eq!(s.warnings, Vec::<Text>::new());
    let by_id = |id: &str| s.torrents.iter().find(|t| t.id == id).unwrap();
    let old = by_id(&id);
    assert!(old.paused && old.complete());
    assert_eq!(old.label.as_deref(), Some("attic"));
    assert_eq!(
        old.not_carried,
        ["that it is in the archive, so it comes in paused"]
    );
    let one = by_id(&"aa".repeat(20));
    assert!(one.paused && one.torrent.is_empty());
    assert_eq!(
        one.magnet,
        Some(format!("magnet:?xt=urn:btih:{}&dn=one", "aa".repeat(20)))
    );
    assert_eq!(
        (one.added_at, one.label.as_deref(), &one.tags[..]),
        (Some(1_700_000_000), None, &["new".to_owned()][..])
    );
    let two = by_id(&"bb".repeat(20));
    assert!(!two.paused);
    assert!(two.magnet.as_deref().unwrap().contains(&"bb".repeat(20)));

    let only = HashSet::from([id.clone()]);
    let some = load_some(home.kind, home.dir(), Which::These(&only)).unwrap();
    assert_eq!(some.torrents.len(), 1);
    // Its files are behind, so each may be running.
    let install = Biglybt::locate(&Places::default(), home.dir()).unwrap();
    let ids = [id.clone(), "aa".repeat(20), "cc".repeat(20)];
    assert_eq!(
        install.saved_states(&ids).unwrap(),
        [(id, false), ("aa".repeat(20), false)].into()
    );
}

#[test]
fn its_own_downloads_are_left_out() {
    let mut home = Home::new();
    let with_flags = |t: &OwnedValue, flags: i64| {
        t.clone()
            .insert("attributes", OwnedValue::dict().insert("flags", flags))
    };
    let update = metadata("update");
    home.add(&update, entry(), with_flags(&update, 0x10));
    // This one stands in for a magnet link.
    let link = metadata("metadata");
    let id = home.add(
        &link,
        entry().insert("persistent", 0i64),
        with_flags(&link, 0x210),
    );
    let s = home.load();
    assert_eq!(
        s.warnings,
        ["1 of BiglyBT's own downloads (updates, for example) is left out"]
    );
    let [t] = &s.torrents[..] else {
        panic!("{:?}", s.torrents)
    };
    let magnet = Magnet::parse(t.magnet.as_deref().unwrap()).unwrap();
    assert_eq!(magnet.info_hashes.get_v1().unwrap().to_hex(), id);
    assert_eq!(magnet.trackers, ["https://tracker.example/announce"]);
}

#[test]
fn a_file_cut_short_has_a_backup() {
    let mut home = Home::new();
    let torrent = metadata("film");
    home.add(&torrent, entry(), torrent.clone());
    let list = home.dir().join(DOWNLOADS);
    std::fs::rename(&list, home.dir().join("downloads.config.bak")).unwrap();
    assert_eq!(home.load().torrents.len(), 1);
    std::fs::write(&list, b"d9:downloadsl").unwrap();
    assert_eq!(home.load().torrents.len(), 1);
    std::fs::write(home.dir().join("downloads.config.bak"), b"d").unwrap();
    let e = load(home.kind, home.dir()).unwrap_err().to_string();
    assert!(e.contains("downloads.config:"), "{e}");
}

#[test]
fn one_that_cannot_be_read_is_named() {
    let mut home = Home::new();
    let torrent = metadata("film");
    let id = home.add(&torrent, entry(), torrent.clone());
    let dat = format!("active/{}.dat", id.to_uppercase());
    home.write(&dat, &metadata("other"));
    assert_eq!(
        home.load().warnings,
        ["film: its .torrent file is for another torrent"]
    );
    std::fs::remove_file(home.dir().join(dat)).unwrap();
    assert_eq!(
        home.load().warnings,
        ["film: its .torrent file isn't there"]
    );
}

#[test]
fn settings_are_read() {
    let home = Home::new();
    let read = |s: OwnedValue| {
        home.settings(s);
        home.load()
    };
    let s = read(OwnedValue::dict());
    assert_eq!(s.settings, default_settings());
    assert_eq!(s.label_options, Vec::<Text>::new());
    assert_eq!(s.settings.discovery, [true, true, true, false]);
    assert_eq!(s.settings.encryption, ClientEncryption::default());

    // Limits it set by the speed of the connection aren't ones that someone chose.
    let fast = OwnedValue::dict()
        .insert("Max.Peer.Connections.Total", 400i64)
        .insert("Max.Peer.Connections.Per.Torrent", 80i64)
        .insert("Max Uploads", 6i64);
    let s = read(fast.clone());
    assert_eq!(s.settings, default_settings());
    assert_eq!(s.label_options, Vec::<Text>::new());
    let s = read(fast.insert("Auto Adjust Transfer Defaults", 0i64));
    assert_eq!(s.settings.max_connections, Some(400));
    assert_eq!(s.label_options.len(), 2);

    let s = read(
        OwnedValue::dict()
            .insert("Default save path", "/data")
            .insert("Move Completed When Done", 1i64)
            .insert("Completed Files Directory", "/done")
            .insert("Max Download Speed KBs", 100i64)
            .insert("Auto Adjust Transfer Defaults", 0i64)
            .insert("Max.Peer.Connections.Total", 0i64)
            .insert("max downloads", 2i64)
            .insert("Stop Ratio", "2.5")
            .insert("network.transport.encrypted.require", 1i64)
            .insert("network.transport.encrypted.fallback.incoming", 1i64)
            .insert("Plugin.DHT.dht.enabled", 0i64)
            .insert("Enable.Proxy", 1i64)
            .insert("Enable.SOCKS", 1i64)
            .insert("Proxy.Host", "proxy.example")
            .insert("Proxy.Port", "1080")
            .insert("Proxy.Username", "<none>")
            .insert("Proxy.Password", "unused")
            .insert("Bind IP", "tun0"),
    );
    let n = &s.settings;
    assert_eq!(n.download_location.as_deref(), Some("/data"));
    assert_eq!(n.move_completed.as_deref(), Some("/done"));
    assert_eq!(n.max_download_rate, Some(102_400));
    assert_eq!(
        (n.max_connections, n.max_active_downloading),
        (None, Some(2))
    );
    assert_eq!(n.seed_limits, Some(settings::at_ratio(2.5)));
    assert_eq!(
        (
            n.encryption.in_policy,
            n.encryption.out_policy,
            n.encryption.level
        ),
        (1, 0, 1)
    );
    assert!(!n.discovery[0]);
    let p = n.proxy.as_ref().unwrap();
    assert_eq!((p.kind, p.port), (ClientProxyKind::Socks5, 1080));
    assert_eq!((p.username.as_str(), p.password.as_str()), ("", ""));
    assert!(p.proxy_tracker_connections && !p.proxy_peer_connections);
    assert_eq!(s.label_options, ["using only the address tun0"]);
}

#[test]
fn each_program_has_its_own_folder() {
    let home = Home::new();
    let dir = home.dir();
    for inside in [dir.to_path_buf(), dir.join("active")] {
        let found = Install::locate(ClientKind::Biglybt, &Files::here(), &inside).unwrap();
        assert_eq!(found.dir, dir);
        assert_eq!(
            Install::locate(ClientKind::Vuze, &Files::here(), &inside),
            None
        );
    }
    // From a machine where nothing was changed, the list could be either's.
    std::fs::remove_file(dir.join("biglybt.config")).unwrap();
    assert!(Install::locate(ClientKind::Vuze, &Files::here(), dir).is_some());
    home.write("azureus.config", &OwnedValue::dict());
    assert_eq!(
        Install::locate(ClientKind::Biglybt, &Files::here(), dir),
        None
    );
    assert!(load(ClientKind::Vuze, dir).is_ok());

    let e = load(ClientKind::Biglybt, &dir.join("nowhere")).unwrap_err();
    assert!(e.to_string().contains("isn't a BiglyBT folder"), "{e}");
}

#[test]
fn where_its_plugin_listens() {
    let home = Home::new();
    let listens = |s: OwnedValue| {
        home.settings(s);
        let install = Install::locate(home.kind, &Files::here(), home.dir()).unwrap();
        install.listens(&Settings::read(&install).unwrap())
    };
    let at = |secure: bool, host: &str, port: u16| Listens::Tcp {
        secure,
        host: host.to_owned(),
        port,
        path: "/transmission/".to_owned(),
    };
    let none = OwnedValue::dict;
    assert!(matches!(listens(none()), Err(AskError::NotInstalled)));
    std::fs::create_dir_all(home.dir().join("plugins/xmwebui")).unwrap();
    assert_eq!(listens(none()).unwrap(), at(false, "127.0.0.1", 9091));
    let set = none()
        .insert("Plugin.xmwebui.Port", 90i64)
        .insert("Plugin.xmwebui.Protocol", "https")
        .insert("Plugin.xmwebui.Bind IP", "192.0.2.7");
    assert_eq!(listens(set).unwrap(), at(true, "192.0.2.7", 90));
    for off in ["Plugin.xmwebui.Enable", "PluginInfo.xmwebui.enabled"] {
        assert!(matches!(
            listens(none().insert(off, 0i64)),
            Err(AskError::Off)
        ));
    }
}

/// From a fake machine: one runs with its usual folder, and one with another.
#[cfg(target_os = "linux")]
#[test]
fn it_is_found_by_its_process() {
    let root = tempfile::tempdir().unwrap();
    let path = |p: &str| root.path().join(p);
    for dir in ["home/a/.biglybt", "home/b/.biglybt", "srv/big"] {
        std::fs::create_dir_all(path(dir)).unwrap();
        std::fs::write(path(dir).join("biglybt.config"), b"de").unwrap();
    }
    std::fs::create_dir_all(path("proc/7")).unwrap();
    let cmdline = format!(
        "java\0-Xmx1g\0-cp\0/opt/biglybt/BiglyBT.jar:x.jar\0-Dazureus.config.path={}\0\
         com.biglybt.ui.Main\0--ui=console\0",
        path("srv/big").display()
    );
    std::fs::write(path("proc/7/cmdline"), cmdline).unwrap();
    let places = Places {
        proc: Some(path("proc")),
        home_parents: vec![path("home")],
        ..Places::default()
    };
    let got: Vec<_> = discover::discover(ClientKind::Biglybt, &places)
        .into_iter()
        .map(|f| (f.config_dir, f.running, f.torrents))
        .collect();
    assert_eq!(
        got,
        [
            (path("srv/big"), true, Some(0)),
            (path("home/a/.biglybt"), false, Some(0)),
            (path("home/b/.biglybt"), false, Some(0)),
        ]
    );
    assert!(discover::discover(ClientKind::Vuze, &places).is_empty());
    let running = |dir: &str| {
        let install = Biglybt::locate(&Places::default(), &path(dir)).unwrap();
        Biglybt::running(&places, Some(&install), &install.0.dir)
    };
    assert!(matches!(running("srv/big"), Running::Yes(_)));
    assert!(matches!(running("home/a/.biglybt"), Running::No));
}

/// Java looks up the account's home directory, whatever `HOME` is.
#[cfg(target_os = "linux")]
#[test]
fn its_home_is_its_accounts() {
    let run = Invocation {
        home: Some("/elsewhere".into()),
        account_home: Some("/home/me".into()),
        ..Invocation::default()
    };
    let uses = |run: &Invocation| discover::uses(ClientKind::Biglybt, run);
    assert_eq!(uses(&run), Uses::Likely("/home/me/.biglybt".into()));
    let told = Invocation {
        args: vec!["-Duser.home=/srv/me".to_owned()],
        ..run
    };
    assert_eq!(uses(&told), Uses::Likely("/srv/me/.biglybt".into()));
}

/// Its lock says that it runs, where its process can't be seen.
#[test]
fn a_held_lock_says_it_runs() {
    let home = Home::new();
    let install = Biglybt::locate(&Places::default(), home.dir()).unwrap();
    let lock = home.dir().join(".azlock");
    std::fs::write(&lock, b"").unwrap();
    let running = || Biglybt::running(&Places::default(), Some(&install), home.dir());
    assert!(matches!(running(), Running::No));
    #[cfg(windows)]
    {
        let f = std::fs::File::open(&lock).unwrap();
        f.lock().unwrap();
        assert!(matches!(running(), Running::Maybe));
    }
}
