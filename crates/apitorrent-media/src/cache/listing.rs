//! What is in a server's folders while it can't be asked: the films that are here whole, in the
//! folders they are in there.

use std::collections::HashSet;

use apitorrent_types::media::{MediaEntry, MediaKind};

use crate::natural::natural;

/// A file that is here whole.
#[derive(Debug, Clone)]
pub(super) struct Kept {
    pub entry: MediaEntry,
    /// The folders it is in, the nearest first.
    pub folders: Vec<MediaEntry>,
}

/// What a folder of the server whose own folder is `top` has: folders first, then files, each by
/// title.
pub(super) fn children(kept: &[Kept], top: &str, folder: &str) -> Vec<MediaEntry> {
    let mut all = within(kept, top, folder);
    all.sort_by_cached_key(|e| (e.kind != MediaKind::Folder, natural(&e.title)));
    for e in all.iter_mut().filter(|e| e.kind == MediaKind::Folder) {
        count(e, kept, top);
    }
    all
}

/// A folder that something here is in.
pub(super) fn folder(kept: &[Kept], top: &str, id: &str) -> Option<MediaEntry> {
    let mut all = kept.iter().flat_map(|k| &k.folders);
    let mut found = all.find(|f| f.id == id)?.clone();
    count(&mut found, kept, top);
    Some(found)
}

fn count(folder: &mut MediaEntry, kept: &[Kept], top: &str) {
    let within = within(kept, top, &folder.id).len();
    folder.entries = Some(u32::try_from(within).unwrap_or(u32::MAX));
}

fn within(kept: &[Kept], top: &str, folder: &str) -> Vec<MediaEntry> {
    let is_here = |id: &str| kept.iter().any(|k| k.entry.id == id);
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for k in kept.iter().filter(|k| k.entry.kind != MediaKind::Subtitle) {
        let within = |e: &MediaEntry| e.parent.as_deref() == Some(folder);
        // Its folders couldn't be asked for before the server went away.
        let lost = folder == top && k.folders.is_empty();
        if within(&k.entry) || lost {
            let mut e = k.entry.clone();
            e.subtitles.retain(|s| is_here(&s.id));
            all.push(e);
        } else if let Some(f) = k.folders.iter().find(|f| within(f))
            && seen.insert(&f.id)
        {
            all.push(f.clone());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use apitorrent_types::media::MediaSubtitle;

    use super::*;

    fn entry(id: &str, parent: &str, kind: MediaKind) -> MediaEntry {
        MediaEntry {
            id: id.into(),
            parent: Some(parent.into()),
            title: format!("Title {id}"),
            kind,
            entries: (kind == MediaKind::Folder).then_some(99),
            ending: None,
            name: None,
            size: None,
            added_at: None,
            subtitles: Vec::new(),
            cover: None,
        }
    }

    #[test]
    fn only_what_is_here_is_listed() {
        let films = entry("films", "top", MediaKind::Folder);
        let alps = entry("alps", "films", MediaKind::Folder);
        let mut film = entry("f10", "alps", MediaKind::Video);
        let subtitles = |id: &str| MediaSubtitle {
            id: id.into(),
            ending: "srt".into(),
            name: None,
        };
        film.subtitles = vec![subtitles("s1"), subtitles("s2")];
        let folders = vec![alps, films];
        let kept = |entry, folders: &[MediaEntry]| Kept {
            entry,
            folders: folders.to_vec(),
        };
        let kept = [
            kept(film, &folders),
            kept(entry("f9", "alps", MediaKind::Video), &folders),
            kept(entry("s1", "alps", MediaKind::Subtitle), &folders),
            kept(entry("lost", "elsewhere", MediaKind::Video), &[]),
        ];
        let ids = |folder: &str| {
            let all = children(&kept, "top", folder);
            all.into_iter()
                .map(|e| (e.id, e.entries))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids("top"),
            [("films".to_owned(), Some(1)), ("lost".to_owned(), None)]
        );
        assert_eq!(ids("films"), [("alps".to_owned(), Some(2))]);
        // By number, as online.
        assert_eq!(
            ids("alps"),
            [("f9".to_owned(), None), ("f10".to_owned(), None)]
        );
        assert_eq!(ids("nowhere"), []);
        let film = &children(&kept, "top", "alps")[1];
        assert_eq!(film.subtitles.len(), 1, "the other isn't here");
        assert_eq!(folder(&kept, "top", "alps").unwrap().entries, Some(2));
        assert!(folder(&kept, "top", "f9").is_none());
    }
}
