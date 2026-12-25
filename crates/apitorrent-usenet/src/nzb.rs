//! NZB files: which articles make up which files.

use apitorrent_text::{Text, text};
use std::borrow::Cow;

use apitorrent_metainfo::sanitize;
use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesRef, BytesStart, Event};

use crate::download::MAX_PIECE;

/// The longest message id. RFC 3977 allows 250 bytes; a command line holds 512.
const MAX_ID: usize = 480;

/// Why a file isn't an NZB file we can use.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum NzbError {
    NotNzb,
    Damaged(String),
    Empty,
}

impl NzbError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotNzb => text!("this isn't an NZB file"),
            Self::Damaged(why) => text!("the NZB file is damaged"; why),
            Self::Empty => text!("the NZB file lists no articles"),
        }
    }
}

apitorrent_text::told!(NzbError);

/// What an NZB file describes: one post, usually of several files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nzb {
    /// The name in its head.
    pub title: Option<String>,
    /// The password of the archives in it.
    pub password: Option<String>,
    pub category: Option<String>,
    /// Never empty, and none is without segments.
    pub files: Vec<NzbFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NzbFile {
    pub subject: String,
    /// When it was posted, in seconds since 1970.
    pub posted: Option<i64>,
    /// In order, each number once.
    pub segments: Vec<Segment>,
}

/// One article.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// From 1.
    pub number: u32,
    /// About how much there is to download. As posted, so a little more than what it decodes
    /// to, and only as true as the NZB file is.
    pub bytes: u64,
    /// Without its angle brackets. Safe to put in a command.
    pub id: String,
}

impl Nzb {
    pub fn parse(raw: &[u8]) -> Result<Self, NzbError> {
        let text = decode(raw);
        let mut reader = Reader::from_str(&text);
        let mut nzb = Self::default();
        // The names of the open elements. The reader checks that they close in order.
        let mut open: Vec<String> = Vec::new();
        let mut file = NzbFile::default();
        let mut segment: Option<(u32, u64)> = None;
        let mut meta = String::new();
        let mut content = String::new();
        let mut seen = false;
        loop {
            let event = reader.read_event().map_err(|e| {
                if seen {
                    NzbError::Damaged(e.to_string())
                } else {
                    NzbError::NotNzb
                }
            })?;
            match event {
                Event::Start(e) => {
                    let name = e.local_name().as_ref().to_ascii_lowercase();
                    if open.is_empty() {
                        if name != "nzb" {
                            return Err(NzbError::NotNzb);
                        }
                        seen = true;
                    }
                    content.clear();
                    match name.as_str() {
                        "file" => {
                            file = NzbFile {
                                subject: attribute(&e, "subject").unwrap_or_default(),
                                posted: attribute(&e, "date").and_then(|d| d.trim().parse().ok()),
                                segments: Vec::new(),
                            }
                        }
                        "segment" => segment = Some(place(&e)?),
                        "meta" => meta = attribute(&e, "type").unwrap_or_default(),
                        _ => {}
                    }
                    open.push(name);
                }
                Event::End(_) => {
                    match open.pop().as_deref() {
                        Some("file") if !file.segments.is_empty() => {
                            let mut done = std::mem::take(&mut file);
                            // Stable, so of two with one number the first stays.
                            done.segments.sort_by_key(|s| s.number);
                            done.segments.dedup_by_key(|s| s.number);
                            nzb.files.push(done);
                        }
                        Some("segment") => {
                            if let Some((number, bytes)) = segment.take() {
                                file.segments.push(Segment {
                                    number,
                                    bytes,
                                    id: message_id(&content)?,
                                });
                            }
                        }
                        Some("meta") => nzb.describe(&meta, content.trim()),
                        _ => {}
                    }
                    content.clear();
                }
                Event::Text(t) => content.push_str(&t.xml10_content()),
                Event::CData(t) => content.push_str(&t.xml10_content()),
                Event::GeneralRef(r) => push_reference(&mut content, &r),
                Event::Eof if !seen => return Err(NzbError::NotNzb),
                Event::Eof if !open.is_empty() => {
                    return Err(NzbError::Damaged("it ends in the middle".into()));
                }
                Event::Eof if nzb.files.is_empty() => return Err(NzbError::Empty),
                Event::Eof => return Ok(nzb),
                _ => {}
            }
        }
    }

    /// About how much there is to download.
    pub fn bytes(&self) -> u64 {
        self.files
            .iter()
            .fold(0, |sum, f| sum.saturating_add(f.bytes()))
    }

    /// More than its files can have together, once decoded.
    pub fn most_bytes(&self) -> u64 {
        self.files
            .iter()
            .fold(0, |sum, f| sum.saturating_add(f.most_bytes()))
    }

    fn describe(&mut self, what: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        let place = match what.to_ascii_lowercase().as_str() {
            "title" | "name" => &mut self.title,
            "password" => &mut self.password,
            "category" => &mut self.category,
            _ => return,
        };
        place.get_or_insert_with(|| value.to_owned());
    }
}

impl NzbFile {
    /// About how much there is to download.
    pub fn bytes(&self) -> u64 {
        self.segments
            .iter()
            .fold(0, |sum, s| sum.saturating_add(s.bytes))
    }

    /// More than it can have, once decoded. Encoded it is longer, but not every NZB file is
    /// that exact, and some don't say.
    pub fn most_bytes(&self) -> u64 {
        if self.segments.iter().any(|s| s.bytes == 0) {
            return MAX_PIECE.saturating_mul(self.segments.len() as u64);
        }
        self.bytes().saturating_mul(2).saturating_add(1 << 20)
    }

    /// Whether this holds PAR2 blocks to repair the others with, as `name.vol03+4.par2` does.
    /// They are only needed when something is missing.
    pub fn is_recovery_volume(&self) -> bool {
        self.recovery_blocks().is_some()
    }

    /// How many blocks its name says it has, if it is a recovery volume: `vol03+4` has 4, and
    /// so has `vol03-06`.
    pub fn recovery_blocks(&self) -> Option<u64> {
        let name = self.name()?.to_ascii_lowercase();
        let (_, volume) = name.strip_suffix(".par2")?.rsplit_once(".vol")?;
        let number = |n: &str| {
            let digits = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| n.parse().unwrap_or(u64::MAX))
        };
        if let Some((from, count)) = volume.split_once('+') {
            number(from)?;
            return number(count);
        }
        let (from, to) = volume.split_once('-')?;
        Some(number(to)?.saturating_sub(number(from)?).saturating_add(1))
    }

    /// The file name in the subject, by custom in quotes, as one safe path component. `None`
    /// when there is none: then only the articles say.
    pub fn name(&self) -> Option<String> {
        // Every second piece is between quotes, but for a last one that never closes.
        let pairs = self.subject.matches('"').count() / 2;
        let mut quoted = self.subject.split('"').skip(1).step_by(2).take(pairs);
        let name = quoted
            .find(|q| !q.trim().is_empty())
            .or_else(|| self.subject.split_whitespace().rfind(|w| has_ending(w)))?;
        Some(safe_name(name))
    }
}

/// Whether a file that begins with `head` could be an NZB file.
pub fn looks_like_nzb(head: &[u8]) -> bool {
    let head = decode(head).to_ascii_lowercase();
    head.trim_start().starts_with('<') && (head.contains("<nzb") || head.contains("!doctype nzb"))
}

/// One safe path component from a name that may be a whole path.
pub fn safe_name(name: &str) -> String {
    let last = name.trim().rsplit(['/', '\\']).find(|p| !p.is_empty());
    sanitize::component(last.unwrap_or_default().as_bytes())
}

/// Whether a word looks like `name.ext`.
fn has_ending(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(stem, ending)| {
        !stem.is_empty()
            && (2..=5).contains(&ending.len())
            && ending.bytes().all(|b| b.is_ascii_alphanumeric())
            && ending.bytes().any(|b| b.is_ascii_alphabetic())
    })
}

/// The text of the file: as its byte order mark or its XML declaration says, else UTF-8,
/// else Windows-1252.
fn decode(raw: &[u8]) -> Cow<'_, str> {
    if let Some((encoding, mark)) = encoding_rs::Encoding::for_bom(raw) {
        return encoding.decode_without_bom_handling(&raw[mark..]).0;
    }
    let declared = raw
        .strip_prefix(b"<?xml")
        .and_then(|rest| Some(&rest[..memchr::memmem::find(rest, b"?>")?]))
        .and_then(|head| {
            let at = memchr::memmem::find(head, b"encoding")?;
            let mut parts = head[at..].split(|b| matches!(b, b'"' | b'\''));
            encoding_rs::Encoding::for_label(parts.nth(1)?)
        });
    match declared {
        // Many say one thing and are the other, so UTF-8 goes first in any case.
        Some(encoding) if std::str::from_utf8(raw).is_err() => {
            encoding.decode_without_bom_handling(raw).0
        }
        _ => crate::text(raw),
    }
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    let mut attributes = element.attributes();
    let found = attributes
        .with_checks(false)
        .flatten()
        .find(|a| a.key.local_name().as_ref().eq_ignore_ascii_case(name))?;
    Some(match found.normalized_value(XmlVersion::Implicit1_0) {
        Ok(value) => value.into_owned(),
        // An entity nobody declared. The rest of it is still good.
        Err(_) => found.value.clone().into_owned(),
    })
}

/// The number and the size of a segment.
fn place(element: &BytesStart<'_>) -> Result<(u32, u64), NzbError> {
    let number = attribute(element, "number")
        .and_then(|n| n.trim().parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| NzbError::Damaged("an article has no number".into()))?;
    let bytes = attribute(element, "bytes").and_then(|b| b.trim().parse().ok());
    Ok((number, bytes.unwrap_or(0)))
}

/// A message id that can be put in a command: one that could end the line, or add a word to
/// it, would let an NZB file give the news server commands of its own.
fn message_id(text: &str) -> Result<String, NzbError> {
    let id = text.trim();
    let id = id.strip_prefix('<').unwrap_or(id);
    let id = id.strip_suffix('>').unwrap_or(id);
    let fine = |b: u8| b.is_ascii_graphic() && !matches!(b, b'<' | b'>');
    if id.is_empty() || id.len() > MAX_ID || !id.bytes().all(fine) {
        return Err(NzbError::Damaged("an article has no usable id".into()));
    }
    Ok(id.to_owned())
}

fn push_reference(content: &mut String, reference: &BytesRef<'_>) {
    if let Ok(Some(c)) = reference.resolve_char_ref() {
        content.push(c);
        return;
    }
    let name = reference.xml10_content();
    match name.as_ref() {
        "lt" => content.push('<'),
        "gt" => content.push('>'),
        "amp" => content.push('&'),
        "quot" => content.push('"'),
        "apos" => content.push('\''),
        // Unknown: as written.
        name => {
            content.push('&');
            content.push_str(name);
            content.push(';');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POST: &str = r#"<?xml version="1.0" encoding="iso-8859-1" ?>
<!DOCTYPE nzb PUBLIC "-//newzBin//DTD NZB 1.1//EN" "http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd">
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
 <head>
  <meta type="title">Big Buck Bunny &amp; friends</meta>
  <meta type="password">an example</meta>
  <meta type="tag">HD</meta>
 </head>
 <!-- a comment -->
 <file poster="Joe &lt;joe@example.com&gt;" date="1071674882" subject="[1/2] - &quot;bunny.part1.rar&quot; yEnc (1/2)">
  <groups><group>alt.binaries.test</group></groups>
  <segments>
   <segment bytes="4501" number="2">two$1@news.example.com</segment>
   <segment bytes="102394" number="1">one&amp;1@news.example.com</segment>
   <segment bytes="5" number="1">again@news.example.com</segment>
  </segments>
 </file>
 <file subject="bunny.nfo (1/1)"><segments>
   <segment number="1">&lt;nfo@news.example.com&gt;</segment>
 </segments></file>
 <file subject="nothing"><segments/></file>
</nzb>"#;

    #[test]
    fn reads_a_post() {
        let nzb = Nzb::parse(POST.as_bytes()).unwrap();
        assert_eq!(nzb.title.as_deref(), Some("Big Buck Bunny & friends"));
        assert_eq!(nzb.password.as_deref(), Some("an example"));
        assert_eq!(nzb.category, None);
        assert_eq!(nzb.files.len(), 2, "one without articles is left out");
        let (first, second) = (&nzb.files[0], &nzb.files[1]);
        assert_eq!(first.name().as_deref(), Some("bunny.part1.rar"));
        assert_eq!(first.posted, Some(1_071_674_882));
        let ids: Vec<_> = first.segments.iter().map(|s| (s.number, &*s.id)).collect();
        assert_eq!(
            ids,
            [(1, "one&1@news.example.com"), (2, "two$1@news.example.com")]
        );
        assert_eq!(second.name().as_deref(), Some("bunny.nfo"));
        assert_eq!(second.segments[0].id, "nfo@news.example.com");
        assert_eq!(nzb.bytes(), 102_394 + 4501);
    }

    /// An NZB file of one article.
    fn one(subject: &str, number: &str, id: &str) -> String {
        format!(
            "<nzb><file subject=\"{subject}\"><segments>\
             <segment number=\"{number}\">{id}</segment></segments></file></nzb>"
        )
    }

    #[test]
    fn an_id_cant_carry_a_command() {
        for id in [
            "a@b&#13;&#10;QUIT",
            "a@b\r\nPOST",
            "a b@c",
            "a@b&gt; x",
            "a@b&gt;&lt;c",
            "é@b",
            "",
            &"x".repeat(481),
        ] {
            let nzb = Nzb::parse(one("a", "1", id).as_bytes());
            assert!(matches!(nzb, Err(NzbError::Damaged(_))), "{id:?}: {nzb:?}");
        }
    }

    #[test]
    fn says_what_is_wrong() {
        let parse = |s: &str| Nzb::parse(s.as_bytes()).unwrap_err();
        assert_eq!(parse(""), NzbError::NotNzb);
        assert_eq!(parse("d8:announce"), NzbError::NotNzb);
        assert_eq!(parse("<html><body/></html>"), NzbError::NotNzb);
        assert_eq!(parse("<nzb></nzb>"), NzbError::Empty);
        assert!(matches!(parse("<nzb><file>"), NzbError::Damaged(_)));
        assert!(matches!(parse("<nzb></file>"), NzbError::Damaged(_)));
        for number in ["", "0", "-1", "x", "99999999999"] {
            let damaged = parse(&one("a", number, "a@b"));
            assert!(matches!(damaged, NzbError::Damaged(_)), "{number}");
        }
    }

    #[test]
    fn reads_other_encodings() {
        let subject = |raw: &[u8]| Nzb::parse(raw).unwrap().files[0].subject.clone();
        let text = one("na\u{ef}ve", "1", "a@b");
        assert_eq!(subject(text.as_bytes()), "naïve");
        let latin: Vec<u8> = text.chars().map(|c| u8::try_from(c).unwrap()).collect();
        assert_eq!(subject(&latin), "naïve");
        // Says Latin-1 and is UTF-8.
        let wrong = format!("<?xml version='1.0' encoding='iso-8859-1'?>{text}");
        assert_eq!(subject(wrong.as_bytes()), "naïve");
        let mut wide = vec![0xff, 0xfe];
        wide.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(subject(&wide), "naïve");
    }

    #[test]
    fn finds_the_name() {
        let name = |subject: &str| {
            let file = NzbFile {
                subject: subject.into(),
                ..NzbFile::default()
            };
            file.name()
        };
        assert_eq!(name(r#"x "a b.rar" (1/9)"#).as_deref(), Some("a b.rar"));
        assert_eq!(name(r#""" "c.r00""#).as_deref(), Some("c.r00"));
        assert_eq!(
            name("[01/10] file.vol3+4.par2 yEnc (1/2)").as_deref(),
            Some("file.vol3+4.par2")
        );
        assert_eq!(name(r#"an "open quote"#), None);
        assert_eq!(name("version 1.5 (1/2)"), None);
        assert_eq!(name(r#""..\..\evil.exe""#).as_deref(), Some("evil.exe"));
        assert_eq!(name(r#""/etc/passwd""#).as_deref(), Some("passwd"));
        let up = name(r#""..""#).unwrap();
        assert!(up != ".." && !up.is_empty(), "{up}");
    }

    #[test]
    fn knows_recovery_volumes() {
        let is = |name: &str| {
            let file = NzbFile {
                subject: format!("\"{name}\" (1/1)"),
                ..NzbFile::default()
            };
            file.is_recovery_volume()
        };
        assert!(is("a.vol000+01.par2"));
        assert!(is("A.VOL3-7.PAR2"));
        assert!(!is("a.par2"));
        assert!(!is("a.vol1.par2"));
        assert!(!is("a.vol0+1.rar"));
    }

    #[test]
    fn knows_an_nzb_file_by_its_beginning() {
        assert!(looks_like_nzb(&POST.as_bytes()[..100]));
        assert!(looks_like_nzb(b"\xef\xbb\xbf<nzb xmlns=\"\">"));
        assert!(!looks_like_nzb(b"<html><p>Get an <nzb>"[..10].as_ref()));
        assert!(!looks_like_nzb(b"d8:announce"));
        assert!(!looks_like_nzb(b""));
    }

    proptest::proptest! {
        #[test]
        fn never_panics(raw in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let _ = Nzb::parse(&raw);
            let mut some = b"<nzb><file subject=\"".to_vec();
            some.extend(&raw);
            let _ = Nzb::parse(&some);
        }
    }
}
