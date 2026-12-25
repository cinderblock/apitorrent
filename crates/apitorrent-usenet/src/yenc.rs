//! yEnc: how files are put in articles. Every byte has 42 added, and the few that would
//! upset a news server are escaped. A header says which part of which file it is, and a
//! trailer how long it is and what its checksum is. See
//! <http://www.yenc.org/yenc-draft.1.3.txt>.

use apitorrent_text::{Text, text};
use memchr::{memchr, memmem};

/// Why an article can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum Damaged {
    NotYenc,
    Header,
    Short,
    Length,
    Checksum,
}

impl Damaged {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotYenc => text!("the article holds no yEnc data"),
            Self::Header => text!("the article's yEnc header is damaged"),
            Self::Short => text!("the article ends in the middle"),
            Self::Length => text!("the article isn't as long as it says"),
            Self::Checksum => text!("the article's checksum doesn't match"),
        }
    }
}

apitorrent_text::told!(Damaged);

/// A piece of a file, decoded and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// The file's name, as the poster gave it: not a safe path.
    pub name: String,
    /// The whole file's length.
    pub size: u64,
    /// Where in the file this goes. It ends within `size`.
    pub offset: u64,
    pub data: Vec<u8>,
}

/// Decode an article's body, with its dots unstuffed.
pub fn decode(body: &[u8]) -> Result<Piece, Damaged> {
    let mut rest = body;
    // Posters may put text of their own before it.
    let begin = loop {
        let line = next_line(&mut rest).ok_or(Damaged::NotYenc)?;
        if let Some(begin) = line.strip_prefix(b"=ybegin ") {
            break begin;
        }
    };
    // The name is the rest of the line, and may hold anything, ` size=` included.
    let at = memmem::find(begin, b" name=").ok_or(Damaged::Header)?;
    let (begin, name) = (&begin[..at], &begin[at + b" name=".len()..]);
    let name = crate::text(name.trim_ascii()).trim_matches('"').to_owned();
    let size: u64 = number(begin, b"size").ok_or(Damaged::Header)?;
    let part: Option<u32> = number(begin, b"part");

    let mut offset = 0;
    let mut length = size;
    if part.is_some() {
        let line = next_line(&mut rest).ok_or(Damaged::Short)?;
        let line = line.strip_prefix(b"=ypart ").ok_or(Damaged::Header)?;
        let from: u64 = number(line, b"begin").ok_or(Damaged::Header)?;
        let to: u64 = number(line, b"end").ok_or(Damaged::Header)?;
        // Both count from 1, and `end` is in it.
        offset = from.checked_sub(1).ok_or(Damaged::Header)?;
        length = to.checked_sub(offset).ok_or(Damaged::Header)?;
        if to > size {
            return Err(Damaged::Header);
        }
    }

    // What it decodes to is no longer than what came, whatever the header says.
    let mut data = Vec::with_capacity(rest.len());
    let end = loop {
        let line = next_line(&mut rest).ok_or(Damaged::Short)?;
        // An encoder has no reason to escape what would give `=y`.
        if let Some(end) = line.strip_prefix(b"=yend") {
            break end;
        }
        decode_line(line, &mut data);
    };
    let sent = data.len() as u64;
    if sent != length || number::<u64>(end, b"size").is_some_and(|s| s != sent) {
        return Err(Damaged::Length);
    }
    // In one of several parts, `crc32` is the whole file's.
    let whole = part.is_none() || sent == size;
    let expected = value(end, b"pcrc32").or_else(|| value(end, b"crc32").filter(|_| whole));
    if let Some(expected) = expected
        && checksum(expected) != Some(crc32fast::hash(&data))
    {
        return Err(Damaged::Checksum);
    }
    Ok(Piece {
        name,
        size,
        offset,
        data,
    })
}

/// Take the next line, without its end.
fn next_line<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    if rest.is_empty() {
        return None;
    }
    let (line, after) = match memchr(b'\n', rest) {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (*rest, &[][..]),
    };
    *rest = after;
    Some(line.strip_suffix(b"\r").unwrap_or(line))
}

fn decode_line(mut line: &[u8], out: &mut Vec<u8>) {
    while let Some(at) = memchr(b'=', line) {
        out.extend(line[..at].iter().map(|b| b.wrapping_sub(42)));
        // One at the end of a line escapes nothing. The length will tell.
        let Some(escaped) = line.get(at + 1) else {
            return;
        };
        out.push(escaped.wrapping_sub(64 + 42));
        line = &line[at + 2..];
    }
    out.extend(line.iter().map(|b| b.wrapping_sub(42)));
}

/// The value of `key=` among the words of a header line.
fn value<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    line.split(u8::is_ascii_whitespace)
        .find_map(|word| word.strip_prefix(key)?.strip_prefix(b"="))
}

fn number<T: std::str::FromStr>(line: &[u8], key: &[u8]) -> Option<T> {
    std::str::from_utf8(value(line, key)?).ok()?.parse().ok()
}

/// A checksum in hex. Some posters write more digits than the 8 it has.
fn checksum(text: &[u8]) -> Option<u32> {
    let last = &text[text.len().saturating_sub(8)..];
    u32::from_str_radix(std::str::from_utf8(last).ok()?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{encode, encode_data};

    /// A whole file in one article.
    fn single(data: &[u8], end: &str) -> Vec<u8> {
        let mut out = format!("=ybegin line=128 size={} name=a.bin\r\n", data.len()).into_bytes();
        encode_data(data, &mut out);
        out.extend(end.bytes());
        out
    }

    fn all_bytes() -> Vec<u8> {
        (0..=255).cycle().take(1000).collect()
    }

    #[test]
    fn decodes_a_part() {
        let data = all_bytes();
        let mut body = b"Posted by a friend\r\n\r\n".to_vec();
        body.extend(encode("my file size=3 name=x.bin", &data, 300, 555));
        let piece = decode(&body).unwrap();
        assert_eq!(piece.name, "my file size=3 name=x.bin");
        assert_eq!((piece.size, piece.offset), (1000, 300));
        assert_eq!(piece.data, data[300..855]);
    }

    #[test]
    fn decodes_a_whole_file() {
        let data = all_bytes();
        let crc = crc32fast::hash(&data);
        for end in [
            format!("=yend size=1000 crc32={crc:08x}\r\n"),
            format!("=yend size=1000 crc32=ffffffff{crc:08x}"),
            "=yend size=1000\r\n".into(),
        ] {
            assert_eq!(decode(&single(&data, &end)).unwrap().data, data, "{end}");
        }
        let empty = decode(&single(&[], "=yend size=0 crc32=00000000\r\n")).unwrap();
        assert_eq!((empty.size, empty.data.len()), (0, 0));
    }

    #[test]
    fn a_whole_files_checksum_isnt_a_parts() {
        // These ten bytes encode to plain ASCII.
        let body = encode("a", &all_bytes(), 0, 10);
        let body = String::from_utf8(body).unwrap();
        assert!(decode(body.replace("pcrc32=", "crc32=1 x=").as_bytes()).is_ok());
        assert_eq!(
            decode(body.replace("pcrc32=", "pcrc32=1 x=").as_bytes()),
            Err(Damaged::Checksum)
        );
    }

    #[test]
    fn finds_damage() {
        let data = all_bytes();
        let good = encode("a", &data, 0, 1000);
        assert!(decode(&good).is_ok());
        assert_eq!(decode(b""), Err(Damaged::NotYenc));
        assert_eq!(decode(b"This was removed.\r\n"), Err(Damaged::NotYenc));
        assert_eq!(decode(&good[..good.len() / 2]), Err(Damaged::Short));
        let middle = good.len() / 2;
        let mut flipped = good.clone();
        flipped[middle] ^= 1;
        assert!(decode(&flipped).is_err());
        let mut lost = good.clone();
        lost.drain(middle..middle + 5);
        assert_eq!(decode(&lost), Err(Damaged::Length));
        for wrong in ["12345678", "nonsense"] {
            let wrong = single(&data, &format!("=yend size=1000 crc32={wrong}\r\n"));
            assert_eq!(decode(&wrong), Err(Damaged::Checksum));
        }
    }

    #[test]
    fn a_piece_stays_in_its_file() {
        for header in [
            "=ybegin part=1 line=128 size=5 name=a\r\n=ypart begin=5 end=6\r\n",
            "=ybegin part=1 line=128 size=5 name=a\r\n=ypart begin=0 end=1\r\n",
            "=ybegin part=1 line=128 size=5 name=a\r\n=ypart begin=5 end=2\r\n",
            "=ybegin part=1 line=128 size=5 name=a\r\nno part line\r\n",
            "=ybegin part=1 line=128 size=99999999999999999999 name=a\r\n",
            "=ybegin part=1 line=128 name=a\r\n",
            "=ybegin part=1 line=128 size=5\r\n",
        ] {
            let body = format!("{header}kk\r\n=yend size=2\r\n");
            assert_eq!(decode(body.as_bytes()), Err(Damaged::Header), "{header}");
        }
        // Says it is huge: refused without making room for it.
        let huge = "=ybegin line=128 size=18446744073709551615 name=a\r\nkk\r\n=yend size=2\r\n";
        assert_eq!(decode(huge.as_bytes()), Err(Damaged::Length));
    }

    proptest::proptest! {
        #[test]
        fn undoes_encoding(data in proptest::collection::vec(proptest::num::u8::ANY, 1..2000)) {
            let piece = decode(&encode("a", &data, 0, data.len())).unwrap();
            proptest::prop_assert_eq!(piece.data, data);
        }

        #[test]
        fn never_panics(raw in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let _ = decode(&raw);
            let mut some = b"=ybegin part=1 size=9 name=a\n=ypart ".to_vec();
            some.extend(&raw);
            let _ = decode(&some);
        }
    }
}
