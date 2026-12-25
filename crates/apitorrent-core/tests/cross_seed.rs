//! Cross-seeding through the core, with indexers that aren't real: what is searched for and
//! how often, what is added, and that no file that was there is ever changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_core::cross_seed::{Pace, TAG};
use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_plugin_api::{AppError, BoxFuture, SearchFetch, SearchHit, TorrentSearch};
use apitorrent_types::cross_seed::{
    CrossSeedObstacle, CrossSeedPhase, CrossSeedState, IncompleteMatches,
};
use apitorrent_types::files::{FileOrder, MoveCompleted, SkipFiles, TopFolder, UnfinishedFiles};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::search::{SearchSource, SearchSources};
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceId};
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentState};
use base64::Engine as _;

const NAME: &str = "Show.Name.S01E05.1080p.WEB-GRP";

fn config(root: &Path) -> CoreConfig {
    CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    }
}

fn k(id: &str) -> Key {
    Key::new(DEFAULT_SPACE, id)
}

fn data(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed * 2 + 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

/// A torrent of `files` in a folder, as `source`'s indexer has it.
fn torrent(name: &str, source: &str, piece: u64, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut b = TorrentBuilder::new(name, Version::V1)
        .piece_length(piece)
        .source(source)
        .private(true)
        .tracker_tier(vec![format!("http://127.0.0.1:9/{source}/passkey")]);
    for (path, bytes) in files {
        b = b.file(FileSource::from_bytes(&[*path], bytes.clone()));
    }
    b.build().unwrap()
}

fn id_of(bytes: &[u8]) -> String {
    let t = Torrent::from_bytes(bytes).unwrap();
    t.info.info_hashes().id_string()
}

/// What an indexer lists: a title, a size, and a file.
type Listed = (String, u64, Vec<u8>);

/// Indexers by name; one without a list is broken.
#[derive(Default)]
struct Indexers {
    lists: Mutex<HashMap<String, Option<Vec<Listed>>>>,
    asked: Mutex<Vec<(String, String)>>,
    fetched: Mutex<Vec<String>>,
}

impl Indexers {
    fn new(lists: Vec<(&str, Option<Vec<Listed>>)>) -> Arc<Self> {
        let lists = lists.into_iter().map(|(n, l)| (n.to_owned(), l)).collect();
        Arc::new(Self {
            lists: Mutex::new(lists),
            ..Self::default()
        })
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    fn fetched(&self) -> usize {
        self.fetched.lock().unwrap().len()
    }
}

impl TorrentSearch for Indexers {
    fn sources(&self, _: SpaceId) -> BoxFuture<SearchSources> {
        let mut names: Vec<String> = self.lists.lock().unwrap().keys().cloned().collect();
        names.sort();
        let sources = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| SearchSource {
                plugin: "fake".into(),
                id: i.to_string(),
                name,
            })
            .collect();
        Box::pin(async {
            SearchSources {
                sources,
                problems: Vec::new(),
            }
        })
    }

    fn search(
        &self,
        _: SpaceId,
        source: SearchSource,
        query: String,
    ) -> BoxFuture<Result<Vec<SearchHit>, AppError>> {
        let mut asked = self.asked.lock().unwrap();
        asked.push((source.name.clone(), query));
        let list = self.lists.lock().unwrap()[&source.name].clone();
        Box::pin(async move {
            let list = list.ok_or_else(|| AppError::raw("search_failed", "it is broken"))?;
            #[allow(clippy::cast_precision_loss)]
            let hit = |(i, (title, size, _)): (usize, Listed)| SearchHit {
                title,
                size: Some(size as f64),
                torrent: Some(format!("https://{}.example/{i}?key=secret", source.name)),
                details: Some(format!("https://{}.example/page/{i}", source.name)),
                ..SearchHit::default()
            };
            Ok(list.into_iter().enumerate().map(hit).collect())
        })
    }

    fn fetch(
        &self,
        _: SpaceId,
        _: String,
        url: String,
        _: usize,
    ) -> BoxFuture<Result<SearchFetch, AppError>> {
        let (host, rest) = url["https://".len()..].split_once(".example/").unwrap();
        let i: usize = rest.split('?').next().unwrap().parse().unwrap();
        let file = self.lists.lock().unwrap()[host].as_ref().unwrap()[i]
            .2
            .clone();
        self.fetched.lock().unwrap().push(url);
        Box::pin(async move { Ok(SearchFetch::Body(file)) })
    }
}

fn listed(name: &str, file: &[u8]) -> Listed {
    let size = Torrent::from_bytes(file)
        .unwrap()
        .info
        .files
        .iter()
        .map(|f| f.length)
        .sum();
    (name.to_owned(), size, file.to_vec())
}

async fn start(root: &Path, indexers: &Arc<Indexers>) -> Core {
    let core = Core::start(config(root)).await.unwrap();
    core.set_torrent_search(indexers.clone());
    core.set_cross_seed_pace(Pace {
        pause: Some(Duration::from_millis(50)),
        fetches: Duration::from_millis(1),
        idle: Duration::from_millis(50),
    });
    core
}

async fn set(core: &Core, change: impl FnOnce(&mut apitorrent_types::Settings)) {
    let mut s = core.settings();
    change(&mut s);
    core.set_settings(s).await.unwrap();
}

async fn until<T>(what: &str, mut look: impl AsyncFnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = look().await {
            return found;
        }
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Add a torrent whose files are in the download folder already, and wait until it seeds.
async fn seeding(core: &Core, bytes: &[u8]) -> String {
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            }),
        )
        .await
        .unwrap();
    until("the original seeds", async || {
        let s = core.store().get(&k(&id))?;
        (s.state == TorrentState::Seeding && s.completed_at.is_some()).then_some(())
    })
    .await;
    id
}

async fn searched(core: &Core, id: &str) -> CrossSeedState {
    core.cross_seed(&k(id)).await.unwrap();
    until("the search is over", async || {
        let s = core.cross_seed_state(&k(id)).await.unwrap();
        (s.phase == CrossSeedPhase::Idle && s.searched_at.is_some()).then_some(s)
    })
    .await
}

/// Every file below `dir`, with what is in it and when it was written.
fn snapshot(dir: &Path) -> HashMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut found = HashMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let at = std::fs::metadata(&path).unwrap().modified().unwrap();
                found.insert(path.clone(), (std::fs::read(&path).unwrap(), at));
            }
        }
    }
    found
}

fn put(dir: &Path, files: &[(&str, Vec<u8>)]) {
    std::fs::create_dir_all(dir).unwrap();
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_match_that_is_here_whole_is_checked_and_seeded() {
    let root = tempfile::tempdir().unwrap();
    let files = [("a.mkv", data(1, 300_000)), ("a.nfo", data(2, 900))];
    let downloads = root.path().join("downloads");
    let original = downloads.join(NAME);
    put(&original, &files);
    let before = snapshot(&original);

    let ours = torrent(NAME, "one", 16 * 1024, &files);
    // Other names, another order, and other pieces.
    let theirs = torrent(
        "Show Name S01E05 1080p WEB GRP",
        "two",
        32 * 1024,
        &[
            ("a.nfo", files[1].1.clone()),
            ("video.mkv", files[0].1.clone()),
        ],
    );
    let indexers = Indexers::new(vec![
        ("one", Some(vec![listed(NAME, &ours)])),
        (
            "two",
            Some(vec![
                listed("Show Name S01E05 1080p WEB GRP", &theirs),
                // Not downloaded: another resolution, another episode, another size.
                listed("Show Name S01E05 720p WEB GRP", &theirs),
                listed("Show Name S01E06 1080p WEB GRP", &theirs),
                ("Show Name S01E05 1080p".into(), 400_000, theirs.clone()),
            ]),
        ),
        ("three", None),
    ]);
    let core = start(root.path(), &indexers).await;
    // None of this is for a match: it has the files it has, where they are.
    set(&core, |s| {
        s.skip_files = SkipFiles {
            enabled: true,
            patterns: vec!["*.nfo".into()],
        };
        s.top_folder = TopFolder::AsIs;
    })
    .await;
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest {
                skip_files: Some(false),
                // The setting below would move the original too.
                move_completed: Some(MoveCompleted::default()),
                ..AddTorrentRequest::new(AddSource::TorrentFile {
                    data: base64::engine::general_purpose::STANDARD.encode(&ours),
                })
            },
        )
        .await
        .unwrap();
    until("the original seeds", async || {
        let s = core.store().get(&k(&id))?;
        (s.state == TorrentState::Seeding).then_some(())
    })
    .await;
    set(&core, |s| {
        s.top_folder = TopFolder::Never;
        s.move_completed = MoveCompleted {
            enabled: true,
            to: root.path().join("finished").to_string_lossy().into_owned(),
            ..MoveCompleted::default()
        };
        s.unfinished = UnfinishedFiles {
            ending: true,
            ..UnfinishedFiles::default()
        };
        s.file_order = FileOrder::default();
        s.library.enabled = false;
    })
    .await;

    let state = searched(&core, &id).await;
    assert!(
        indexers
            .asked
            .lock()
            .unwrap()
            .iter()
            .all(|(_, q)| q == "show name S01E05")
    );
    assert_eq!(indexers.asked(), 3);
    // The one from the indexer it came from is known only once it is downloaded.
    assert_eq!(indexers.fetched(), 2);
    assert_eq!(state.problems.len(), 1);
    assert_eq!(state.problems[0].indexer, "three");
    assert_eq!(state.problems[0].error, "it is broken");
    assert_eq!(state.matches.len(), 1);
    let found = &state.matches[0];
    let added = id_of(&theirs);
    assert_eq!(found.id, added);
    assert_eq!(found.indexer, "two");
    assert_eq!((found.here, found.missing_count), (300_900, 0));
    assert_eq!((found.obstacle, found.added), (None, true));
    assert!(found.private);
    assert!(!serde_json::to_string(&state).unwrap().contains("secret"));

    let s = until("the match seeds", async || {
        let s = core.store().get(&k(&added))?;
        (s.state == TorrentState::Seeding).then_some(s)
    })
    .await;
    assert_eq!(s.tags, [TAG]);
    assert_eq!(s.label, None);
    assert_eq!(
        Path::new(&s.save_path),
        downloads.join("cross-seeds").join("two")
    );
    let linked = Path::new(&s.save_path).join("Show Name S01E05 1080p WEB GRP");
    assert_eq!(std::fs::read(linked.join("video.mkv")).unwrap(), files[0].1);
    assert_eq!(std::fs::read(linked.join("a.nfo")).unwrap(), files[1].1);
    // It announces to its own tracker, and only there.
    let trackers = core.detail(&k(&added)).await.unwrap().trackers;
    assert_eq!(trackers, [["http://127.0.0.1:9/two/passkey"]]);
    assert_eq!(snapshot(&original), before);

    // Asked again at once, no indexer is.
    let again = core.cross_seed(&k(&id)).await.unwrap();
    assert!(again.again_at.is_some());
    assert_eq!(again.phase, CrossSeedPhase::Idle);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(indexers.asked(), 3);

    // Removing it with its files leaves the original's alone.
    core.remove(&k(&added), true).await.unwrap();
    assert!(!linked.exists());
    assert_eq!(snapshot(&original), before);
    let state = core.cross_seed_state(&k(&id)).await.unwrap();
    assert!(!state.matches[0].added);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_that_differs_is_only_offered_and_downloading_it_leaves_the_original_alone() {
    let root = tempfile::tempdir().unwrap();
    let files = [("a.mkv", data(1, 300_000)), ("a.nfo", data(2, 900))];
    let downloads = root.path().join("downloads");
    let original = downloads.join(NAME);
    put(&original, &files);
    let before = snapshot(&original);
    let ours = torrent(NAME, "one", 16 * 1024, &files);

    // The same video but for one piece, which isn't among the 8 of 18 that are sampled: only
    // the check after adding finds it. And another small file.
    let mut other = files[0].1.clone();
    other[16 * 1024 * 5 + 10] ^= 1;
    let theirs_files = [("a.mkv", other), ("a.nfo", data(3, 900))];
    let theirs = torrent(NAME, "two", 16 * 1024, &theirs_files);
    let indexers = Indexers::new(vec![("two", Some(vec![listed(NAME, &theirs)]))]);
    let core = start(root.path(), &indexers).await;
    let id = seeding(&core, &ours).await;

    let state = searched(&core, &id).await;
    let found = &state.matches[0];
    assert_eq!(found.obstacle, Some(CrossSeedObstacle::Incomplete));
    assert!(!found.added);
    assert_eq!(
        (found.here, &*found.missing),
        (300_000, &["a.nfo".to_owned()][..])
    );
    assert_eq!(core.list(None).len(), 1, "nothing was added");
    assert!(!downloads.join("cross-seeds").exists());
    let overview = core.cross_seed_overview(DEFAULT_SPACE).await.unwrap();
    assert_eq!((overview.indexers, overview.left), (1, 0));
    assert_eq!(overview.offers.len(), 1);
    assert_eq!(overview.offers[0].torrent, id);

    // Someone wants it: what is missing is downloaded, from a peer with other bytes at the
    // same places.
    let seed_dir = root.path().join("peer");
    put(&seed_dir.join(NAME), &theirs_files);
    let peer = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let added = core.add_cross_seed(&k(&id), &found.id).await.unwrap();
    assert_eq!(added, id_of(&theirs));
    // Only then the peer: one that is turned away waits a minute before it tries again.
    until("it was checked", async || {
        let s = core.store().get(&k(&added))?;
        (s.state == TorrentState::Downloading).then_some(())
    })
    .await;
    let handle = peer
        .add_torrent(AddTorrent {
            peers: vec![format!("127.0.0.1:{}", core.peer_port()).parse().unwrap()],
            ..AddTorrent::new(Arc::new(Torrent::from_bytes(&theirs).unwrap()), seed_dir)
        })
        .unwrap();
    until("the rest is downloaded", async || {
        let s = core.store().get(&k(&added))?;
        assert_eq!(s.error, None);
        (s.state == TorrentState::Seeding).then_some(())
    })
    .await;
    let at = downloads.join("cross-seeds").join("two").join(NAME);
    assert_eq!(std::fs::read(at.join("a.mkv")).unwrap(), theirs_files[0].1);
    assert_eq!(std::fs::read(at.join("a.nfo")).unwrap(), theirs_files[1].1);
    assert_eq!(snapshot(&original), before);
    let overview = core.cross_seed_overview(DEFAULT_SPACE).await.unwrap();
    assert!(overview.offers.is_empty());
    core.shutdown().await.unwrap();
    handle.shutdown().await;
}

/// Sampling can miss a changed piece in a large file. The full check doesn't, and then the
/// match stays stopped, across a restart too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_only_seemed_whole_is_never_started() {
    let root = tempfile::tempdir().unwrap();
    let video = data(1, 2_000_000);
    let downloads = root.path().join("downloads");
    let original = downloads.join(NAME);
    put(&original, &[("a.mkv", video.clone())]);
    let before = snapshot(&original);
    let ours = torrent(NAME, "one", 16 * 1024, &[("a.mkv", video.clone())]);
    // 123 pieces, 8 of them sampled: not this one.
    let mut other = video;
    other[16 * 1024 * 5 + 10] ^= 1;
    let theirs = torrent(NAME, "two", 16 * 1024, &[("a.mkv", other)]);
    let indexers = Indexers::new(vec![("two", Some(vec![listed(NAME, &theirs)]))]);
    let core = start(root.path(), &indexers).await;
    let id = seeding(&core, &ours).await;
    let state = searched(&core, &id).await;
    assert_eq!(state.matches[0].obstacle, None);
    let added = k(&id_of(&theirs));
    let s = until("it was checked", async || {
        let s = core.store().get(&added)?;
        (s.progress > 0.0).then_some(s)
    })
    .await;
    assert!(s.progress < 1.0);
    let stays_stopped = async |core: &Core| {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let s = core.store().get(&added).unwrap();
        assert_eq!(s.state, TorrentState::Paused);
        assert_eq!(snapshot(&original), before);
    };
    stays_stopped(&core).await;
    core.shutdown().await.unwrap();
    let core = start(root.path(), &indexers).await;
    stays_stopped(&core).await;
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_itself_it_is_slow_and_asks_once() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let mut ours = Vec::new();
    let mut theirs = Vec::new();
    for n in 1..=4u64 {
        let name = format!("Film.Number.{n}.2020.1080p-GRP");
        let files = [("film.mkv", data(n, 100_000))];
        put(&downloads.join(&name), &files);
        ours.push(torrent(&name, "one", 16 * 1024, &files));
        theirs.push(listed(&name, &torrent(&name, "two", 16 * 1024, &files)));
    }
    let indexers = Indexers::new(vec![("two", Some(theirs))]);
    let core = start(root.path(), &indexers).await;
    let mut ids = Vec::new();
    for t in &ours {
        ids.push(seeding(&core, t).await);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(indexers.asked(), 0, "off until someone turns it on");

    set(&core, |s| {
        s.cross_seed.automatic = true;
        s.cross_seed.per_day = 3;
    })
    .await;
    let seeds = async |core: &Core| {
        let all = core.list(None);
        all.iter()
            .filter(|s| s.tags == [TAG] && s.state == TorrentState::Seeding)
            .count()
    };
    until("three are cross-seeded", async || {
        (seeds(&core).await == 3).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The day's share is used up. What it added isn't searched for.
    assert_eq!(indexers.asked(), 3);
    let overview = core.cross_seed_overview(DEFAULT_SPACE).await.unwrap();
    assert_eq!(overview.left, 1);

    // It remembers across a restart.
    core.shutdown().await.unwrap();
    let core = start(root.path(), &indexers).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(indexers.asked(), 3);
    set(&core, |s| s.cross_seed.per_day = 100).await;
    until("the last one too", async || {
        (seeds(&core).await == 4).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(indexers.asked(), 4);
    core.shutdown().await.unwrap();
}

/// Indexers are on the ordinary network, so they never hear of a torrent that is only on I2P.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_only_on_i2p_is_never_searched_for() {
    let root = tempfile::tempdir().unwrap();
    let files = [("a.mkv", data(1, 100_000))];
    put(&root.path().join("downloads").join(NAME), &files);
    let ours = torrent(NAME, "one", 16 * 1024, &files);
    // With a file that isn't here, so it is only offered.
    let more = [files[0].clone(), ("b.txt", data(9, 1000))];
    let theirs = torrent(NAME, "two", 16 * 1024, &more);
    let indexers = Indexers::new(vec![("two", Some(vec![listed(NAME, &theirs)]))]);
    let core = start(root.path(), &indexers).await;
    let id = seeding(&core, &ours).await;
    let state = searched(&core, &id).await;
    assert_eq!(state.matches.len(), 1);
    assert_eq!((indexers.asked(), indexers.fetched()), (1, 1));

    core.set_network(&k(&id), TorrentNetwork::I2p)
        .await
        .unwrap();
    let refused = core.cross_seed(&k(&id)).await.unwrap_err();
    assert!(refused.to_string().contains("only on I2P"), "{refused}");
    let offer = &state.matches[0].id;
    let refused = core.add_cross_seed(&k(&id), offer).await.unwrap_err();
    assert!(refused.to_string().contains("only on I2P"), "{refused}");
    set(&core, |s| {
        s.cross_seed.automatic = true;
    })
    .await;
    // Another indexer, which wasn't asked about it yet.
    let new = Some(vec![listed(NAME, &theirs)]);
    indexers.lists.lock().unwrap().insert("three".into(), new);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!((indexers.asked(), indexers.fetched()), (1, 1));
    let overview = core.cross_seed_overview(DEFAULT_SPACE).await.unwrap();
    assert_eq!(overview.left, 0);

    // Back on the ordinary network, its turn comes.
    core.set_network(&k(&id), TorrentNetwork::Internet)
        .await
        .unwrap();
    until("it is searched for", async || {
        (indexers.asked() == 2).then_some(())
    })
    .await;
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_cant_be_searched_for_says_why() {
    let root = tempfile::tempdir().unwrap();
    let files = [("a.mkv", data(1, 100_000))];
    let ours = torrent(NAME, "one", 16 * 1024, &files);
    let core = Core::start(config(root.path())).await.unwrap();
    assert!(matches!(
        core.cross_seed(&k("nothing")).await,
        Err(CoreError::NotFound)
    ));
    put(&root.path().join("downloads").join(NAME), &files);
    let id = seeding(&core, &ours).await;
    let no_plugin = core.cross_seed(&k(&id)).await.unwrap_err();
    assert!(no_plugin.to_string().contains("set up a search plugin"));

    // The setting to add those that don't fit too: this one has a file nothing here has.
    let more = [files[0].clone(), ("b.txt", data(9, 1000))];
    let theirs = torrent(NAME, "two", 16 * 1024, &more);
    let indexers = Indexers::new(vec![("two", Some(vec![listed(NAME, &theirs)]))]);
    core.set_torrent_search(indexers.clone());
    core.set_cross_seed_pace(Pace {
        pause: Some(Duration::from_millis(10)),
        ..Pace::default()
    });
    set(&core, |s| {
        s.cross_seed.incomplete = IncompleteMatches::Add;
    })
    .await;
    let state = searched(&core, &id).await;
    assert_eq!(state.matches[0].missing, ["b.txt"]);
    assert!(state.matches[0].added);
    let s = until("it downloads the rest", async || {
        let s = core.store().get(&k(&id_of(&theirs)))?;
        // 6 of its 7 pieces are here.
        (s.state == TorrentState::Downloading && s.progress > 0.8).then_some(s)
    })
    .await;
    assert!(s.progress < 1.0);

    core.dismiss_cross_seed(&k(&id), &id_of(&theirs))
        .await
        .unwrap();
    assert!(
        core.cross_seed_state(&k(&id))
            .await
            .unwrap()
            .matches
            .is_empty()
    );
    core.shutdown().await.unwrap();
}
