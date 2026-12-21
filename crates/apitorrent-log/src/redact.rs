//! Taking secrets out of a log line, wherever in it they are.
//!
//! The code that logs already leaves them out where it knows of them. This is the second
//! lock: it goes by what a secret looks like and what it is called, so an error message that
//! quotes a whole URL or request doesn't give one away. It would rather hide a word too many.

use std::borrow::Cow;
use std::ops::Range;

/// What stands where a secret was.
pub const HIDDEN: &str = "<hidden>";

/// A name that ends in one of these, whatever its case and punctuation, has a secret as its
/// value: `password`, `setup_token`, `X-Api-Key`.
const SECRET_NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "passkey",
    "pwd",
    "secret",
    "token",
    "apikey",
    "authkey",
    "rsskey",
    "torrentpass",
    "privatekey",
    "credential",
    "authorization",
    "cookie",
];

/// More of them, in the query of a URL only: elsewhere these are ordinary words.
const SECRET_PARAMETERS: &[&str] = &[
    "key",
    "auth",
    "pass",
    "pid",
    "sig",
    "signature",
    "code",
    "setup",
];

/// Names whose value goes on to the end of the line.
const WHOLE_LINE: &[&str] = &["authorization", "cookie"];

/// How apitorrent's own API tokens and device credentials begin.
const OWN_TOKENS: &[&str] = &["apt_", "apd_"];

/// Whether what is called `name` is a secret.
pub(crate) fn is_secret_name(name: &str) -> bool {
    ends_in(name, SECRET_NAMES)
}

fn ends_in(name: &str, words: &[&str]) -> bool {
    let plain = name
        .bytes()
        .rev()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_lowercase());
    words.iter().any(|w| {
        let mut plain = plain.clone();
        w.bytes().rev().all(|b| plain.next() == Some(b))
    })
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Whether a part of a URL looks made up by a machine: letters and digits, 16 at least, or 20
/// with `-` and `_` when it has both cases too, as Base64 does.
fn random(part: &str) -> bool {
    let has = |f: fn(&u8) -> bool| part.as_bytes().iter().any(f);
    has(u8::is_ascii_digit)
        && has(u8::is_ascii_alphabetic)
        && ((part.len() >= 16 && part.bytes().all(|b| b.is_ascii_alphanumeric()))
            || (part.len() >= 20
                && part.bytes().all(word_byte)
                && has(u8::is_ascii_uppercase)
                && has(u8::is_ascii_lowercase)))
}

/// `text` with every secret in it hidden.
pub fn redact(text: &str) -> Cow<'_, str> {
    let mut found = Vec::new();
    in_urls(text, &mut found);
    in_words(text, &mut found);
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    found.sort_by_key(|r| (r.start, r.end));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in found {
        if r.start >= at {
            out.push_str(&text[at..r.start]);
            out.push_str(HIDDEN);
        }
        at = at.max(r.end);
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// Secrets in the URLs in `text`: who signs in, the tokens in the path, and the query's.
fn in_urls(text: &str, found: &mut Vec<Range<usize>>) {
    let mut from = 0;
    while let Some(i) = text[from..].find("://") {
        let start = from + i + 3;
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | '`'))
            .map_or(text.len(), |n| start + n);
        from = end;
        let url = &text[start..end];
        let host_end = url.find(['/', '?', '#']).unwrap_or(url.len());
        if let Some(at) = url[..host_end].rfind('@')
            && at > 0
        {
            found.push(start..start + at);
        }
        let query = url.find(['?', '#']).unwrap_or(url.len());
        let mut at = start + host_end;
        for part in url[host_end..query].split('/') {
            if random(part) {
                found.push(at..at + part.len());
            }
            at += part.len() + 1;
        }
        let mut at = start + query;
        for part in url[query..].split(['?', '&', '#', ';']) {
            let (name, value) = part.split_once('=').unwrap_or(("", part));
            let secret = if name.is_empty() {
                random(value)
            } else {
                is_secret_name(name)
                    || SECRET_PARAMETERS
                        .iter()
                        .any(|k| k.eq_ignore_ascii_case(name))
            };
            if secret && !value.is_empty() {
                found.push(at + part.len() - value.len()..at + part.len());
            }
            at += part.len() + 1;
        }
    }
}

/// Secrets by the word before them (`password: …`, `Bearer …`), apitorrent's own tokens, the
/// passkey of an announce path without its host, and the secret in a link to a file.
fn in_words(text: &str, found: &mut Vec<Range<usize>>) {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !word_byte(bytes[at]) {
            at += 1;
            continue;
        }
        let end = at + bytes[at..].iter().take_while(|b| word_byte(**b)).count();
        let word = &text[at..end];
        let rest = &text[end..];
        if OWN_TOKENS.iter().any(|p| word.starts_with(p))
            || (at > 0
                && bytes[at - 1] == b'/'
                && random(word)
                && (rest.starts_with("/announce") || rest.starts_with("/scrape")))
            || (word.len() >= 40 && text[..at].ends_with("/links/"))
        {
            found.push(at..end);
        } else if (word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic"))
            && rest.starts_with(' ')
        {
            // `Basic` is a word as well: what follows it in a header isn't.
            let value = end + 1..end + 1 + value_len(&rest[1..]);
            let said = &text[value.clone()];
            if said.len() >= 8 && !said.bytes().all(|b| b.is_ascii_lowercase()) {
                found.push(value);
            }
        } else if is_secret_name(word)
            && let Some(value) = value_after(text, end)
        {
            let value = if ends_in(word, WHOLE_LINE) {
                let line = text[value.start..].find('\n');
                value.start..line.map_or(text.len(), |n| value.start + n)
            } else {
                value
            };
            at = value.end.max(end);
            found.push(value);
            continue;
        }
        at = end;
    }
}

/// How far an unquoted value goes.
fn value_len(rest: &str) -> usize {
    rest.find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '&' | ')' | '}' | ']' | '"'))
        .unwrap_or(rest.len())
}

/// The value of the name that ends at `end`: `name=value`, `name: value`, `"name":"value"`,
/// and `name: Some("value")`. `None` when none follows, or it says there is none.
fn value_after(text: &str, end: usize) -> Option<Range<usize>> {
    let rest = &text[end..];
    let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
    let rest = rest.trim_start_matches(' ').strip_prefix(['=', ':'])?;
    let mut rest = rest.trim_start_matches(' ');
    while let Some(inner) = rest
        .strip_prefix("Some(")
        .or_else(|| rest.strip_prefix('['))
    {
        rest = inner;
    }
    if rest.starts_with("b\"") {
        rest = &rest[1..];
    }
    let start = text.len() - rest.len();
    let value = match rest.chars().next()? {
        q @ ('"' | '\'') => {
            let mut escaped = false;
            let len = rest[1..]
                .find(|c| {
                    let closes = c == q && !escaped;
                    escaped = c == '\\' && !escaped;
                    closes
                })
                .unwrap_or(rest.len() - 1);
            start + 1..start + 1 + len
        }
        _ => start..start + value_len(rest),
    };
    let said = &text[value.clone()];
    let nothing = said.is_empty()
        || (said.starts_with('<') && said.ends_with('>'))
        || ["none", "null", "true", "false"]
            .iter()
            .any(|w| said.eq_ignore_ascii_case(w));
    (!nothing).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn hides_secrets() {
        let lines: Vec<(String, &str)> = vec![
            // Announce URLs, in the forms trackers use.
            (
                format!("GET https://t.example.org/{HEX}/announce failed"),
                HEX,
            ),
            (
                format!("(https://t.example.org/{HEX}/{HEX}/announce): refused"),
                HEX,
            ),
            (
                format!("url=\"udp://t.example.org:69/announce/{HEX}\""),
                HEX,
            ),
            (
                "http://t.example.org/a.php?uid=5&passkey=ab12&x=1".into(),
                "ab12",
            ),
            (
                "http://t.example.org/a?Torrent_Pass=hunter2".into(),
                "hunter2",
            ),
            (format!("http://t.example.org/announce?{HEX}"), HEX),
            ("https://t.example.org/rss?feed=5&rsskey=k3y".into(), "k3y"),
            (format!("bad answer from /{HEX}/announce"), HEX),
            // Who signs in at a proxy or a tracker.
            (
                "socks5://me:hunter2@127.0.0.1:1080 refused".into(),
                "hunter2",
            ),
            ("http://s3cr3t@host/a@b".into(), "s3cr3t"),
            // Links apitorrent makes.
            (
                "https://h/invite/Zk3_9xQ-aB7cD8eF9gH0iJ1k".into(),
                "Zk3_9xQ",
            ),
            ("https://h/#setup=Zk39xQ&a=b".into(), "Zk39xQ"),
            (
                "GET /api/v1/links/AbcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO-_/a.mkv".into(),
                "Abcdefghijkl",
            ),
            (
                "https://h/api/v1/links/AbcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO-_/a".into(),
                "Abcdefghijkl",
            ),
            // Headers, structures, and JSON.
            ("Authorization: Basic Y2FtOmh1bnRlcjI=".into(), "Y2Ft"),
            (
                "authorization: Digest username=\"a\", response=\"1f\"".into(),
                "1f",
            ),
            ("sent Bearer abcdefghijkl9, got 401".into(), "abcdefghijkl9"),
            ("Cookie: a=1; session=hunter2".into(), "hunter2"),
            (
                "Proxy { host: \"h\", password: \"hunter2\" }".into(),
                "hunter2",
            ),
            ("password: Some(\"hun\\\"ter2\")".into(), "ter2"),
            ("{\"proxy_password\":\"hunter2\",\"a\":1}".into(), "hunter2"),
            ("login password=hunter2 failed".into(), "hunter2"),
            ("X-Api-Key = hunter2".into(), "hunter2"),
            ("the token apt_1a2b3c4d is unknown".into(), "1a2b3c4d"),
            ("device apd_1a2b3c4d is unknown".into(), "1a2b3c4d"),
        ];
        for (line, secret) in lines {
            let said = redact(&line);
            assert!(!said.contains(secret), "{line} became {said}");
            assert!(said.contains(HIDDEN), "{line} became {said}");
        }
    }

    #[test]
    fn keeps_the_rest_of_the_line() {
        let url = format!("GET https://t.example.org/{HEX}/announce?passkey=ab12&x=1 failed");
        let once = redact(&url).into_owned();
        assert_eq!(
            once,
            "GET https://t.example.org/<hidden>/announce?passkey=<hidden>&x=1 failed"
        );
        assert_eq!(redact(&once), once);
        assert_eq!(
            redact("Proxy { password: \"hunter2\", port: 1080 }"),
            "Proxy { password: \"<hidden>\", port: 1080 }"
        );
        assert_eq!(redact("socks5://u:p@h:1 é"), "socks5://<hidden>@h:1 é");
    }

    #[test]
    fn leaves_ordinary_lines_alone() {
        for line in [
            "torrent added id=0123456789abcdef0123456789abcdef01234567 name=\"Ubuntu 26.04\"",
            "listening for peers addr=[::]:51413",
            "error sending request for url (https://releases.ubuntu.com/26.04/a.iso): timed out",
            "udp://tracker.opentrackr.org:1337/announce",
            "Basic checks passed, and the tokens are fine",
            "no passkey in this URL",
            "password: None",
            "password_set=true token=<redacted>",
            "",
            "é://",
        ] {
            assert_eq!(redact(line), line);
        }
    }
}
