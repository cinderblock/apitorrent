//! The translations, in the same `.po` files that translators edit.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::{Language, isolate};

type Catalog = HashMap<String, String>;

macro_rules! catalogs {
    ($($language:ident: $file:literal),* $(,)?) => {
        fn catalog(language: Language) -> Option<&'static Catalog> {
            match language {
                Language::English => None,
                $(Language::$language => {
                    static READ: LazyLock<Catalog> = LazyLock::new(|| {
                        read(include_str!(concat!("../locales/", $file)), Language::$language)
                    });
                    Some(&READ)
                })*
            }
        }
    };
}

catalogs! {
    German: "de.po",
    Spanish: "es.po",
    French: "fr.po",
    BrazilianPortuguese: "pt-BR.po",
    Russian: "ru.po",
    Arabic: "ar.po",
    SimplifiedChinese: "zh-Hans.po",
}

/// What `template` is in `language`, if it is translated.
pub(crate) fn translation(language: Language, template: &str) -> Option<&'static str> {
    catalog(language)?.get(template).map(String::as_str)
}

fn read(po: &str, language: Language) -> Catalog {
    let mut catalog = Catalog::new();
    let (mut id, mut text) = (String::new(), String::new());
    let mut in_text = false;
    let mut keep = |id: &mut String, text: &mut String| {
        let (id, text) = (std::mem::take(id), std::mem::take(text));
        if !id.is_empty() && !text.is_empty() {
            let text = if language.is_rtl() {
                isolate::terms(&text)
            } else {
                text
            };
            catalog.insert(id, text);
        }
    };
    for line in po.lines().map(str::trim) {
        let quoted = if let Some(q) = line.strip_prefix("msgid ") {
            keep(&mut id, &mut text);
            in_text = false;
            q
        } else if let Some(q) = line.strip_prefix("msgstr ") {
            in_text = true;
            q
        } else if line.starts_with('"') {
            line
        } else {
            continue;
        };
        unquote(quoted, if in_text { &mut text } else { &mut id });
    }
    keep(&mut id, &mut text);
    catalog
}

fn unquote(quoted: &str, out: &mut String) {
    let inside = quoted
        .strip_prefix('"')
        .and_then(|q| q.strip_suffix('"'))
        .unwrap_or("");
    let mut chars = inside.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            },
            (c, false) => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalog_is_read() {
        let po = "msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n\n#: a.rs\nmsgid \"no \\\"{x}\\\"\"\nmsgstr \"kein \"\n\"„{x}“\"\n\nmsgid \"later\"\nmsgstr \"\"\n";
        let c = read(po, Language::German);
        assert_eq!(c.len(), 1);
        assert_eq!(c["no \"{x}\""], "kein „{x}“");
    }

    /// The web UI's tests check that they are complete, and that the placeholders are right.
    #[test]
    fn every_language_has_its_catalog() {
        let sizes: Vec<usize> = Language::ALL
            .into_iter()
            .filter_map(|l| catalog(l).map(Catalog::len))
            .collect();
        assert_eq!(sizes.len(), Language::ALL.len() - 1);
        assert!(sizes.iter().all(|n| *n == sizes[0]), "{sizes:?}");
    }
}
