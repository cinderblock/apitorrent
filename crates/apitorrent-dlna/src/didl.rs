//! DIDL-Lite: how folders and media are listed.

use std::fmt::Write as _;

use crate::media::{CONVERTED, Kind, MP4, Type};
use crate::xml::escape;

/// A folder or a piece of media, as players see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub id: String,
    /// `-1` for the root.
    pub parent: String,
    pub title: String,
    pub cover: Option<Cover>,
    pub what: What,
}

/// Where the picture of an object is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub url: String,
    /// It again, at most 160 pixels wide and high. With one, the other is at most 1024 by 768,
    /// and both are JPEGs.
    pub small: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Folder {
        /// How many objects are in it, when that is known.
        children: Option<u32>,
    },
    Item {
        media: Type,
        url: String,
        size: Option<u64>,
        /// Milliseconds since 1970.
        date: Option<i64>,
        subtitles: Vec<Subtitle>,
        mp4: Option<Converted>,
    },
}

/// A film as MP4, for players that can't play the file as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    pub url: String,
    /// `None` while nobody knows it.
    pub size: Option<u64>,
    /// It is listed before the file as it is: some players look at no other.
    pub first: bool,
}

/// A film's subtitles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subtitle {
    pub media: Type,
    /// `srt`.
    pub ending: String,
    pub url: String,
}

pub const FOLDER: &str = "object.container.storageFolder";

/// Which properties a player asked for (`Filter`): all, or the ones it names. What an object
/// must have is there either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter(Option<Vec<String>>);

impl Filter {
    pub fn parse(text: &str) -> Self {
        let names: Vec<String> = text.split(',').map(|n| n.trim().to_owned()).collect();
        Self((!names.iter().any(|n| n == "*")).then_some(names))
    }

    fn has(&self, name: &str) -> bool {
        self.0.as_ref().is_none_or(|names| {
            names.iter().any(|n| {
                // `res@size` asks for `res` too.
                n == name || n.strip_prefix(name).is_some_and(|r| r.starts_with('@'))
            })
        })
    }
}

/// The document that lists `objects`.
pub fn write(objects: &[Object], filter: &Filter) -> String {
    let mut out = String::from(concat!(
        r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/""#,
        r#" xmlns:dc="http://purl.org/dc/elements/1.1/""#,
        r#" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/""#,
        r#" xmlns:dlna="urn:schemas-dlna-org:metadata-1-0/""#,
        r#" xmlns:sec="http://www.sec.co.kr/">"#,
    ));
    for o in objects {
        object(&mut out, o, filter).expect("writing to a string works");
    }
    out.push_str("</DIDL-Lite>");
    out
}

fn object(out: &mut String, o: &Object, filter: &Filter) -> std::fmt::Result {
    let (id, parent, title) = (escape(&o.id), escape(&o.parent), escape(&o.title));
    match &o.what {
        What::Folder { children } => {
            write!(
                out,
                r#"<container id="{id}" parentID="{parent}" restricted="1" searchable="1""#
            )?;
            if let Some(n) = children {
                write!(out, r#" childCount="{n}""#)?;
            }
            write!(
                out,
                "><dc:title>{title}</dc:title><upnp:class>{FOLDER}</upnp:class>"
            )?;
            cover(out, o, filter)?;
            out.push_str("</container>");
            Ok(())
        }
        What::Item {
            media,
            url,
            size,
            date,
            subtitles,
            mp4,
        } => {
            write!(
                out,
                r#"<item id="{id}" parentID="{parent}" restricted="1"><dc:title>{title}</dc:title>"#
            )?;
            write!(out, "<upnp:class>{}</upnp:class>", media.kind.class())?;
            if let Some(date) = date.filter(|_| filter.has("dc:date")).and_then(day) {
                write!(out, "<dc:date>{date}</dc:date>")?;
            }
            cover(out, o, filter)?;
            if filter.has("res") {
                let first = mp4.iter().filter(|m| m.first);
                let last = mp4.iter().filter(|m| !m.first);
                let of = |m: &Converted| (MP4.mime, CONVERTED, m.size, escape(&m.url));
                let original = (media.mime, media.kind.features(), *size, escape(url));
                for (mime, features, size, url) in
                    first.map(of).chain([original]).chain(last.map(of))
                {
                    let size = size.map_or(String::new(), |n| format!(r#" size="{n}""#));
                    write!(
                        out,
                        r#"<res protocolInfo="http-get:*:{mime}:{features}"{size}>{url}</res>"#
                    )?;
                }
                for s in subtitles {
                    write!(
                        out,
                        r#"<res protocolInfo="http-get:*:{}:*">{}</res>"#,
                        s.media.mime,
                        escape(&s.url)
                    )?;
                }
                // Some players look for a film's picture here.
                let small = o.cover.as_ref().and_then(|c| c.small.as_ref());
                if let Some(url) = small.filter(|_| media.kind == Kind::Video) {
                    write!(
                        out,
                        r#"<res protocolInfo="http-get:*:image/jpeg:DLNA.ORG_PN=JPEG_TN;{}">{}</res>"#,
                        Kind::Image.features(),
                        escape(url)
                    )?;
                }
            }
            // Samsung's own way to name subtitles.
            if let Some(s) = subtitles.first() {
                let (ending, url) = (escape(&s.ending), escape(&s.url));
                for name in ["sec:CaptionInfoEx", "sec:CaptionInfo"] {
                    if filter.has(name) {
                        write!(out, r#"<{name} sec:type="{ending}">{url}</{name}>"#)?;
                    }
                }
            }
            out.push_str("</item>");
            Ok(())
        }
    }
}

/// The picture, the larger one first: many players take the first they see.
fn cover(out: &mut String, o: &Object, filter: &Filter) -> std::fmt::Result {
    const NAME: &str = "upnp:albumArtURI";
    let Some(c) = o.cover.as_ref().filter(|_| filter.has(NAME)) else {
        return Ok(());
    };
    let url = escape(&c.url);
    let Some(small) = &c.small else {
        return write!(out, "<{NAME}>{url}</{NAME}>");
    };
    for (profile, url) in [("JPEG_MED", url), ("JPEG_TN", escape(small))] {
        write!(out, r#"<{NAME} dlna:profileID="{profile}">{url}</{NAME}>"#)?;
    }
    Ok(())
}

/// `2026-12-23`, in UTC.
fn day(ms: i64) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(at.strftime("%Y-%m-%d").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_type;

    fn film() -> Object {
        Object {
            id: "a.b".into(),
            parent: "a".into(),
            title: "Tom & <Jerry>".into(),
            cover: None,
            what: What::Item {
                media: media_type("mkv").unwrap(),
                url: "http://10.0.0.2:8743/media/a.b/file.mkv".into(),
                size: Some(7),
                date: Some(1_798_000_000_000),
                subtitles: vec![Subtitle {
                    media: media_type("srt").unwrap(),
                    ending: "srt".into(),
                    url: "http://10.0.0.2:8743/media/a.c/file.srt".into(),
                }],
                mp4: None,
            },
        }
    }

    #[test]
    fn a_film_with_subtitles() {
        let xml = write(&[film()], &Filter::parse("*"));
        assert!(xml.contains("<dc:title>Tom &amp; &lt;Jerry&gt;</dc:title>"));
        assert!(xml.contains("<dc:date>2026-12-23</dc:date>"), "{xml}");
        assert!(xml.contains(r#"protocolInfo="http-get:*:video/x-matroska:DLNA.ORG_OP=01"#));
        assert!(xml.contains(r#"size="7">http://10.0.0.2:8743/media/a.b/file.mkv</res>"#));
        assert!(xml.contains(r#"<sec:CaptionInfoEx sec:type="srt">"#));
    }

    #[test]
    fn a_film_as_mp4_too() {
        let places = |first, size| {
            let mut film = film();
            if let What::Item { mp4, .. } = &mut film.what {
                *mp4 = Some(Converted {
                    url: "http://10.0.0.2:8743/mp4/a.b/file.mp4".into(),
                    size,
                    first,
                });
            }
            let xml = write(&[film], &Filter::parse("*"));
            let place = |what: &str| xml.find(what).unwrap_or_else(|| panic!("{what}: {xml}"));
            assert!(xml.contains("http-get:*:video/mp4:DLNA.ORG_OP=01;DLNA.ORG_CI=1;"));
            assert_eq!(
                xml.contains(r#"size="8">http://10.0.0.2:8743/mp4/"#),
                size.is_some()
            );
            (
                place("/mp4/a.b/"),
                place("/media/a.b/"),
                place("/media/a.c/"),
            )
        };
        let (mp4, mkv, subtitles) = places(false, None);
        assert!(mkv < mp4 && mp4 < subtitles);
        let (mp4, mkv, subtitles) = places(true, Some(8));
        assert!(mp4 < mkv && mkv < subtitles);
    }

    #[test]
    fn only_what_was_asked_for() {
        let xml = write(&[film()], &Filter::parse("dc:title,res@size"));
        assert!(xml.contains("<res "));
        assert!(!xml.contains("dc:date>"));
        assert!(!xml.contains("CaptionInfo"));
        let xml = write(&[film()], &Filter::parse("dc:title"));
        assert!(!xml.contains("<res "));
        assert!(xml.contains("<upnp:class>object.item.videoItem</upnp:class>"));
    }

    #[test]
    fn covers() {
        let mut film = film();
        let url = |size: &str| format!("http://10.0.0.2:8743/cover/{size}/a.b/x.jpg");
        film.cover = Some(Cover {
            url: url("large"),
            small: Some(url("small")),
        });
        let xml = write(std::slice::from_ref(&film), &Filter::parse("*"));
        let large = r#"<upnp:albumArtURI dlna:profileID="JPEG_MED">http://10.0.0.2:8743/cover/large/a.b/x.jpg</upnp:albumArtURI>"#;
        let small = large
            .replace("JPEG_MED", "JPEG_TN")
            .replace("large", "small");
        assert!(xml.contains(&format!("{large}{small}")), "{xml}");
        assert!(xml.contains("DLNA.ORG_PN=JPEG_TN;"));
        let xml = write(std::slice::from_ref(&film), &Filter::parse("res"));
        assert!(!xml.contains("albumArtURI"));
        // One of any size, on a folder too.
        film.cover = Some(Cover {
            url: url("large"),
            small: None,
        });
        film.what = What::Folder { children: None };
        let xml = write(&[film], &Filter::parse("upnp:albumArtURI@dlna:profileID"));
        assert!(xml.contains("<upnp:albumArtURI>http://"), "{xml}");
    }

    #[test]
    fn a_folder() {
        let folder = Object {
            id: "0".into(),
            parent: "-1".into(),
            title: "apitorrent".into(),
            cover: None,
            what: What::Folder { children: Some(2) },
        };
        let xml = write(&[folder], &Filter::parse("*"));
        assert!(xml.contains(
            r#"<container id="0" parentID="-1" restricted="1" searchable="1" childCount="2">"#
        ));
    }
}
