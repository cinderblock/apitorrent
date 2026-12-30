//! What files are called in their addresses.
//!
//! `/media/<id>/<name>`: the id alone says which file it is. The name is the file's own, because
//! players show it, remember films by it, and go by its ending. Some also look for subtitles where
//! they would be on a disk, next to the film with only the ending changed. So the subtitles of a
//! film are at its address too, under their own names and under the film's. Nothing else is.

use apitorrent_types::media::{MediaEntry, MediaSubtitle};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// All but what never means anything in an address (RFC 3986, 2.3). Some players are strict.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// What someone asks for by a name next to a file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Asked<'a> {
    Itself,
    Subtitles(&'a MediaSubtitle),
}

pub(crate) fn escaped(name: &str) -> String {
    utf8_percent_encode(name, ESCAPED).to_string()
}

/// What a file is called; its title and ending when its server doesn't say. `None` for a folder.
pub(crate) fn of(e: &MediaEntry) -> Option<String> {
    let ending = e.ending.as_deref()?;
    Some(e.name.clone().unwrap_or_else(|| {
        let title = e
            .title
            .replace(|c: char| c.is_control() || matches!(c, '/' | '\\'), "_");
        format!("{title}.{ending}")
    }))
}

/// What subtitles of a film are called.
pub(crate) fn of_subtitles(film: &MediaEntry, s: &MediaSubtitle) -> String {
    match (&s.name, of(film)) {
        (Some(name), _) => name.clone(),
        (None, Some(film)) => with_ending(&film, &s.ending),
        (None, None) => format!("subtitles.{}", s.ending),
    }
}

/// The name with another ending.
pub(crate) fn with_ending(name: &str, ending: &str) -> String {
    format!("{}.{ending}", stem(name))
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// What `name` is at the address of a file that has `ending` there; `None` when nothing is.
///
/// The file itself goes by its ending alone, so that an address still works after it was renamed.
pub(crate) fn asked<'a>(file: &'a MediaEntry, ending: &str, name: &str) -> Option<Asked<'a>> {
    let (asked, wanted) = name.rsplit_once('.')?;
    if wanted.eq_ignore_ascii_case(ending) {
        return Some(Asked::Itself);
    }
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let mut all = file.subtitles.iter();
    let named = all.find(|s| s.name.as_deref().is_some_and(|n| same(n, name)));
    // A guess is the film's own name. One whose name isn't known can't be told from others.
    let guessed = || {
        let film = file.name.as_deref().map(stem);
        let mut fit = (file.subtitles.iter()).filter(|s| s.ending.eq_ignore_ascii_case(wanted));
        film.is_none_or(|f| same(f, asked))
            .then(|| fit.next())
            .flatten()
    };
    named.or_else(guessed).map(Asked::Subtitles)
}

#[cfg(test)]
mod tests {
    use apitorrent_types::media::MediaKind;

    use super::*;

    fn film(name: Option<&str>, subtitles: &[(&str, Option<&str>)]) -> MediaEntry {
        MediaEntry {
            id: "a.b".into(),
            parent: None,
            title: "Tom / Jerry".into(),
            kind: MediaKind::Video,
            entries: None,
            ending: Some("mkv".into()),
            name: name.map(str::to_owned),
            size: None,
            added_at: None,
            subtitles: (subtitles.iter().zip(1..))
                .map(|((ending, name), n)| MediaSubtitle {
                    id: format!("s{n}"),
                    ending: (*ending).into(),
                    name: name.map(str::to_owned),
                })
                .collect(),
            cover: None,
        }
    }

    #[test]
    fn a_file_has_its_own_name() {
        let own = film(Some("Tom & J\u{e9}rry #1.MKV"), &[]);
        let name = of(&own).unwrap();
        assert_eq!(escaped(&name), "Tom%20%26%20J%C3%A9rry%20%231.MKV");
        assert_eq!(with_ending(&name, "mp4"), "Tom & J\u{e9}rry #1.mp4");
        assert_eq!(escaped("a/../b?c%2f.mkv"), "a%2F..%2Fb%3Fc%252f.mkv");

        // An older server says only the title.
        let old = film(None, &[("srt", None)]);
        assert_eq!(of(&old).unwrap(), "Tom _ Jerry.mkv");
        assert_eq!(of_subtitles(&old, &old.subtitles[0]), "Tom _ Jerry.srt");
        let folder = MediaEntry {
            ending: None,
            ..old
        };
        assert_eq!(of(&folder), None);
    }

    #[test]
    fn subtitles_are_next_to_their_film() {
        let of = |film: &MediaEntry, ending: &str, name: &str| match asked(film, ending, name) {
            None => "nothing".to_owned(),
            Some(Asked::Itself) => "itself".to_owned(),
            Some(Asked::Subtitles(s)) => s.id.clone(),
        };
        let some = [
            ("srt", Some("Film.de.srt")),
            ("srt", Some("2_English.srt")),
            ("ass", Some("Film.ass")),
        ];
        let f = film(Some("Film.mkv"), &some);
        for (name, what) in [
            ("Film.mkv", "itself"),
            // As it was called before.
            ("file.MKV", "itself"),
            ("Film.de.srt", "s1"),
            ("2_english.SRT", "s2"),
            // The first that fits.
            ("Film.srt", "s1"),
            ("film.ass", "s3"),
            ("Film.vtt", "nothing"),
            ("Film.fr.srt", "nothing"),
            ("Other.srt", "nothing"),
            ("Film.jpg", "nothing"),
            ("Film", "nothing"),
            ("Film.mp4", "nothing"),
        ] {
            assert_eq!(of(&f, "mkv", name), what, "{name}");
        }
        // Its MP4 has them too, and isn't the MKV.
        assert_eq!(of(&f, "mp4", "Film.mp4"), "itself");
        assert_eq!(of(&f, "mp4", "Film.srt"), "s1");
        assert_eq!(of(&f, "mp4", "Film.mkv"), "nothing");
        // One that goes by its name comes before one that is guessed.
        let two = [("srt", Some("Film.de.srt")), ("srt", Some("Film.srt"))];
        assert_eq!(of(&film(Some("Film.mkv"), &two), "mkv", "Film.srt"), "s2");
        let old = film(None, &[("srt", None)]);
        assert_eq!(of(&old, "mkv", "Anything.srt"), "s1");
    }
}
