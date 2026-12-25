//! Keeps names, paths, and technical terms from reordering text that runs the other way. The web
//! UI does the same with its own texts (`web/src/i18n/direction.ts`).

use std::borrow::Cow;

use crate::Language;

const LRI: char = '\u{2066}';
const FSI: char = '\u{2068}';
const PDI: char = '\u{2069}';

fn is_rtl_letter(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'
        | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

/// `/srv/…`, `C:\…`, `\\server\…`, `https://…`: read from the left, whatever the folders are
/// called.
fn is_path(s: &str) -> bool {
    let b = s.as_bytes();
    s.starts_with('/')
        || s.starts_with("\\\\")
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
        || s.split_once("://").is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && scheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        })
}

/// A value for a text in `language`; as it is when nobody reads it (`None`).
pub(crate) fn value(s: &str, language: Option<Language>) -> Cow<'_, str> {
    match language {
        Some(l) if !s.is_empty() && (l.is_rtl() || s.chars().any(is_rtl_letter)) => {
            let first = if is_path(s) { LRI } else { FSI };
            format!("{first}{s}{PDI}").into()
        }
        _ => s.into(),
    }
}

/// A translation's own Latin terms (`.torrent`, `--flag`, `1-5`), isolated, so that translators
/// needn't type marks. Leaves placeholders and the syntax of plurals alone.
pub(crate) fn terms(template: &str) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut run = String::new();
    let mut rest = template.char_indices().peekable();
    while let Some((i, c)) = rest.next() {
        if c == '{' || c == '}' {
            flush(&mut run, &mut out);
            out.push(c);
            if c == '{' {
                // `{name}`, or `{name, plural, one {`: up to the text of the first form.
                let after = &template[i + 1..];
                let name = after
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                let syntax = match after.as_bytes().get(name) {
                    Some(b'}') if name > 0 => name,
                    Some(b',') if name > 0 => after.find('{').unwrap_or(name),
                    _ => 0,
                };
                out.push_str(&after[..syntax]);
                while rest.peek().is_some_and(|(at, _)| *at < i + 1 + syntax) {
                    rest.next();
                }
            }
            continue;
        }
        // Between the forms of a plural: ` other `.
        if out.ends_with('}') && run.trim().is_empty() {
            let word: usize = template[i..]
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'=' || b.is_ascii_alphanumeric())
                .count();
            if template[i + word..].starts_with('{')
                && ["zero", "one", "two", "few", "many", "other"]
                    .contains(&template[i..i + word].trim())
            {
                run.clear();
                out.push_str(&template[i..i + word]);
                while rest.peek().is_some_and(|(at, _)| *at < i + word) {
                    rest.next();
                }
                continue;
            }
        }
        let latin = matches!(c, '!'..='~' | '\u{a0}'..='\u{24f}' | '…') && c != '#';
        let space_inside = c == ' ' && !run.is_empty() && !run.ends_with(' ');
        if latin || space_inside {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

fn flush(run: &mut String, out: &mut String) {
    let around = |c: char| " .,:;!?…\"'«»“”()[]".contains(c);
    let inside = run.trim_start_matches(around);
    let start = run.len() - inside.len();
    // A folder such as `.torrent` keeps the dot that is part of it.
    let start = if start > 0 && run[..start].ends_with('.') && !inside.is_empty() {
        start - 1
    } else {
        start
    };
    let mut inside = &run[start..];
    let mut end = inside.trim_end_matches(around);
    if inside[end.len()..].starts_with(')') && end.contains('(') {
        end = &inside[..=end.len()];
    }
    inside = end;
    let plain = inside
        .split(' ')
        .all(|w| w.bytes().all(|b| b.is_ascii_alphanumeric()));
    if plain {
        out.push_str(run);
    } else {
        out.push_str(&run[..start]);
        out.push(LRI);
        out.push_str(inside);
        out.push(PDI);
        out.push_str(&run[start + inside.len()..]);
    }
    run.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_isolated_where_it_matters() {
        let (en, ar) = (Some(Language::English), Some(Language::Arabic));
        assert_eq!(value("a.iso", en), "a.iso");
        assert_eq!(value("a.iso", ar), "\u{2068}a.iso\u{2069}");
        assert_eq!(value("/srv/a", ar), "\u{2066}/srv/a\u{2069}");
        assert_eq!(value("שלום", en), "\u{2068}שלום\u{2069}");
        assert_eq!(value("שלום", None), "שלום");
    }

    #[test]
    fn terms_are_isolated_and_syntax_is_not() {
        assert_eq!(
            terms("ملف .torrent هذا"),
            "ملف \u{2066}.torrent\u{2069} هذا"
        );
        assert_eq!(
            terms("افتح /add?key=<key>&url=<a link> الآن"),
            "افتح \u{2066}/add?key=<key>&url=<a link>\u{2069} الآن"
        );
        assert_eq!(terms("خادم HTTPS هنا."), "خادم HTTPS هنا.");
        assert_eq!(
            terms("استخدم --tls-cert."),
            "استخدم \u{2066}--tls-cert\u{2069}."
        );
        let plural = "{n, plural, zero {لا} one {ملف .iso} other {# ملف}} في {dir}";
        assert_eq!(
            terms(plural),
            "{n, plural, zero {لا} one {ملف \u{2066}.iso\u{2069}} other {# ملف}} في {dir}"
        );
    }
}
