//! Qt's INI files (`QSettings::IniFormat`), as qBittorrent writes its settings.
//!
//! A key is its section and its name, joined with `/`, as Qt gives it: `[BitTorrent]` and
//! `Session\Port=1` are `BitTorrent/Session/Port`. Values are kept as text; a list's items
//! are kept apart.

use std::collections::HashMap;

/// A settings file's values.
#[derive(Debug, Default, Clone)]
pub struct Ini {
    values: HashMap<String, Vec<String>>,
}

impl Ini {
    /// Parse a file. Lines that make no sense are skipped, as Qt does.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut values = HashMap::new();
        let mut section = String::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if let Some(name) = line.strip_prefix('[') {
                let name = name.split(']').next().unwrap_or_default().trim();
                section = match name {
                    // Keys without a section.
                    _ if name.eq_ignore_ascii_case("general") => String::new(),
                    _ if name.eq_ignore_ascii_case("%general") => "General/".to_owned(),
                    _ => format!("{}/", unescape_key(name)),
                };
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            // A backslash at the end carries the value on to the next line.
            let mut value = value.trim().to_owned();
            while ends_open(&value) {
                value.pop();
                let Some(next) = lines.next() else { break };
                value.push_str(next.trim_end());
            }
            values.insert(
                format!("{section}{}", unescape_key(key.trim())),
                items(&value),
            );
        }
        Self { values }
    }

    /// A value as text; a list's items are joined the way they were written.
    #[must_use]
    pub fn text(&self, key: &str) -> Option<String> {
        let items = self.values.get(key)?;
        let joined = items.join(",");
        if joined == "@Invalid()" {
            return None;
        }
        // Qt marks byte arrays and strings that could be taken for something else.
        for mark in ["@ByteArray(", "@String("] {
            if let Some(inner) = joined.strip_prefix(mark).and_then(|v| v.strip_suffix(')')) {
                return Some(inner.to_owned());
            }
        }
        Some(
            joined
                .strip_prefix('@')
                .filter(|v| v.starts_with('@'))
                .map_or(joined.clone(), str::to_owned),
        )
    }

    /// A value as text, unless it is empty.
    #[must_use]
    pub fn filled(&self, key: &str) -> Option<String> {
        self.text(key).filter(|v| !v.trim().is_empty())
    }

    #[must_use]
    pub fn flag(&self, key: &str) -> Option<bool> {
        match self.text(key)?.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            n => n.parse::<i64>().ok().map(|n| n != 0),
        }
    }

    #[must_use]
    pub fn int(&self, key: &str) -> Option<i64> {
        let text = self.text(key)?;
        match text
            .strip_prefix("@Variant(")
            .and_then(|v| v.strip_suffix(')'))
        {
            Some(v) => short(v),
            None => text.trim().parse().ok(),
        }
    }

    #[must_use]
    pub fn number(&self, key: &str) -> Option<f64> {
        self.text(key)?
            .trim()
            .parse()
            .ok()
            .filter(|n: &f64| n.is_finite())
    }
}

/// Qt's binary form of a 16-bit number, which is how it keeps ports: its type (133), then
/// the number, each character a byte.
fn short(variant: &str) -> Option<i64> {
    let bytes: Vec<u8> = variant
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect::<Option<_>>()?;
    match bytes[..] {
        [0, 0, 0, 133, high, low] => Some(u16::from_be_bytes([high, low]).into()),
        _ => None,
    }
}

/// Whether a line ends in a backslash that isn't itself escaped.
fn ends_open(value: &str) -> bool {
    value.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// Keys write `/` as `\`, and anything unusual as `%XX` or `%UXXXX`.
fn unescape_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut rest = key;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        if c == '\\' {
            out.push('/');
            rest = after;
            continue;
        }
        if c == '%' {
            let (digits, skip) = match after.strip_prefix(['U', 'u']) {
                Some(d) => (d.get(..4), 5),
                None => (after.get(..2), 2),
            };
            if let Some(ch) = digits
                .and_then(|d| u32::from_str_radix(d, 16).ok())
                .and_then(char::from_u32)
            {
                out.push(ch);
                rest = &after[skip..];
                continue;
            }
        }
        out.push(c);
        rest = after;
    }
    out
}

/// A value's items: comma-separated, except inside quotes, with C's escapes.
fn items(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut item = String::new();
    // How much of `item` came from quotes or escapes: spaces after that are trimmed.
    let mut kept = 0;
    let mut quoted = false;
    let mut it = value.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                kept = item.len();
            }
            '\\' => {
                match it.next() {
                    Some('a') => item.push('\u{7}'),
                    Some('b') => item.push('\u{8}'),
                    Some('f') => item.push('\u{c}'),
                    Some('n') => item.push('\n'),
                    Some('r') => item.push('\r'),
                    Some('t') => item.push('\t'),
                    Some('v') => item.push('\u{b}'),
                    Some('x') => {
                        let mut n = 0u32;
                        while let Some(d) = it.peek().and_then(|c| c.to_digit(16)) {
                            n = n.wrapping_mul(16).wrapping_add(d);
                            it.next();
                        }
                        item.push(char::from_u32(n).unwrap_or(char::REPLACEMENT_CHARACTER));
                    }
                    Some(d) if d.is_digit(8) => {
                        let mut n = d.to_digit(8).unwrap_or(0);
                        while let Some(d) = it.peek().and_then(|c| c.to_digit(8)) {
                            n = n.wrapping_mul(8).wrapping_add(d);
                            it.next();
                        }
                        item.push(char::from_u32(n).unwrap_or(char::REPLACEMENT_CHARACTER));
                    }
                    Some(other) => item.push(other),
                    None => {}
                }
                kept = item.len();
            }
            ',' if !quoted => {
                trim_to(&mut item, kept);
                out.push(std::mem::take(&mut item));
                kept = 0;
            }
            c if !quoted && c.is_whitespace() && item.is_empty() => {}
            c => item.push(c),
        }
    }
    trim_to(&mut item, kept);
    out.push(item);
    out
}

fn trim_to(item: &mut String, kept: usize) {
    let end = item.trim_end().len().max(kept);
    item.truncate(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_qt_writes() {
        let ini = Ini::parse(concat!(
            "top=1\n",
            "[BitTorrent]\r\n",
            "Session\\Port=51413\r\n",
            "Session\\GlobalMaxRatio=1.5\n",
            "Session\\DefaultSavePath=/srv/down loads/\n",
            "Session\\Tags=a, b c, \"d,e\"\n",
            "Session\\QueueingSystemEnabled=true\n",
            "; a comment\n",
            "\n",
            "[Network]\n",
            "Proxy\\Type=SOCKS5\n",
            "Proxy\\Port=@Variant(\\0\\0\\0\\x85\\x1f\\x90)\n",
            "Proxy\\Odd=@Variant(\\0\\0\\0\\x87\\x1f\\x90)\n",
            "Proxy\\Password=\"p\\\"w;\\x41 \"\n",
            "[Preferences]\n",
            "WebUI\\Password_PBKDF2=\"@ByteArray(abc==:def==)\"\n",
            "WebUI\\Username=@@me\n",
            "Nothing=@Invalid()\n",
            "Odd%20key%U00e9=x\n",
            "Win=C:\\\\Users\\\\me\n",
            "Empty=\n",
        ));
        assert_eq!(ini.int("top"), Some(1));
        assert_eq!(ini.int("BitTorrent/Session/Port"), Some(51413));
        assert_eq!(ini.number("BitTorrent/Session/GlobalMaxRatio"), Some(1.5));
        assert_eq!(ini.int("Network/Proxy/Port"), Some(8080));
        assert_eq!(ini.int("Network/Proxy/Odd"), None);
        assert_eq!(
            ini.text("BitTorrent/Session/DefaultSavePath").as_deref(),
            Some("/srv/down loads/")
        );
        assert_eq!(
            ini.values["BitTorrent/Session/Tags"],
            ["a", "b c", "d,e"].map(str::to_owned)
        );
        assert_eq!(
            ini.flag("BitTorrent/Session/QueueingSystemEnabled"),
            Some(true)
        );
        assert_eq!(
            ini.text("Network/Proxy/Password").as_deref(),
            Some("p\"w;A ")
        );
        assert_eq!(
            ini.text("Preferences/WebUI/Password_PBKDF2").as_deref(),
            Some("abc==:def==")
        );
        assert_eq!(
            ini.text("Preferences/WebUI/Username").as_deref(),
            Some("@me")
        );
        assert_eq!(ini.text("Preferences/Nothing"), None);
        assert_eq!(ini.text("Preferences/Odd key\u{e9}").as_deref(), Some("x"));
        assert_eq!(
            ini.text("Preferences/Win").as_deref(),
            Some("C:\\Users\\me")
        );
        assert_eq!(ini.text("Preferences/Empty").as_deref(), Some(""));
        assert_eq!(ini.filled("Preferences/Empty"), None);
        assert_eq!(ini.text("BitTorrent/Session/Missing"), None);
    }
}
