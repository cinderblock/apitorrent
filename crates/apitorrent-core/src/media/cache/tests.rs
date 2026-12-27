use super::*;
use crate::media::servers::tests::{film as entry, server};

const MIB: u64 = 1 << 20;

fn limits(most: u64) -> Limits {
    Limits { most, floor: 0 }
}

/// A copy as if `have` bytes of `size` were here, last played at `used`.
fn copy(cache: &Cache, n: &str, (have, size): (u64, u64), used: i64) -> Arc<Film> {
    let server = Arc::new(server());
    let e = MediaEntry {
        id: n.into(),
        size: Some(size),
        subtitles: Vec::new(),
        cover: None,
        ..entry()
    };
    let e = server.here(e).unwrap();
    let end = cache.end.child_token();
    let film = Film::create(&cache.root, e, n, server, end).unwrap();
    film.open().unwrap().set_len(have).unwrap();
    {
        let mut s = film.state();
        s.have.add(0..have);
        s.used = used;
        s.whole = true;
    }
    let film = Arc::new(film);
    locked(&cache.films).insert(film.id.clone(), film.clone());
    film
}

fn here(cache: &Cache) -> Vec<String> {
    let mut all: Vec<_> = cache.all().iter().map(|f| f.there.clone()).collect();
    all.sort_unstable();
    all
}

fn cache(dir: &tempfile::TempDir, most: u64) -> Arc<Cache> {
    Cache::open(dir.path().join("copies"), limits(most), &[]).unwrap()
}

#[test]
fn what_was_played_longest_ago_makes_room() {
    let dir = tempfile::tempdir().unwrap();
    let c = cache(&dir, 100 * MIB);
    let oldest = copy(&c, "oldest", (30 * MIB, 30 * MIB), 1);
    let subtitles = copy(&c, "subtitles", (1, 1), 9);
    subtitles.state().of.insert(oldest.id.clone());
    let played = copy(&c, "played", (30 * MIB, 30 * MIB), 2);
    let reader = played.add_reader();
    copy(&c, "older", (30 * MIB, 30 * MIB), 3);
    // It counts as all it will be.
    let new = copy(&c, "new", (MIB, 35 * MIB), 0);

    c.make_room(Some(&new), 1).unwrap();
    assert_eq!(here(&c), ["new", "older", "played"]);
    assert!(oldest.state().gone && subtitles.state().gone);

    // What there is no room for costs nothing.
    let large = copy(&c, "large", (0, 80 * MIB), 0);
    assert!(c.make_room(Some(&large), 1).is_err());
    assert_eq!(here(&c), ["large", "new", "older", "played"]);
    c.remove(&large);

    // A lower limit, but not for what plays.
    c.limit(limits(MIB));
    c.make_room(None, 0).unwrap();
    assert_eq!(here(&c), ["played"]);
    played.remove_reader(reader);
    c.make_room(None, 0).unwrap();
    assert!(here(&c).is_empty());
    assert!(ours(&c.root).unwrap().is_empty());
}

#[test]
fn a_full_disk_takes_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let c = cache(&dir, u64::MAX);
    copy(&c, "old", (MIB, MIB), 1);
    let new = copy(&c, "new", (0, 1 << 60), 2);
    let why = c.make_room(Some(&new), MARGIN).unwrap_err();
    assert!(why.to_string().contains("disk"), "{why}");
    assert_eq!(here(&c), ["new", "old"]);
}

/// Something else fills the disk.
#[test]
fn copies_go_until_enough_is_free() {
    let dir = tempfile::tempdir().unwrap();
    let c = cache(&dir, u64::MAX);
    copy(&c, "old", (MIB, MIB), 1);
    let played = copy(&c, "played", (MIB, MIB), 2);
    let reader = played.add_reader();
    c.make_room(None, 0).unwrap();
    assert_eq!(here(&c), ["old", "played"]);
    c.limit(Limits {
        most: u64::MAX,
        floor: 1 << 60,
    });
    c.make_room(None, 0).unwrap();
    assert_eq!(here(&c), ["played"]);
    played.remove_reader(reader);
}

#[test]
fn a_restart_keeps_what_is_right_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let c = cache(&dir, GIB);
    let film = copy(&c, "film", (5, 9), 1);
    let subtitles = copy(&c, "subtitles", (1, 1), 1);
    subtitles.state().of.insert(film.id.clone());
    let lost = copy(&c, "lost", (1, 1), 1);
    lost.state().of.insert("~ab~deleted".into());
    let looked_at = copy(&c, "lookedat", (1, 1), 1);
    looked_at.state().whole = false;
    for f in c.all() {
        f.save().unwrap();
    }
    std::fs::write(c.root.join("holiday.part"), "mine").unwrap();

    let again = Cache::open(c.root.clone(), limits(GIB), &[Arc::new(server())]).unwrap();
    assert_eq!(here(&again), ["film", "subtitles"]);
    let status = again.status();
    assert_eq!((status.files, status.downloading, status.size), (0, 1, 6));
    assert_eq!(ours(&c.root).unwrap().len(), 2);

    // Its server was removed meanwhile.
    let none = Cache::open(c.root.clone(), limits(GIB), &[]).unwrap();
    assert!(here(&none).is_empty() && ours(&c.root).unwrap().is_empty());
    clear(&c.root);
    assert!(c.root.join("holiday.part").exists(), "it isn't ours");
    std::fs::remove_file(c.root.join("holiday.part")).unwrap();
    clear(&c.root);
    assert!(!c.root.exists());
}

#[test]
fn a_missing_disk_is_not_made_up() {
    let dir = tempfile::tempdir().unwrap();
    let on_it = dir.path().join("disk").join("copies");
    assert!(Cache::open(on_it.clone(), limits(GIB), &[]).is_err());
    assert!(!on_it.parent().unwrap().exists());
}

#[test]
fn covers_come_first() {
    let picture = |title: &str, size: u64| MediaEntry {
        title: title.into(),
        kind: MediaKind::Image,
        size: Some(size),
        ..entry()
    };
    let all = vec![
        entry(),
        picture("screenshot 1", 5),
        picture("screenshot 2", 6),
        picture("screenshot 3", 7),
        picture("Cover", 900),
        picture("huge poster", MAX_PICTURE + 1),
    ];
    let titles: Vec<_> = pictures(all).into_iter().map(|e| e.title).collect();
    assert_eq!(titles, ["Cover", "screenshot 1", "screenshot 2"]);
}

#[test]
fn settings() {
    let ok = |s: MediaCacheSettings| validate(&s).is_ok();
    assert!(ok(MediaCacheSettings::default()));
    for folder in ["films", "../films"] {
        let folder = folder.to_owned();
        assert!(!ok(MediaCacheSettings {
            folder,
            ..MediaCacheSettings::default()
        }));
    }
    let sized = |enabled, max_size| MediaCacheSettings {
        enabled,
        max_size,
        ..MediaCacheSettings::default()
    };
    assert!(ok(sized(false, MIB)) && !ok(sized(true, MIB)) && ok(sized(true, 0)));
    let limits = |max_size, floor| {
        let l = Limits::of(&sized(true, max_size), floor);
        (l.most, l.floor)
    };
    assert_eq!(limits(9 * GIB, 0), (9 * GIB, 0));
    assert_eq!(limits(0, 0), (u64::MAX, 5 * GIB));
    assert_eq!(limits(0, 8 * GIB), (u64::MAX, 8 * GIB));
}
