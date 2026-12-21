//! A new torrent's top folder (see [`TopFolder`]): kept, added, or left out. The result is a
//! layout of its own, as a rename makes one, so everything that asks where a file is goes on
//! as before.
//!
//! Without its folder a torrent's files lie among everybody else's, so the places are looked at
//! first. A file there may only be this torrent's own data, and no other torrent's. Otherwise
//! the torrent keeps the layout it has itself, and says why.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apitorrent_engine::moves;
use apitorrent_metainfo::{FileEntry, Torrent, sanitize};
use apitorrent_types::files::TopFolder;

use crate::library::{SampleFit, Sampler};
use crate::rename::{Layout, shown_path};
use crate::{Core, Entry, Key};

/// `own`, the layout a torrent has itself, with its top folder as `choice` says. `None` when
/// that changes nothing.
pub(crate) fn layout(choice: TopFolder, own: &Layout, files: &[FileEntry]) -> Option<Layout> {
    match (choice, top(own, files)) {
        (TopFolder::Always, None) => {
            let mut real = own.iter().zip(files).filter(|(_, f)| !f.is_pad());
            let folder = folder_for(real.next()?.0.first()?);
            Some(
                own.iter()
                    .map(|p| std::iter::once(&folder).chain(p).cloned().collect())
                    .collect(),
            )
        }
        (TopFolder::Never, Some(top)) => Some(
            own.iter()
                .map(|p| match p.split_first() {
                    Some((first, rest)) if *first == top && !rest.is_empty() => rest.to_vec(),
                    _ => p.clone(),
                })
                .collect(),
        ),
        _ => None,
    }
}

/// The one folder all of a torrent's files are in.
fn top(own: &Layout, files: &[FileEntry]) -> Option<String> {
    let mut real = own
        .iter()
        .zip(files)
        .filter(|(_, f)| !f.is_pad())
        .map(|(p, _)| p);
    let top = real.next().filter(|p| p.len() > 1)?.first()?;
    real.all(|p| p.len() > 1 && p.first() == Some(top))
        .then(|| top.clone())
}

/// The folder for a file: its name without the ending.
fn folder_for(file: &str) -> String {
    let stem = Path::new(file)
        .file_stem()
        .map_or_else(|| file.into(), |s| s.to_string_lossy());
    sanitize::component(stem.as_bytes())
}

/// The first file whose place, or a folder on the way to it, is taken by something that isn't
/// this torrent's data. `places` has every file's place below `save_path`. Reads the disk.
fn clash(torrent: &Torrent, save_path: &Path, places: &[PathBuf]) -> Option<usize> {
    let mut sampler = None;
    let mut blocked: HashMap<&Path, bool> = HashMap::new();
    let files = &torrent.info.files;
    (0..files.len()).filter(|&i| !files[i].is_pad()).find(|&i| {
        let (length, place) = (files[i].length, &places[i]);
        let on_the_way = place
            .ancestors()
            .skip(1)
            .take_while(|d| d.starts_with(save_path) && *d != save_path);
        for folder in on_the_way {
            if *blocked
                .entry(folder)
                .or_insert_with(|| moves::taken(folder) && !folder.is_dir())
            {
                return true;
            }
        }
        if !moves::taken(place) {
            return false;
        }
        let Ok(meta) = std::fs::metadata(place) else {
            return true;
        };
        if !meta.is_file() || meta.len() > length {
            return true;
        }
        let sampler = sampler.get_or_insert_with(|| Sampler::new(torrent));
        let its_own = match sampler.fit(i, place) {
            SampleFit::Full | SampleFit::Partial => true,
            SampleFit::Different => false,
            SampleFit::Unknown => {
                meta.len() == length && (length == 0 || sampler.fits_among(i, places))
            }
        };
        !its_own
    })
}

/// What became of a new torrent's top folder.
#[derive(Default)]
pub(crate) struct Placed<'a> {
    /// The layout it gets, when that isn't its own.
    pub layout: Option<Layout>,
    /// The place that was taken, so that it keeps its own.
    pub clash: Option<String>,
    /// Keep this until the torrent is there: two at once would each find the place free.
    pub held: Option<tokio::sync::MutexGuard<'a, ()>>,
}

impl Placed<'_> {
    /// The layout as it is stored.
    pub fn json(&self) -> Option<String> {
        self.layout
            .as_ref()
            .map(|p| serde_json::to_string(p).expect("paths serialize"))
    }
}

impl Core {
    /// Give a new torrent the top folder its request or the settings ask for, unless a file
    /// would then go where something else is.
    pub(crate) async fn place_top_folder(
        &self,
        key: &Key,
        torrent: &Arc<Torrent>,
        save_path: &Path,
        naming: u8,
        wanted: Option<TopFolder>,
    ) -> Placed<'_> {
        let choice = wanted.unwrap_or_else(|| self.settings().top_folder);
        if choice == TopFolder::AsIs {
            return Placed::default();
        }
        let own = Self::named_layout(torrent, naming);
        let Some(layout) = layout(choice, &own, &torrent.info.files) else {
            return Placed::default();
        };
        let held = Some(self.inner.placing.lock().await);
        let places = Self::places(save_path, &layout);
        let clash = if let Some(theirs) = self.places_of_others(key, torrent, &places) {
            Some(theirs)
        } else {
            let (t, save) = (torrent.clone(), save_path.to_path_buf());
            tokio::task::spawn_blocking(move || clash(&t, &save, &places))
                .await
                .expect("looking at a new torrent's places panicked")
        };
        let Some(file) = clash else {
            return Placed {
                layout: Some(layout),
                clash: None,
                held,
            };
        };
        let at = layout[file].join("/");
        tracing::warn!(
            torrent = %key,
            name = %torrent.info.name,
            ?choice,
            at = %at,
            "something else is where a file would go: the torrent keeps its own folders"
        );
        Placed {
            clash: Some(at),
            ..Placed::default()
        }
    }

    /// The first of `mine` that is another torrent's place too, whether its file is there yet
    /// or not. The same torrent in another space has the same data, so it is no other.
    fn places_of_others(&self, key: &Key, torrent: &Torrent, mine: &[PathBuf]) -> Option<usize> {
        let fold = |p: &Path| p.to_string_lossy().to_lowercase();
        let wanted: HashMap<String, usize> = mine
            .iter()
            .enumerate()
            .filter(|(i, _)| !torrent.info.files[*i].is_pad())
            .map(|(i, p)| (fold(p), i))
            .collect();
        // Most torrents are in other folders altogether.
        let folders: HashSet<String> = mine.iter().filter_map(|p| p.parent()).map(fold).collect();
        let theirs = |e: &Entry| {
            // Where its files are to be, and where they are for now.
            let ending = e.files.unfinished_ending.as_deref();
            let places: Layout = Self::layout_of(e)
                .iter()
                .map(|p| shown_path(p, ending))
                .collect();
            Self::places(&e.save_path, &places)
                .into_iter()
                .chain(Self::entry_paths(e))
                .filter(|p| p.parent().is_some_and(|d| folders.contains(&fold(d))))
                .filter_map(|p| wanted.get(&fold(&p)).copied())
                .min()
        };
        self.inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(k, _)| k.id != key.id)
            .filter_map(|(_, e)| theirs(e))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};

    fn torrent(name: &str, files: &[(&str, Vec<u8>)], version: Version) -> Torrent {
        let mut b = TorrentBuilder::new(name, version).piece_length(16 * 1024);
        for (path, data) in files {
            let parts: Vec<&str> = path.split('/').collect();
            b = b.file(FileSource::from_bytes(&parts, data.clone()));
        }
        Torrent::from_bytes(&b.build().unwrap()).unwrap()
    }

    fn own(t: &Torrent) -> Layout {
        t.info.files.iter().map(|f| f.path.clone()).collect()
    }

    fn laid_out(t: &Torrent, choice: TopFolder) -> Option<Vec<String>> {
        let files = &t.info.files;
        let layout = layout(choice, &own(t), files)?;
        Some(
            layout
                .iter()
                .zip(files)
                .filter(|(_, f)| !f.is_pad())
                .map(|(p, _)| p.join("/"))
                .collect(),
        )
    }

    #[test]
    fn a_folder_is_left_out_once() {
        let t = torrent(
            "Show",
            &[("Show/a.mkv", vec![1; 9]), ("b.nfo", vec![2; 9])],
            Version::V1,
        );
        assert_eq!(laid_out(&t, TopFolder::AsIs), None);
        assert_eq!(laid_out(&t, TopFolder::Always), None, "it has one");
        let mut never = laid_out(&t, TopFolder::Never).unwrap();
        never.sort();
        assert_eq!(never, ["Show/a.mkv", "b.nfo"]);
    }

    #[test]
    fn a_single_file_gets_a_folder() {
        for (name, folder) in [
            ("Movie.2024.mkv", "Movie.2024"),
            ("README", "README"),
            (".profile", ".profile"),
            ("a. .mkv", "a"),
        ] {
            let t = single(name);
            assert_eq!(own(&t), [[name.to_owned()]]);
            assert_eq!(
                laid_out(&t, TopFolder::Always).unwrap(),
                [format!("{folder}/{name}")]
            );
            assert_eq!(laid_out(&t, TopFolder::Never), None, "it has none");
        }
    }

    #[test]
    fn only_its_own_data_may_be_there() {
        for version in [Version::V1, Version::V2, Version::Hybrid] {
            let dir = tempfile::tempdir().unwrap();
            let save = dir.path();
            let t = torrent(
                "Show",
                &[
                    ("a.mkv", vec![1; 100_000]),
                    ("empty", Vec::new()),
                    ("notes.txt", vec![2; 700]),
                ],
                version,
            );
            let layout = layout(TopFolder::Never, &own(&t), &t.info.files).unwrap();
            let places = Core::places(save, &layout);
            let at = |name: &str| (0..places.len()).find(|&i| places[i].ends_with(name));
            assert_eq!(clash(&t, save, &places), None, "nothing there");

            std::fs::write(save.join("a.mkv"), vec![1; 100_000]).unwrap();
            std::fs::write(save.join("notes.txt"), vec![2; 700]).unwrap();
            std::fs::write(save.join("empty"), b"").unwrap();
            assert_eq!(clash(&t, save, &places), None, "{version:?}: all its own");

            // Too small to hold a piece: in a v1 torrent only its neighbours can tell.
            std::fs::write(save.join("notes.txt"), vec![3; 700]).unwrap();
            assert_eq!(clash(&t, save, &places), at("notes.txt"), "{version:?}");
            std::fs::write(save.join("notes.txt"), vec![2; 700]).unwrap();

            std::fs::write(save.join("empty"), b"not").unwrap();
            assert_eq!(clash(&t, save, &places), at("empty"));
            std::fs::write(save.join("empty"), b"").unwrap();

            for other in [vec![9; 100_000], vec![1; 100_001], vec![9; 5]] {
                std::fs::write(save.join("a.mkv"), other).unwrap();
                assert_eq!(clash(&t, save, &places), at("a.mkv"));
            }
            std::fs::remove_file(save.join("a.mkv")).unwrap();
            std::fs::create_dir(save.join("a.mkv")).unwrap();
            assert_eq!(clash(&t, save, &places), at("a.mkv"), "a folder");
        }
    }

    #[test]
    fn a_file_where_the_folder_goes_is_a_clash() {
        let dir = tempfile::tempdir().unwrap();
        let t = single("README");
        let layout = layout(TopFolder::Always, &own(&t), &t.info.files).unwrap();
        let places = Core::places(dir.path(), &layout);
        assert_eq!(clash(&t, dir.path(), &places), None);
        std::fs::write(dir.path().join("README"), b"mine").unwrap();
        assert_eq!(clash(&t, dir.path(), &places), Some(0));
    }

    fn single(name: &str) -> Torrent {
        let bytes = TorrentBuilder::new(name, Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![1; 9]))
            .build()
            .unwrap();
        Torrent::from_bytes(&bytes).unwrap()
    }
}
