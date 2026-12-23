//! Text by strangers, on its way to an assistant.
//!
//! What a torrent, a tracker, a peer, or an indexer calls itself can be anything, also
//! something meant for the assistant that reads it. Nothing here can tell. It takes out what
//! a person wouldn't see, so the assistant doesn't read more than they do; keeps it short; and
//! hides secrets.

use url::Url;

/// The longest text given, in characters. A path can be long; nothing else should be.
const MAX: usize = 400;

/// Characters that show nothing, or change how the ones around them show. Text can hide in
/// them.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// A name or a path: on one line, without what doesn't show.
pub(super) fn name(text: &str) -> String {
    let mut out = String::new();
    let mut shown = text.chars().filter(|&c| !invisible(c));
    for c in shown.by_ref().take(MAX) {
        let blank = c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
        out.push(if blank { ' ' } else { c });
    }
    if shown.next().is_some() {
        out.push('…');
    }
    out
}

/// A message or a comment: as [`name`], and without the secrets in it, such as the passkey of
/// an announce URL.
pub(super) fn message(text: &str) -> String {
    name(&apitorrent_log::redact(text))
}

/// Where a tracker or a web seed is, without the rest of its address, which may hold a passkey.
pub(super) fn site(url: &str) -> String {
    let parsed = Url::parse(url.trim()).ok();
    let Some((url, host)) = parsed.as_ref().and_then(|u| Some((u, u.host_str()?))) else {
        return "unreadable address".to_owned();
    };
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    name(&format!("{}://{host}{port}", url.scheme()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_does_not_show_is_gone() {
        let plain = "Big Buck Bunny (2008) 日本語";
        assert_eq!(name(plain), plain);
        assert_eq!(name("a\u{202e}b\u{200b}c\nd\te"), "abc d e");
        // "hi" in tag characters.
        assert_eq!(name("x\u{e0068}\u{e0069}\u{e007f}y"), "xy");
        let long = name(&"é".repeat(MAX + 1));
        assert_eq!(long.chars().count(), MAX + 1);
        assert!(long.ends_with('…'));
        // Characters that don't show don't count.
        assert_eq!(name(&format!("{}a", "\u{200b}".repeat(MAX * 2))), "a");
    }

    #[test]
    fn passkeys_are_gone() {
        let url = "https://tracker.example.com:8443/0123456789abcdef0123456789abcdef/announce";
        assert_eq!(site(url), "https://tracker.example.com:8443");
        assert_eq!(
            site("udp://me:secret@t.example:80/x?key=1"),
            "udp://t.example:80"
        );
        assert_eq!(site("not a url"), "unreadable address");
        let said = message(&format!("{url} said no"));
        assert!(!said.contains("0123456789abcdef"), "{said}");
    }
}
