use super::*;
#[cfg(target_os = "linux")]
use crate::system::Running;
use crate::system::{Invocation, Places};
use crate::{ClientEncryption, ClientProxyKind};
use apitorrent_text::Text;

/// Three pieces: `a.bin` is the first two, and `b.txt` the last.
fn metadata(name: &str) -> OwnedValue {
    let file = |length: i64, path: &str| {
        OwnedValue::dict()
            .insert("length", length)
            .insert("path", vec![OwnedValue::from(path)])
    };
    OwnedValue::dict()
        .insert("announce", "https://one.example/announce")
        .insert(
            "info",
            OwnedValue::dict()
                .insert("files", vec![file(32768, "a.bin"), file(100, "b.txt")])
                .insert("name", name)
                .insert("piece length", 16384i64)
                .insert("pieces", vec![7u8; 60]),
        )
}

fn single(name: &str) -> OwnedValue {
    OwnedValue::dict().insert(
        "info",
        OwnedValue::dict()
            .insert("length", 100i64)
            .insert("name", name)
            .insert("piece length", 16384i64)
            .insert("pieces", vec![7u8; 20]),
    )
}

/// The state of a running, finished torrent.
fn state() -> OwnedValue {
    OwnedValue::dict()
        .insert("state", 1i64)
        .insert("state_changed", 1_700_000_500i64)
        .insert("directory", "/data/film")
        .insert("total_uploaded", 5000i64)
        .insert("total_downloaded", 400i64)
        .insert("timestamp.started", 1_700_000_000i64)
        .insert("timestamp.finished", 1_700_000_100i64)
        .insert("priority", 2i64)
        .insert("views", Vec::<OwnedValue>::new())
}

fn file(priority: i64, mtime: i64) -> OwnedValue {
    OwnedValue::dict()
        .insert("priority", priority)
        .insert("mtime", mtime)
}

fn resume(bitfield: impl Into<OwnedValue>) -> OwnedValue {
    OwnedValue::dict().insert("bitfield", bitfield).insert(
        "files",
        vec![file(1, 1_600_000_000), file(1, 1_600_000_000)],
    )
}

/// A home directory with an installation in it.
struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new(config: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("session")).unwrap();
        std::fs::write(
            root.path().join(".rtorrent.rc"),
            format!("session.path.set = ~/session\n{config}\n"),
        )
        .unwrap();
        Self { root }
    }

    fn session(&self) -> PathBuf {
        self.root.path().join("session")
    }

    /// Add a torrent as current versions keep it; returns its id.
    #[allow(clippy::needless_pass_by_value, reason = "each call builds its own")]
    fn add(&self, metadata: OwnedValue, state: OwnedValue, resume: OwnedValue) -> String {
        let bytes = metadata.to_bytes();
        let id = Torrent::from_bytes(&bytes)
            .unwrap()
            .info_hashes()
            .get_v1()
            .unwrap()
            .to_hex();
        let name = format!("{}.torrent", id.to_uppercase());
        let dir = self.session();
        std::fs::write(dir.join(&name), bytes).unwrap();
        std::fs::write(dir.join(format!("{name}.rtorrent")), state.to_bytes()).unwrap();
        std::fs::write(
            dir.join(format!("{name}.libtorrent_resume")),
            resume.to_bytes(),
        )
        .unwrap();
        id
    }

    fn load(&self) -> ClientState {
        let dir = self.root.path().to_path_buf();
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
    let home = Home::new("");
    let id = home.add(
        metadata("film"),
        state()
            .insert("custom1", "Movies%20%26%20more,hd")
            .insert("custom2", "VRS24mrkerfrom%20a%20friend")
            .insert(
                "custom",
                OwnedValue::dict()
                    .insert("addtime", "1600000000")
                    .insert("seedingtime", "1600000100"),
            )
            .insert("priority", 3i64)
            .insert("throttle_name", "thr_0")
            .insert("views", vec![OwnedValue::from("rat_0")]),
        OwnedValue::dict()
            .insert("bitfield", 3i64)
            .insert("files", vec![file(2, 1_600_000_000), file(0, -2)])
            .insert(
                "trackers",
                OwnedValue::dict()
                    .insert("dht://", OwnedValue::dict().insert("enabled", 0i64))
                    .insert(
                        "https://one.example/announce",
                        OwnedValue::dict().insert("enabled", 1i64),
                    ),
            ),
    );
    let t = home.one();
    assert_eq!(t.id, id);
    assert_eq!(t.torrent, metadata("film").to_bytes());
    assert!(!t.paused);
    assert_eq!(t.save_path.as_deref(), Some("/data"));
    assert_eq!(t.renamed, HashMap::new());
    assert_eq!(t.label.as_deref(), Some("Movies & more"));
    assert_eq!(t.tags, ["hd"], "its other labels");
    assert_eq!(t.file_priorities, Some(vec![7, 0]));
    // The second file isn't there.
    assert_eq!(t.pieces, Some(vec![1, 1, 0]));
    assert_eq!(t.trackers, None);
    assert_eq!(t.added_at, Some(1_600_000_000));
    assert_eq!(t.completed_at, Some(1_600_000_100));
    assert_eq!((t.total_downloaded, t.total_uploaded), (400, 5000));
    assert_eq!(t.seed_limits, None);
    assert_eq!(
        t.not_carried,
        [
            "the comment from a friend",
            "high priority",
            "the throttle group thr_0",
            "ruTorrent's ratio group 1",
        ]
    );
}

/// Versions before 0.9 or so keep everything in the `.torrent`.
#[test]
fn an_older_torrent_reads_the_same() {
    let home = Home::new("");
    let id = home.add(metadata("film"), state(), resume(3i64));
    let dir = home.session();
    let name = format!("{}.torrent", id.to_uppercase());
    for ending in [".rtorrent", ".libtorrent_resume"] {
        std::fs::remove_file(dir.join(format!("{name}{ending}"))).unwrap();
    }
    let t = home.one();
    assert!(t.paused);
    assert!(t.not_carried[0].to_string().starts_with("its state"));

    let whole = metadata("film")
        .insert("rtorrent", state().insert("state", 0i64))
        .insert("libtorrent_resume", resume(3i64));
    std::fs::write(dir.join(&name), whole.to_bytes()).unwrap();
    let t = home.one();
    assert_eq!(t.id, id);
    // Without what rTorrent put in it.
    assert_eq!(t.torrent, metadata("film").to_bytes());
    assert!(t.paused && t.complete());
    assert_eq!(t.added_at, Some(1_700_000_000));
    assert_eq!(t.completed_at, Some(1_700_000_100));
    // From when it finished until it was stopped.
    assert_eq!(t.seeding_secs, 400);
    assert_eq!(t.not_carried, Vec::<Text>::new());
}

/// Its files were there already: it finished when they were checked, and was never started.
#[test]
fn one_never_started_was_added_by_the_time_it_finished() {
    let home = Home::new("");
    home.add(
        metadata("film"),
        state()
            .insert("state", 0i64)
            .insert("timestamp.started", 0i64),
        resume(3i64),
    );
    let t = home.one();
    assert_eq!(t.completed_at, Some(1_700_000_100));
    assert_eq!(t.added_at, Some(1_700_000_100));
}

/// It names the folder with the files, which needn't be called what the torrent is.
#[test]
fn a_renamed_folder_is_found() {
    let home = Home::new("");
    home.add(
        metadata("film"),
        state().insert("directory", "/data/My Film/"),
        resume(3i64),
    );
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/data"));
    assert_eq!(
        t.renamed,
        HashMap::from([
            (0, "My Film/a.bin".to_owned()),
            (1, "My Film/b.txt".to_owned())
        ])
    );

    let home = Home::new("");
    home.add(
        single("film.mkv"),
        state().insert("directory", "/data"),
        OwnedValue::dict()
            .insert("bitfield", 1i64)
            .insert("files", vec![file(1, 1_600_000_000)]),
    );
    let t = home.one();
    assert_eq!(t.save_path.as_deref(), Some("/data"));
    assert_eq!(t.renamed, HashMap::new());
    assert!(t.complete());
}

/// What rTorrent would check again is checked here too.
#[test]
fn pieces_it_is_unsure_of_are_checked() {
    let home = Home::new("");
    let pieces = |resume: OwnedValue| {
        home.add(metadata("film"), state(), resume);
        home.one().pieces
    };
    let with = |bitfield: OwnedValue, a: i64, b: i64| {
        OwnedValue::dict()
            .insert("bitfield", bitfield)
            .insert("files", vec![file(1, a), file(1, b)])
    };
    let some = || OwnedValue::from(vec![0b1010_0000u8]);
    assert_eq!(pieces(resume(0i64)), Some(vec![0, 0, 0]));
    assert_eq!(pieces(resume(some())), Some(vec![1, 0, 1]));
    // Downloading when it was saved.
    assert_eq!(pieces(with(some(), -4, -4)), Some(vec![1, 0, 1]));
    let uncertain =
        |piece: u8| with(some(), -4, -4).insert("uncertain_pieces", vec![0u8, 0, 0, piece]);
    assert_eq!(pieces(uncertain(1)), Some(vec![1, 0, 1]));
    assert_eq!(pieces(uncertain(2)), None);
    // Files that weren't there, and one from a version that didn't say.
    assert_eq!(pieces(with(some(), -1, 5)), Some(vec![0, 0, 1]));
    assert_eq!(pieces(with(some(), -3, 5)), None);
    // A count that can't be, and none at all.
    assert_eq!(pieces(resume(2i64)), None);
    assert_eq!(pieces(OwnedValue::dict()), None);
}

#[test]
fn a_file_that_changed_since_is_checked() {
    let home = Home::new("");
    let dir = home.root.path().join("film");
    std::fs::create_dir(&dir).unwrap();
    for name in ["a.bin", "b.txt"] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    let at = |name: &str| modified(&Files::here(), &dir.join(name)).unwrap();
    let add = |b: i64| {
        home.add(
            metadata("film"),
            state().insert("directory", dir.to_str().unwrap()),
            OwnedValue::dict()
                .insert("bitfield", 3i64)
                .insert("files", vec![file(1, at("a.bin")), file(1, b)]),
        );
        home.one().pieces
    };
    assert_eq!(add(at("b.txt")), Some(vec![1, 1, 1]));
    assert_eq!(add(at("b.txt") - 60), None);
}

#[test]
fn trackers_as_they_are_there() {
    let home = Home::new("");
    let set = |enabled: i64, extra: i64, group: i64| {
        OwnedValue::dict()
            .insert("enabled", enabled)
            .insert("extra_tracker", extra)
            .insert("group", group)
    };
    home.add(
        metadata("film"),
        state(),
        resume(3i64).insert(
            "trackers",
            OwnedValue::dict()
                .insert("https://one.example/announce", set(0, 0, 0))
                .insert("https://two.example/announce", set(1, 1, 1))
                .insert("https://three.example/announce", set(0, 1, 1)),
        ),
    );
    let t = home.one();
    assert_eq!(
        t.trackers,
        Some(vec![vec!["https://two.example/announce".to_owned()]])
    );
    assert_eq!(t.not_carried, ["1 tracker turned off there"]);
}

#[test]
fn a_magnet_link_still_without_metadata() {
    let home = Home::new("");
    let id = "ab".repeat(20);
    let meta = OwnedValue::dict()
        .insert(
            "announce-list",
            vec![OwnedValue::from(vec![OwnedValue::from(
                "https://one.example/announce",
            )])],
        )
        .insert(
            "info",
            OwnedValue::dict()
                .insert("meta_download", 1i64)
                .insert("name", format!("{}.meta", id.to_uppercase()))
                .insert("pieces", vec![0xabu8; 20]),
        );
    let file = home
        .session()
        .join(format!("{}.torrent", id.to_uppercase()));
    std::fs::write(&file, meta.to_bytes()).unwrap();
    std::fs::write(file.with_extension("torrent.rtorrent"), state().to_bytes()).unwrap();
    let t = home.one();
    assert_eq!(t.id, id);
    assert!(!t.paused);
    let m = Magnet::parse(t.magnet.as_deref().unwrap()).unwrap();
    assert_eq!(m.info_hashes.get_v1().unwrap().to_hex(), id);
    assert_eq!(m.trackers, ["https://one.example/announce"]);
    assert_eq!(t.save_path, None);
}

#[test]
fn several_labels() {
    assert_eq!(labels("a%2Cb"), ["a,b"]);
    assert_eq!(labels("tv,hd%20rip, "), ["tv", "hd rip"]);
    assert_eq!(labels(""), Vec::<String>::new());
}

/// One bad file costs only its own torrent.
#[test]
fn what_cannot_be_read_is_said() {
    let home = Home::new("");
    let good = home.add(metadata("good"), state(), resume(3i64));
    let other = "AB".repeat(20);
    std::fs::write(
        home.session().join(format!("{other}.torrent")),
        metadata("x").to_bytes(),
    )
    .unwrap();
    let s = home.load();
    let ids: Vec<_> = s.torrents.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, [good.as_str()]);
    assert_eq!(
        s.warnings,
        [format!(
            "{other}.torrent: it isn't the torrent it is named for"
        )]
    );
    let e = load(&home.root.path().join("nowhere")).unwrap_err();
    assert!(e.to_string().contains("isn't an rTorrent folder"));

    // Without its configuration.
    std::fs::remove_file(home.root.path().join(".rtorrent.rc")).unwrap();
    let s = load(&home.session()).unwrap();
    assert_eq!(s.torrents.len(), 1);
    assert!(
        s.warnings[0]
            .to_string()
            .contains("rtorrent.rc wasn't found")
    );
}

#[test]
fn its_defaults() {
    let s = default_settings();
    assert_eq!((s.max_download_rate, s.max_upload_rate), (None, None));
    assert_eq!(s.seed_limits, None);
    assert_eq!(s.encryption, ClientEncryption::default());
    assert!(!s.discovery[0]);
    assert!(s.proxy.is_none());
    assert_eq!(Config::default().notes(), Vec::<Text>::new());
}

/// As its own template writes it, and as it was before 0.9.
#[test]
fn its_settings_in_either_spelling() {
    let now = r#"
        # A comment, \
        method.insert = cfg.basedir, private|const|string, (cat,"/srv/rt/")
        method.insert = cfg.download, private|const|string, (cat,(cfg.basedir),"download/")
        directory.default.set = (cat, (cfg.download))
        throttle.global_down.max_rate.set_kb = 2k
        throttle.global_up.max_rate.set_kb = 100
        throttle.max_peers.normal.set = 60
        protocol.encryption.set = handshake_require, stream_prefer
        dht.mode.set = auto
        group.seeding.ratio.enable =
        group.seeding.ratio.min.set = 150
        group.seeding.ratio.upload.set = 50M
        schedule = watch_start, 10, 10, ((load.start_verbose, (cat, (cfg.basedir), "*.torrent")))
        method.set_key = event.download.finished, move, "execute=mv,\
            $d.base_path="
        network.http.proxy_address.set = "proxy.example:3128"
    "#;
    let before = "
        directory = /srv/rt/download/
        download_rate = 2k
        upload_rate = 100
        max_peers = 60
        encryption = allow_incoming,try_outgoing,require
        dht = auto
        ratio.enable=
        ratio.min.set=150
        ratio.upload.set=50M
        schedule = watch_directory,5,5,load_start=./watch/*.torrent
        method.set_key = event.download.finished,move,\"execute=mv\"
        http_proxy = proxy.example:3128
    ";
    for text in [now, before] {
        let home = Home::new(text);
        let s = home.load();
        assert_eq!(s.warnings, Vec::<Text>::new());
        let n = &s.settings;
        assert_eq!(
            n.download_location.as_deref().map(Path::new),
            Some(Path::new("/srv/rt/download"))
        );
        assert_eq!(n.max_download_rate, Some(2 << 20));
        assert_eq!(n.max_upload_rate, Some(100 << 10));
        assert_eq!(n.seed_limits.as_ref().unwrap().ratio, 1.5);
        assert_eq!((n.encryption.in_policy, n.encryption.level), (0, 2));
        assert!(n.discovery[0]);
        let p = n.proxy.as_ref().unwrap();
        assert_eq!(p.kind, ClientProxyKind::Http);
        assert_eq!((p.hostname.as_str(), p.port), ("proxy.example", 3128));
        assert_eq!(
            s.label_options,
            [
                "folders it watches for .torrent files",
                "what it runs when a torrent finishes",
                "uploading at least 50 MiB before its ratio counts",
                "at most 60 peers for each unfinished torrent",
            ]
        );
    }
}

/// One whose rule is told to leave it alone has no limit.
#[test]
fn a_torrent_can_be_left_out_of_the_ratio_rule() {
    let home = Home::new("ratio.enable =");
    let follows = home.add(metadata("a"), state(), resume(3i64));
    home.add(
        metadata("b"),
        state().insert("ignore_commands", 1i64),
        resume(3i64),
    );
    for t in home.load().torrents {
        let ratio = t.seed_limits.map(|l| l.ratio);
        assert_eq!(ratio, (t.id == follows).then_some(2.0));
    }
}

#[test]
fn where_it_listens() {
    let at = |text: &str| {
        let home = Home::new(text);
        let c = Config::read(&Files::here(), &home.root.path().join(".rtorrent.rc")).unwrap();
        rpc::listens(&Files::here(), &c, None).map(|l| l.to_string())
    };
    assert_eq!(at(""), None);
    assert_eq!(
        at("network.scgi.open_port = 0.0.0.0:5001").as_deref(),
        Some("127.0.0.1:5001")
    );
    assert_eq!(at("scgi_port = :5001").as_deref(), Some("127.0.0.1:5001"));
    for socket in [
        "scgi_local = /run/rt.sock",
        "network.scgi.open_local = (cat,\"/run/\",rt.sock)",
        "network.scgi.open_local = \"/run/rt.sock\"",
        "method.insert = cfg.run, string, /run\nscgi_local = $cat=$cfg.run=,/rt.sock",
        "method.insert = cfg.run, string, /run\nscgi_local = \"$cat=$cfg.run=,/rt.sock\"",
    ] {
        assert_eq!(at(socket).as_deref(), Some("/run/rt.sock"), "{socket}");
    }
    // What only running it would tell is left unknown.
    assert_eq!(at("scgi_local = (cat,/run/,(system.pid))"), None);
}

/// Nothing in a configuration makes reading it go wrong or on for ever.
#[test]
fn a_strange_configuration_is_read() {
    let home = Home::new(
        "import = ~/.rtorrent.rc\n((((\n= x\na = (b,(c\nd = {e,{f\ng = \"h\ni = \"\\\n\
         j = ),},\nk = $\nl = $cat=$\nm = é\\",
    );
    assert_eq!(home.load().warnings, Vec::<Text>::new());
}

#[test]
fn it_is_found_from_its_session_or_its_home() {
    let home = Home::new("");
    home.add(metadata("film"), state(), resume(3i64));
    let config = home.root.path().join(".rtorrent.rc");
    for dir in [home.root.path().to_path_buf(), home.session()] {
        let i = Install::locate(&discover::places(), &dir).unwrap();
        assert_eq!(i.session, home.session());
        assert_eq!(i.config.as_ref(), Some(&config));
    }
    assert_eq!(
        Install::locate(&discover::places(), &home.root.path().join("other")),
        None
    );
}

/// A session directory on another disk, say, has nothing near it.
#[test]
fn its_configuration_is_found_in_a_home() {
    let root = tempfile::tempdir().unwrap();
    let path = |p: &str| root.path().join(p);
    let session = path("disk/1/2/3/4/session");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("rtorrent.lock"), "").unwrap();
    for user in ["a", "b"] {
        std::fs::create_dir_all(path(&format!("home/{user}"))).unwrap();
    }
    std::fs::write(path("home/a/.rtorrent.rc"), "session = ~/elsewhere\n").unwrap();
    let config = path("home/b/.rtorrent.rc");
    std::fs::write(&config, format!("session = {}\n", session.display())).unwrap();
    let found = |places: &Places| Install::locate(places, &session).unwrap().config;
    assert_eq!(found(&Places::default()), None);
    let in_homes = Places {
        home_parents: vec![path("home")],
        ..Places::default()
    };
    assert_eq!(found(&in_homes), Some(config.clone()));
    let in_one = Places {
        candidates: vec![path("home/b")],
        ..Places::default()
    };
    assert_eq!(found(&in_one), Some(config));
}

#[cfg(target_os = "linux")]
#[test]
fn finds_the_one_that_runs() {
    let root = tempfile::tempdir().unwrap();
    let path = |p: &str| root.path().join(p);
    for (user, rc) in [
        ("a", ".rtorrent.rc"),
        ("b", ".config/rtorrent/rtorrent.rc"),
        ("c", "rtorrent/.rtorrent.rc"),
    ] {
        let home = path(&format!("home/{user}"));
        std::fs::create_dir_all(home.join("rt/.session")).unwrap();
        std::fs::create_dir_all(home.join(rc).parent().unwrap()).unwrap();
        std::fs::write(
            home.join(rc),
            format!(
                "session = {}/rt/.session/\nscgi_port = 127.0.0.1:5001\n",
                home.display()
            ),
        )
        .unwrap();
    }
    let proc = path("proc/77");
    std::fs::create_dir_all(&proc).unwrap();
    std::fs::write(proc.join("cmdline"), "rtorrent\0").unwrap();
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
    let found = || {
        discover::discover(&places)
            .iter()
            .map(|f| (f.name.clone(), f.running, f.control_port, f.torrents))
            .collect::<Vec<_>>()
    };
    let is = |name: &str, running| (name.to_owned(), running, Some(5001), Some(0));
    assert_eq!(found(), [is("b", true), is("a", false), is("c", false)]);
    let running = |user: &str| {
        Install::locate(
            &discover::places(),
            &path(&format!("home/{user}/rt/.session")),
        )
        .or_else(|| Install::locate(&discover::places(), &path(&format!("home/{user}"))))
        .unwrap()
        .is_running(&places)
    };
    assert!(matches!(running("b"), Running::Yes(_)));
    assert!(matches!(running("a"), Running::No));

    // Its lock names the process, here or in a container.
    let lock = path("home/a/rt/.session/rtorrent.lock");
    let host = discover::host_name().unwrap();
    for (text, runs) in [
        (format!("{host}:+77\n"), true),
        (format!("{host}:+78\n"), false),
        ("elsewhere:+78\n".to_owned(), true),
        (String::new(), true),
    ] {
        std::fs::write(&lock, &text).unwrap();
        assert_eq!(!matches!(running("a"), Running::No), runs, "{text}");
    }
    assert_eq!(found(), [is("a", true), is("b", true), is("c", false)]);
}

/// The command line decides over the file.
#[test]
fn a_process_says_where_its_session_is() {
    let home = Home::new("");
    let session = |args: &[&str]| {
        Config::of(
            &Files::here(),
            &Invocation {
                args: args.iter().map(|&a| a.to_owned()).collect(),
                env: Some(HashMap::new()),
                home: Some(home.root.path().to_path_buf()),
                cwd: Some(PathBuf::from("/work")),
                ..Invocation::default()
            },
        )
        .and_then(|c| c.session())
    };
    let is = |p: &str| Some(home.root.path().join(p));
    assert_eq!(session(&[]), is("session"));
    assert_eq!(session(&["-n"]), None);
    assert_eq!(session(&["-s", "~/other"]), is("other"));
    assert_eq!(
        session(&["-n", "-o", "import=~/.rtorrent.rc"]),
        is("session")
    );
    assert_eq!(
        session(&["-o", "upload_rate=5,session=~/third"]),
        is("third")
    );
    assert_eq!(session(&["-O", "session.path.set=~/fourth"]), is("fourth"));
    #[cfg(unix)]
    assert_eq!(
        session(&["-s", "./here"]),
        Some(PathBuf::from("/work/here"))
    );
}
