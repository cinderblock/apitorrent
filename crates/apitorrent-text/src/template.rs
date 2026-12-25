//! Templates: the part of ICU's message syntax that the server's texts use, which is
//! `{name}` and `{count, plural, one {# file} other {# files}}`.

use crate::Language;

const fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether `name` is at `at` in `template`, with nothing of a longer name after it.
const fn named(template: &[u8], at: usize, name: &[u8]) -> bool {
    let mut i = 0;
    while i < name.len() {
        if at + i >= template.len() || template[at + i] != name[i] {
            return false;
        }
        i += 1;
    }
    at + i < template.len() && !is_name(template[at + i])
}

/// Whether the placeholder at `at` (after its `{`) is one, and not the form of a plural.
const fn placeholder(template: &[u8], at: usize) -> bool {
    let mut i = at;
    while i < template.len() && is_name(template[i]) {
        i += 1;
    }
    i > at && i < template.len() && (template[i] == b'}' || template[i] == b',')
}

/// Whether the placeholders of `template` are `names`, all of them, and its braces match.
pub const fn fits(template: &str, names: &[&str]) -> bool {
    let t = template.as_bytes();
    let (mut depth, mut i) = (0usize, 0);
    while i < t.len() {
        if t[i] == b'}' {
            if depth == 0 {
                return false;
            }
            depth -= 1;
        } else if t[i] == b'{' {
            depth += 1;
            if placeholder(t, i + 1) {
                let (mut n, mut known) = (0, false);
                while n < names.len() {
                    known = known || named(t, i + 1, names[n].as_bytes());
                    n += 1;
                }
                if !known {
                    return false;
                }
            }
        }
        i += 1;
    }
    let mut n = 0;
    while n < names.len() {
        let (mut i, mut used) = (0, false);
        while i < t.len() {
            used = used || (t[i] == b'{' && named(t, i + 1, names[n].as_bytes()));
            i += 1;
        }
        if !used {
            return false;
        }
        n += 1;
    }
    depth == 0
}

/// The end of the block that opens at `s[0]`, its `}` included.
fn block(s: &str) -> usize {
    let mut depth = 0;
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 1 => return i + 1,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    s.len()
}

/// Write `template` in `language`. `value` writes a placeholder, and gives its number if it is
/// one.
pub(crate) fn write(
    template: &str,
    language: Language,
    out: &mut String,
    value: &mut dyn FnMut(&str, &mut String) -> Option<u64>,
) {
    write_form(template, language, None, out, value);
}

fn write_form(
    template: &str,
    language: Language,
    count: Option<u64>,
    out: &mut String,
    value: &mut dyn FnMut(&str, &mut String) -> Option<u64>,
) {
    let mut rest = template;
    while let Some(at) = rest.find(|c| c == '{' || (c == '#' && count.is_some())) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let (Some(n), Some(after)) = (count, rest.strip_prefix('#')) {
            out.push_str(&n.to_string());
            rest = after;
            continue;
        }
        let end = block(rest);
        let inside = rest[1..end].strip_suffix('}').unwrap_or(&rest[1..end]);
        rest = &rest[end..];
        let Some((name, plural)) = inside.split_once(',') else {
            value(inside.trim(), out);
            continue;
        };
        // Only its number is wanted here: the form says where it goes.
        let mut number = String::new();
        let n = value(name.trim(), &mut number).unwrap_or(0);
        let forms = plural.trim_start().strip_prefix("plural,").unwrap_or("");
        write_form(choose(forms, language, n), language, Some(n), out, value);
    }
    out.push_str(rest);
}

/// The one of the `forms` (`=0 {…} one {…} other {…}`) for `n`.
fn choose(forms: &str, language: Language, n: u64) -> &str {
    let (exact, wanted) = (format!("={n}"), language.form(n));
    let (mut found, mut other) = (None, "");
    let mut rest = forms;
    while let Some(open) = rest.find('{') {
        let key = rest[..open].trim();
        let end = open + block(&rest[open..]);
        let form = rest[open + 1..end].strip_suffix('}').unwrap_or("");
        if key == exact {
            return form;
        }
        if key == wanted {
            found = Some(form);
        }
        if key == "other" {
            other = form;
        }
        rest = &rest[end..];
    }
    found.unwrap_or(other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(template: &str, language: Language, n: u64) -> String {
        let mut out = String::new();
        write(template, language, &mut out, &mut |name, out| {
            if name == "n" {
                out.push_str(&n.to_string());
                return Some(n);
            }
            out.push_str("<x>");
            None
        });
        out
    }

    #[test]
    fn a_plural_takes_its_form() {
        let t = "{n, plural, =0 {nothing} one {# файл в {d}} few {# файла в {d}} many {# файлов в {d}} other {# файла в {d}}}!";
        assert_eq!(written(t, Language::Russian, 0), "nothing!");
        assert_eq!(written(t, Language::Russian, 21), "21 файл в <x>!");
        assert_eq!(written(t, Language::Russian, 5), "5 файлов в <x>!");
        assert_eq!(
            written(
                "{n, plural, other {# 个}} {n}#",
                Language::SimplifiedChinese,
                1
            ),
            "1 个 1#"
        );
    }
}
