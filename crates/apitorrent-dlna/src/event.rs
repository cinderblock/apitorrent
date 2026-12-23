//! Events: a player that subscribed hears when the media changed.

use std::fmt::Write as _;

use crate::xml::escape;

/// What a subscriber is sent.
pub fn properties(changed: &[(&str, &str)]) -> String {
    let mut properties = String::new();
    for (name, value) in changed {
        let value = escape(value);
        let _ = write!(
            properties,
            "<e:property><{name}>{value}</{name}></e:property>"
        );
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<e:propertyset \
         xmlns:e=\"urn:schemas-upnp-org:event-1-0\">{properties}</e:propertyset>"
    )
}

/// The addresses in a `CALLBACK` header: `<http://10.0.0.9:1234/x><http://…>`.
pub fn callbacks(header: &str) -> impl Iterator<Item = &str> {
    header
        .split('<')
        .filter_map(|p| p.split_once('>'))
        .map(|(url, _)| url.trim())
}

/// For how long a `TIMEOUT` header asks, in seconds: `Second-1800`.
pub fn timeout(header: &str) -> Option<u32> {
    let (word, number) = header.trim().split_at_checked(7)?;
    word.eq_ignore_ascii_case("second-")
        .then(|| number.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let of = |h| callbacks(h).collect::<Vec<_>>();
        assert_eq!(
            of("<http://10.0.0.9:1/a> <http://10.0.0.9:2/b>"),
            ["http://10.0.0.9:1/a", "http://10.0.0.9:2/b"]
        );
        assert!(of("http://10.0.0.9/").is_empty());
        assert_eq!(timeout("Second-1800"), Some(1800));
        assert_eq!(timeout("Second-infinite"), None);
        assert_eq!(timeout("ü"), None);
    }

    #[test]
    fn a_change() {
        let xml = properties(&[("SystemUpdateID", "7")]);
        assert!(xml.contains("<e:property><SystemUpdateID>7</SystemUpdateID></e:property>"));
    }
}
