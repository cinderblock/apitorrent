//! DIDL-Lite: how folders and media are listed.

use std::fmt::Write as _;

use crate::media::Type;
use crate::xml::escape;

/// A folder or a piece of media, as players see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub id: String,
    /// `-1` for the root.
    pub parent: String,
    pub title: String,
    pub what: What,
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
    },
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
                "><dc:title>{title}</dc:title><upnp:class>{FOLDER}</upnp:class></container>"
            )
        }
        What::Item {
            media,
            url,
            size,
            date,
            subtitles,
        } => {
            write!(
                out,
                r#"<item id="{id}" parentID="{parent}" restricted="1"><dc:title>{title}</dc:title>"#
            )?;
            write!(out, "<upnp:class>{}</upnp:class>", media.kind.class())?;
            if let Some(date) = date.filter(|_| filter.has("dc:date")).and_then(day) {
                write!(out, "<dc:date>{date}</dc:date>")?;
            }
            if filter.has("res") {
                let size = size.map_or(String::new(), |n| format!(r#" size="{n}""#));
                write!(
                    out,
                    r#"<res protocolInfo="http-get:*:{}:{}"{size}>{}</res>"#,
                    media.mime,
                    media.kind.features(),
                    escape(url)
                )?;
                for s in subtitles {
                    write!(
                        out,
                        r#"<res protocolInfo="http-get:*:{}:*">{}</res>"#,
                        s.media.mime,
                        escape(&s.url)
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
    fn a_folder() {
        let folder = Object {
            id: "0".into(),
            parent: "-1".into(),
            title: "apitorrent".into(),
            what: What::Folder { children: Some(2) },
        };
        let xml = write(&[folder], &Filter::parse("*"));
        assert!(xml.contains(
            r#"<container id="0" parentID="-1" restricted="1" searchable="1" childCount="2">"#
        ));
    }
}
