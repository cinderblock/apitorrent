//! Leaving passwords and passkeys out of a backup.
//!
//! A passkey in an address becomes a placeholder, each one its own, that
//! `apitorrent_tracker::passkey` takes for a passkey. So after a restore they are listed and
//! replaced like any others.

use std::collections::HashMap;

use apitorrent_bencode::{DecodeOptions, OwnedValue};
use apitorrent_tracker::passkey;
use apitorrent_types::Settings;
use serde_json::Value;

/// What every placeholder starts with; a number follows.
pub(crate) const LEFT_OUT: &str = "PASSKEY0LEFTOUT";

#[derive(Debug, Default)]
pub(crate) struct Stripper {
    seen: HashMap<String, String>,
}

impl Stripper {
    /// `None` when there was nothing to leave out.
    pub fn url(&mut self, url: &str) -> Option<String> {
        passkey::without_secrets(url, |key| {
            if key.starts_with(LEFT_OUT) {
                return key.to_owned();
            }
            let next = self.seen.len() + 1;
            self.seen
                .entry(key.to_owned())
                .or_insert_with(|| format!("{LEFT_OUT}{next}"))
                .clone()
        })
    }

    /// The same for every address in a text.
    pub fn text(&mut self, text: &str) -> Option<String> {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        let mut changed = false;
        while let Some(i) = rest.find("://") {
            let start = rest[..i]
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
                .map_or(0, |at| {
                    at + rest[at..].chars().next().map_or(1, char::len_utf8)
                });
            let end = rest[i..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
                .map_or(rest.len(), |n| i + n);
            out.push_str(&rest[..start]);
            let url = &rest[start..end];
            if let Some(without) = self.url(url) {
                changed = true;
                out.push_str(&without);
            } else {
                out.push_str(url);
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
        changed.then_some(out)
    }

    /// The same for every string in `v`.
    pub fn json(&mut self, v: &mut Value) {
        match v {
            Value::String(s) => {
                if let Some(without) = self.text(s) {
                    *s = without;
                }
            }
            Value::Array(list) => list.iter_mut().for_each(|v| self.json(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.json(v)),
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    /// The same for JSON as text. `None` when it isn't JSON.
    pub fn json_text(&mut self, json: &str) -> Option<String> {
        let mut v: Value = serde_json::from_str(json).ok()?;
        self.json(&mut v);
        Some(v.to_string())
    }

    /// A `.torrent` file without them. Its info dictionary, which is what its id is made of,
    /// stays as it is. `None` when it can't be read.
    pub fn torrent(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let v = apitorrent_bencode::decode_with(bytes, &DecodeOptions::lenient()).ok()?;
        let mut out = OwnedValue::dict();
        for (k, v) in v.as_dict()?.iter() {
            let v = match k {
                b"info" => OwnedValue::Raw(v.as_dict()?.raw().to_vec()),
                // Hashes.
                b"piece layers" => v.to_owned_value(),
                _ => {
                    let mut v = v.to_owned_value();
                    self.bencoded(&mut v);
                    v
                }
            };
            out = out.insert(k.to_vec(), v);
        }
        Some(out.to_bytes())
    }

    fn bencoded(&mut self, v: &mut OwnedValue) {
        match v {
            OwnedValue::Bytes(b) => match std::str::from_utf8(b) {
                Ok(s) => {
                    if let Some(without) = self.text(s) {
                        *b = without.into_bytes();
                    }
                }
                // It may hold an address, and can't be read.
                Err(_) if b.windows(3).any(|w| w == b"://") => b.clear(),
                Err(_) => {}
            },
            OwnedValue::List(list) => list.iter_mut().for_each(|v| self.bencoded(v)),
            OwnedValue::Dict(d) => d.values_mut().for_each(|v| self.bencoded(v)),
            OwnedValue::Int(_) | OwnedValue::Raw(_) => {}
        }
    }

    /// A magnet link without them.
    pub fn magnet(&mut self, uri: &str) -> String {
        let Some((scheme, query)) = uri.split_once('?') else {
            return uri.to_owned();
        };
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| {
                let Some((name, _)) = pair.split_once('=') else {
                    return pair.to_owned();
                };
                let value = url::form_urlencoded::parse(pair.as_bytes())
                    .next()
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default();
                match self.text(&value) {
                    Some(v) => {
                        let v: String =
                            url::form_urlencoded::byte_serialize(v.as_bytes()).collect();
                        format!("{name}={v}")
                    }
                    None => pair.to_owned(),
                }
            })
            .collect();
        format!("{scheme}?{}", pairs.join("&"))
    }

    pub fn settings(&mut self, s: &Settings) -> Settings {
        let mut s = s.clone();
        s.proxy.password = None;
        if let Some(own) = s.i2p.as_mut().and_then(|i| i.own_proxy_mut()) {
            own.password = None;
        }
        s.unpack_passwords = None;
        s.media.covers.token = None;
        s.blocklist.source = s.blocklist.public_source();
        let mut json = serde_json::to_value(&s).expect("settings serialize");
        self.json(&mut json);
        serde_json::from_value(json).expect("only text in them changed")
    }
}

/// Whether `text` has a placeholder in it.
pub(crate) fn left_out(text: &[u8]) -> bool {
    text.windows(LEFT_OUT.len())
        .any(|w| w == LEFT_OUT.as_bytes())
}

#[cfg(test)]
mod tests {
    use apitorrent_metainfo::{FileSource, Magnet, Torrent, TorrentBuilder, Version};

    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn placeholders_are_passkeys_of_their_own() {
        let mut s = Stripper::default();
        let one = s.url(&format!("https://a.example/{KEY}/announce")).unwrap();
        let same = s
            .url(&format!("https://b.example/announce.php?passkey={KEY}"))
            .unwrap();
        let other = s
            .url("https://a.example/abcdef0123456789/announce")
            .unwrap();
        let key = |u: &str| passkey::find(u).unwrap().key.to_owned();
        assert_eq!(key(&one), format!("{LEFT_OUT}1"));
        assert_eq!(key(&same), key(&one));
        assert_eq!(key(&other), format!("{LEFT_OUT}2"));
        assert!(passkey::acceptable(&one, KEY));
        assert!(left_out(one.as_bytes()));
        // Left out once, it stays that way.
        assert_eq!(s.url(&one), None);
    }

    #[test]
    fn texts() {
        let mut s = Stripper::default();
        assert_eq!(
            s.text(&format!(
                "See https://a.example/{KEY}/x, \u{2192}http://me:pw@b.example/y and more"
            ))
            .unwrap(),
            format!("See https://a.example/{LEFT_OUT}1/x, \u{2192}http://b.example/y and more")
        );
        assert_eq!(s.text("nothing://here"), None);
    }

    #[test]
    fn a_torrent_keeps_its_id() {
        let bytes = TorrentBuilder::new("x", Version::Hybrid)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![7; 50_000]))
            .tracker_tier(vec![format!("https://a.example/{KEY}/announce")])
            .build()
            .unwrap();
        let without = Stripper::default().torrent(&bytes).unwrap();
        assert!(!without.windows(KEY.len()).any(|w| w == KEY.as_bytes()));
        assert!(left_out(&without));
        let id = |b: &[u8]| Torrent::from_bytes(b).unwrap().info.info_hashes();
        assert_eq!(id(&without), id(&bytes));
        assert_eq!(Stripper::default().torrent(b"nonsense"), None);
    }

    #[test]
    fn a_magnet_link_keeps_its_id() {
        let uri = format!(
            "magnet:?xt=urn:btih:{}&dn=a+b&tr=https%3A%2F%2Fa.example%2F{KEY}%2Fannounce",
            "ab".repeat(20)
        );
        let without = Stripper::default().magnet(&uri);
        assert!(!without.contains(KEY), "{without}");
        let (a, b) = (
            Magnet::parse(&uri).unwrap(),
            Magnet::parse(&without).unwrap(),
        );
        assert_eq!(a.info_hashes, b.info_hashes);
        assert!(without.contains("dn=a+b"));
        assert!(without.contains(LEFT_OUT));
    }
}
