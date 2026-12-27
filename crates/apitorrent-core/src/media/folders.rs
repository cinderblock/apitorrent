//! Shared folders: the films, music, and pictures on this server that belong to no torrent.
//!
//! A folder is looked through in the background, again only while someone asks, and never
//! written to. What is in it is then sorted as torrents are, so [`releases`] finds out which
//! files belong together. A file of a torrent isn't listed: whether that is shared is up to its
//! torrent, which also knows whether it is finished.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_dlna::Kind;
use apitorrent_engine::TorrentHandle;
use apitorrent_engine::storage::read_exact_at;
use apitorrent_text::{Text, text};
use apitorrent_types::media::{MediaFolder, MediaFolderStatus};
use bytes::Bytes;
use tokio::sync::watch;

use super::SHARE_OF_TIME;
use super::index::{FileIn, Place, TorrentIn, media_name, parse};
use crate::Core;
use crate::content::{CantRead, ContentError, Open};
use crate::folders::{WalkError, walk};

/// How long what was found stays good, at least.
const LOOK_AGAIN: Duration = Duration::from_mins(1);
/// How long a question waits for a folder that is looked through for the first time. Another
/// server gives up on this one after six seconds.
const FIRST_LOOK: Duration = Duration::from_secs(4);

/// Folders that systems and storage devices keep for themselves.
const NOT_MEDIA: &[&str] = &[
    "@eadir",
    "#recycle",
    "#snapshot",
    "$recycle.bin",
    "lost+found",
    "system volume information",
];
/// Folders that are a part of a release, not one themselves.
const PARTS: &[&str] = &[
    "artwork",
    "audio_ts",
    "bdmv",
    "behind the scenes",
    "certificate",
    "covers",
    "deleted scenes",
    "extra",
    "extras",
    "featurettes",
    "interviews",
    "proof",
    "sample",
    "samples",
    "scans",
    "specials",
    "sub",
    "subs",
    "subtitles",
    "trailers",
    "video_ts",
];

/// A media file in a shared folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnDisk {
    /// Where it is, with no link in it.
    pub path: PathBuf,
    /// Its folders below the shared one, and its name.
    pub below: Vec<String>,
    pub length: u64,
    /// When it last changed, in nanoseconds since 1970.
    pub changed: i64,
}

type Found = Arc<Vec<OnDisk>>;

#[derive(Debug, Default)]
struct Known {
    found: Option<Result<Found, Text>>,
    at: Option<Instant>,
    took: Duration,
    /// Someone is looking through it now.
    looking: bool,
}

#[derive(Debug, Default)]
pub(super) struct Folders {
    known: Mutex<HashMap<String, Known>>,
    /// Counts the times something else was found than before.
    changes: AtomicU64,
    /// Counts the times a folder was looked through.
    looked: watch::Sender<u64>,
}

impl Folders {
    fn known(&self) -> MutexGuard<'_, HashMap<String, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// Nobody asks any more.
    pub(super) fn forget(&self) {
        self.known().retain(|_, k| k.looking);
    }

    fn found(&self, path: &str, found: Result<Found, Text>, took: Duration) {
        if let Some(k) = self.known().get_mut(path) {
            if k.found.as_ref() != Some(&found) {
                if let Err(why) = &found {
                    tracing::warn!(folder = path, error = %why, "can't read a shared folder");
                }
                self.changes.fetch_add(1, Ordering::SeqCst);
                k.found = Some(found);
            }
            k.at = Some(Instant::now());
            k.took = took;
            k.looking = false;
        }
        self.looked.send_modify(|n| *n += 1);
    }
}

impl Core {
    /// Look through the shared folders again, in the background, where that is due.
    pub(super) fn look_at_folders(&self, folders: &[MediaFolder]) {
        let mut known = self.inner.media.folders.known();
        known.retain(|path, _| folders.iter().any(|f| f.path == *path));
        for f in folders {
            let k = known.entry(f.path.clone()).or_default();
            let fresh = LOOK_AGAIN.max(k.took * SHARE_OF_TIME);
            if k.looking || k.at.is_some_and(|at| at.elapsed() < fresh) {
                continue;
            }
            k.looking = true;
            let (core, path) = (self.clone(), f.path.clone());
            tokio::spawn(async move {
                let started = Instant::now();
                let (stop, folder) = (core.inner.stopping.clone(), PathBuf::from(&path));
                let found = tokio::task::spawn_blocking(move || look(&folder, &stop)).await;
                let found = match found {
                    Ok(Ok(files)) => Ok(Arc::new(files)),
                    Ok(Err(e)) => Err(e.text()),
                    Err(e) => Err(Text::raw(e)),
                };
                let folders = &core.inner.media.folders;
                folders.found(&path, found, started.elapsed());
            });
        }
    }

    /// What is in the shared folders. One that is looked through for the first time is waited
    /// for, but not for long.
    pub(super) async fn folder_files(&self, folders: &[MediaFolder]) -> Vec<Found> {
        if folders.is_empty() {
            return Vec::new();
        }
        let state = &self.inner.media.folders;
        let mut looked = state.looked.subscribe();
        self.look_at_folders(folders);
        let all = async {
            loop {
                let ready = {
                    let known = state.known();
                    let seen = |f: &MediaFolder| known.get(&f.path).is_none_or(|k| k.at.is_some());
                    folders.iter().all(seen)
                };
                if ready || looked.changed().await.is_err() {
                    return;
                }
            }
        };
        // The next question finds the rest.
        let _ = tokio::time::timeout(FIRST_LOOK, all).await;
        let known = state.known();
        let found = |f: &MediaFolder| match known.get(&f.path)?.found.as_ref()? {
            Ok(files) => Some(files.clone()),
            Err(_) => None,
        };
        folders
            .iter()
            .map(|f| found(f).unwrap_or_default())
            .collect()
    }

    pub(super) fn folder_status(&self) -> Vec<MediaFolderStatus> {
        let folders = self.settings().media.folders;
        self.look_at_folders(&folders);
        let known = self.inner.media.folders.known();
        let status = |f: MediaFolder| {
            let found = known.get(&f.path).and_then(|k| k.found.as_ref());
            let plays = |f: &&OnDisk| kind(f) != Some(Kind::Subtitle);
            MediaFolderStatus {
                files: found
                    .and_then(|r| r.as_ref().ok())
                    .map(|all| u32::try_from(all.iter().filter(plays).count()).unwrap_or(u32::MAX)),
                problem: found.and_then(|r| r.as_ref().err()).cloned(),
                path: f.path,
            }
        };
        folders.into_iter().map(status).collect()
    }

    /// Where the files of all torrents are, of every space, with no link in the paths. Touches
    /// the disk.
    pub(super) fn torrent_paths(&self) -> HashSet<PathBuf> {
        let handles: Vec<_> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents.values().map(|e| e.handle.clone()).collect()
        };
        let mut real: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut all = HashSet::new();
        for path in handles.iter().flat_map(TorrentHandle::file_paths).flatten() {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            if !real.contains_key(folder) {
                real.insert(folder.to_owned(), folder.canonicalize().ok());
            }
            all.extend(real[folder].as_ref().map(|f| f.join(name)));
        }
        all
    }

    /// Open a shared file.
    pub async fn open_media(&self, place: &Place) -> Result<OpenMedia, ContentError> {
        match place {
            Place::Torrent(key, index) => {
                self.open(key, *index, None).await.map(OpenMedia::Torrent)
            }
            Place::Disk(path) => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || open(&path))
                    .await
                    .expect("opening a shared file panicked")
                    .map(OpenMedia::Disk)
            }
        }
    }
}

/// A shared file, open for reading.
#[derive(Debug)]
pub enum OpenMedia {
    Torrent(Open),
    Disk(OpenDisk),
}

impl OpenMedia {
    pub fn length(&self) -> u64 {
        match self {
            Self::Torrent(f) => f.length(),
            Self::Disk(f) => f.length,
        }
    }

    /// `len` bytes from byte `from`.
    pub async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        match self {
            Self::Torrent(f) => f.read(from, len).await,
            Self::Disk(f) => f.read(from, len).await,
        }
    }
}

/// A file of a shared folder, open for reading.
#[derive(Debug)]
pub struct OpenDisk {
    file: Arc<File>,
    length: u64,
}

impl OpenDisk {
    async fn read(&self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        if from.saturating_add(len as u64) > self.length {
            return Err(CantRead::OutOfRange.into());
        }
        let file = self.file.clone();
        let read = tokio::task::spawn_blocking(move || {
            let mut buffer = vec![0; len];
            read_exact_at(&file, &mut buffer, from)?;
            Ok::<_, io::Error>(Bytes::from(buffer))
        });
        read.await
            .map_err(|e| CantRead::Failed(Text::raw(e)))?
            .map_err(|e| CantRead::Failed(text!("the file can't be read"; e)).into())
    }
}

/// Open a file that was found in a shared folder, unless a link is in its place by now.
fn open(path: &Path) -> Result<OpenDisk, ContentError> {
    let opened = || -> io::Result<Option<OpenDisk>> {
        if path.canonicalize()? != path {
            return Ok(None);
        }
        // Not a pipe, which would wait for someone to write to it.
        if !path.symlink_metadata()?.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        Ok(Some(OpenDisk {
            file: Arc::new(file),
            length,
        }))
    };
    match opened() {
        Ok(Some(f)) => Ok(f),
        Ok(None) => Err(ContentError::LeadsOutside),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(ContentError::NotFound),
        Err(e) => Err(CantRead::Failed(text!("the file can't be read"; e)).into()),
    }
}

/// The media files in a folder and all folders in it. Links aren't followed.
fn look(folder: &Path, stop: &std::sync::atomic::AtomicBool) -> Result<Vec<OnDisk>, WalkError> {
    let folder = folder.canonicalize()?;
    let files = walk(&folder, stop)?;
    let ours = |(path, length, changed): (String, u64, i64)| {
        let path = PathBuf::from(path);
        let below = path.strip_prefix(&folder).ok()?.iter();
        let below: Vec<String> = below
            .map(|c| c.to_str().map(str::to_owned))
            .collect::<Option<_>>()?;
        let hidden = |c: &String| c.starts_with('.') || is_one_of(NOT_MEDIA, c);
        // A name that isn't Unicode came back with marks in it, and can't be opened by it.
        let broken = |c: &String| c.contains('\u{fffd}');
        if below.iter().any(|c| hidden(c) || broken(c)) || media_name(below.last()?).is_none() {
            return None;
        }
        Some(OnDisk {
            path,
            below,
            length,
            changed,
        })
    };
    Ok(files.into_iter().filter_map(ours).collect())
}

fn is_one_of(names: &[&str], name: &str) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

fn kind(f: &OnDisk) -> Option<Kind> {
    media_name(f.below.last()?).map(|(_, _, kind)| kind)
}

#[derive(Default)]
struct Dir<'a> {
    dirs: BTreeMap<&'a str, Dir<'a>>,
    files: Vec<&'a OnDisk>,
}

impl<'a> Dir<'a> {
    fn all(&self, to: &mut Vec<&'a OnDisk>) {
        to.extend(&self.files);
        for d in self.dirs.values() {
            d.all(to);
        }
    }
}

/// Which files of a shared folder belong together. Each group is one film, season, or album,
/// as a torrent would have it, and `within` the folders that hold several such.
pub(super) fn releases<'a>(
    share: usize,
    files: impl IntoIterator<Item = &'a OnDisk>,
) -> Vec<TorrentIn> {
    let mut root = Dir::default();
    for f in files {
        let mut at = &mut root;
        for c in &f.below[..f.below.len() - 1] {
            at = at.dirs.entry(c).or_default();
        }
        at.files.push(f);
    }
    let mut found = Vec::new();
    collect(share, &root, &mut Vec::new(), &mut found);
    found
}

fn collect(share: usize, dir: &Dir<'_>, within: &mut Vec<String>, found: &mut Vec<TorrentIn>) {
    let mut add = |name: &str, files: &[&OnDisk], within: &[String]| {
        // Subtitles alone are nothing to play.
        if files.iter().all(|f| kind(f) == Some(Kind::Subtitle)) {
            return;
        }
        let changed = files.iter().map(|f| f.changed).max().unwrap_or(0);
        let first = files[0];
        let own = first.below.len() - within.len() - 1;
        let path = first.path.ancestors().nth(own).unwrap_or(&first.path);
        found.push(TorrentIn {
            share,
            within: within.to_vec(),
            // No torrent's hash has a slash in it.
            id: format!("disk/{}", path.display()),
            name: name.to_owned(),
            added_at: changed / 1_000_000,
            files: files.iter().map(|f| file_in(f, within.len())).collect(),
        });
    };
    let stem = |f: &OnDisk| {
        let name = f.below.last().and_then(|n| media_name(n));
        name.map(|(stem, ..)| stem.to_owned()).unwrap_or_default()
    };
    let (subtitles, loose): (Vec<&OnDisk>, Vec<&OnDisk>) =
        (dir.files.iter()).partition(|f| kind(f) == Some(Kind::Subtitle));
    for f in loose {
        let own = stem(f);
        let mut files = vec![f];
        if kind(f) == Some(Kind::Video) {
            files.extend(subtitles.iter().filter(|s| {
                let rest = stem(s);
                let rest = rest.strip_prefix(&*own);
                rest.is_some_and(|r| !r.starts_with(char::is_alphanumeric))
            }));
        }
        add(f.below.last().map_or("", |n| n), &files, within);
    }
    let mut inside = Vec::new();
    for (name, d) in &dir.dirs {
        if holds_several(name, d) {
            inside.push((*name, d));
            continue;
        }
        let mut files = Vec::new();
        d.all(&mut files);
        add(name, &files, within);
    }
    for (name, d) in inside {
        within.push(name.to_owned());
        collect(share, d, within, found);
        within.pop();
    }
}

fn file_in(f: &OnDisk, skip: usize) -> FileIn {
    FileIn {
        place: Place::Disk(f.path.clone()),
        // With its size and time: other content is another file to whoever keeps a copy.
        number: format!("{} {} {}", f.path.display(), f.length, f.changed),
        path: f.below[skip..].to_vec(),
        length: f.length,
    }
}

/// Whether a folder has several releases in it, such as `Films`, or is one itself. Its name and
/// those in it say so, by guess, as in the library.
fn holds_several(name: &str, d: &Dir<'_>) -> bool {
    let named = |name: &str| {
        let n = parse(name);
        n.year.is_some() || !n.version.is_empty() || (n.show.is_some() && !n.title.is_empty())
    };
    // `Season 1`, `CD2`, `Subs`.
    let part = |name: &&&str| {
        let n = parse(name);
        let lower = name.to_ascii_lowercase();
        let disc = ["cd", "disc", "disk", "dvd"].iter().any(|d| {
            let number = lower.strip_prefix(d).map(str::trim_start);
            number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        disc || is_one_of(PARTS, name) || (n.show.is_some() && n.title.is_empty())
    };
    let parts = d.dirs.keys().filter(part).count();
    if parts > 0 && parts * 2 >= d.dirs.len() {
        return false;
    }
    let named_dirs = d.dirs.keys().filter(|n| named(n)).count();
    let named_film = |f: &&&OnDisk| {
        let name = f.below.last().and_then(|n| media_name(n));
        name.is_some_and(|(stem, _, kind)| kind == Kind::Video && named(stem))
    };
    let named_films = d.files.iter().filter(named_film).count();
    named_dirs >= 2 || (!named(name) && (d.dirs.len() >= 2 || named_films >= 2 || named_dirs == 1))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    fn on_disk(path: &str) -> OnDisk {
        OnDisk {
            path: Path::new("/srv").join(path),
            below: path.split('/').map(str::to_owned).collect(),
            length: 100,
            changed: 7_000_000,
        }
    }

    /// The groups, each as the folders it is in, its name, and how many files it has.
    fn groups(paths: &[&str]) -> Vec<String> {
        let files: Vec<OnDisk> = paths.iter().map(|p| on_disk(p)).collect();
        let all = releases(0, &files).into_iter();
        all.map(|r| format!("{}|{}|{}", r.within.join("/"), r.name, r.files.len()))
            .collect()
    }

    #[test]
    fn what_belongs_together() {
        for (paths, is) in [
            // A film in a folder, and one without, with their subtitles.
            (
                &[
                    "Alps.2020.1080p/alps.mkv",
                    "Alps.2020.1080p/Sample/alps-sample.mkv",
                    "Lake.2019.mkv",
                    "Lake.2019.en.srt",
                    "Lakes.srt",
                ][..],
                &["|Lake.2019.mkv|2", "|Alps.2020.1080p|2"][..],
            ),
            // Folders that only hold others.
            (
                &[
                    "films/Alps.2020.1080p/alps.mkv",
                    "films/Lake (2019)/lake.mkv",
                    "films/Sample/sample.mkv",
                    "more/deeper/River.2005.S01E01.mkv",
                    "more/deeper/River.2005.S01E02.mkv",
                ],
                &[
                    "|more|2",
                    "films|Alps.2020.1080p|1",
                    "films|Lake (2019)|1",
                    "films|Sample|1",
                ],
            ),
            (
                &["one/River.2005.S01/a.mkv", "two/x.mkv"],
                &["|two|1", "one|River.2005.S01|1"],
            ),
            // A show, a set of discs, and artists with their albums.
            (
                &[
                    "River/Season 1/E01.mkv",
                    "River/Season 2/E01.mkv",
                    "River/Bonus/x.mkv",
                    "Song/CD1/1.mp3",
                    "Song/CD 2/1.mp3",
                    "Band/First/1.mp3",
                    "Band/Second/1.mp3",
                ],
                &["|River|3", "|Song|2", "Band|First|1", "Band|Second|1"],
            ),
            // Nothing to play.
            (&["Notes/a.srt"], &[]),
        ] {
            assert_eq!(groups(paths), is, "{paths:?}");
        }
    }

    #[test]
    fn other_content_is_another_file() {
        let a = on_disk("a.mkv");
        let longer = OnDisk {
            length: 101,
            ..a.clone()
        };
        let number = |f: &OnDisk| releases(0, [f])[0].files[0].number.clone();
        assert_eq!(number(&a), number(&a));
        assert_ne!(number(&a), number(&longer));
        assert_eq!(releases(0, [&a])[0].added_at, 7);
    }

    #[test]
    fn only_media_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        };
        for name in [
            "a.mkv",
            "in/b.srt",
            "in/readme.txt",
            ".hidden/c.mkv",
            "@eaDir/d.jpg",
            ".e.mkv",
        ] {
            put(name);
        }
        let stop = AtomicBool::new(false);
        let names = |found: Vec<OnDisk>| -> Vec<String> {
            found.iter().map(|f| f.below.join("/")).collect()
        };
        let found = look(dir.path(), &stop).unwrap();
        assert!(open(&found[0].path).is_ok());
        assert_eq!(names(found), ["a.mkv", "in/b.srt"]);
        assert!(look(&dir.path().join("none"), &stop).is_err());
    }

    /// Neither when it is there from the start, nor when it takes a file's place later.
    #[cfg(unix)]
    #[test]
    fn links_lead_nowhere() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (ours, theirs) = (dir.path().join("ours"), dir.path().join("theirs"));
        std::fs::create_dir_all(ours.join("in")).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("a.mkv"), "secret").unwrap();
        std::fs::write(ours.join("in/a.mkv"), "x").unwrap();
        symlink(theirs.join("a.mkv"), ours.join("file.mkv")).unwrap();
        symlink(&theirs, ours.join("folder")).unwrap();
        let found = look(&ours, &AtomicBool::new(false)).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        let path = &found[0].path;
        assert!(open(path).is_ok());
        std::fs::remove_file(path).unwrap();
        assert!(matches!(open(path), Err(ContentError::NotFound)));
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
        symlink(&theirs, path.parent().unwrap()).unwrap();
        assert!(matches!(open(path), Err(ContentError::LeadsOutside)));
        // The shared folder itself may be a link.
        let alias = dir.path().join("alias");
        symlink(&theirs, &alias).unwrap();
        assert_eq!(look(&alias, &AtomicBool::new(false)).unwrap().len(), 1);
    }
}
