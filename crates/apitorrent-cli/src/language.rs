//! The language to talk to a person in: their terminal's, or else their system's.

use apitorrent_text::{Language, set_default};

/// Say everything in the person's language from here on.
pub(crate) fn use_theirs() {
    let named = ["LC_ALL", "LC_MESSAGES", "LANG"].map(|v| std::env::var(v).ok());
    set_default(chosen(named, sys_locale::get_locales()));
}

/// Plain English, whoever asks: for output that a program reads.
pub(crate) fn use_plain_english() {
    set_default(None);
}

/// `named`: what the environment says, most important first. It decides alone when it says
/// anything, as in other commands: with `LC_ALL=C` the answer is English everywhere.
fn chosen(
    named: impl IntoIterator<Item = Option<String>>,
    mut system: impl Iterator<Item = String>,
) -> Option<Language> {
    let named = named.into_iter().flatten().find(|l| !l.is_empty());
    let language = match named {
        Some(l) => Language::from_tag(&tag(&l)),
        None => system.find_map(|l| Language::from_tag(&tag(&l))),
    };
    // English needs no translating, and none of the marks that come with it.
    language.filter(|l| *l != Language::English)
}

/// `pt_BR.UTF-8` and `ca_ES@valencia`, as the web names languages.
fn tag(locale: &str) -> String {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    name.replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_goes_before_the_system() {
        let choose = |named: [&str; 3], system: &[&str]| {
            let named = named.map(|n| (!n.is_empty()).then(|| n.to_owned()));
            chosen(named, system.iter().map(|&s| s.to_owned()))
        };
        assert_eq!(
            choose(["", "", "de_DE.UTF-8"], &["fr-FR"]),
            Some(Language::German)
        );
        assert_eq!(
            choose(["pt_BR.UTF-8", "", "de_DE"], &[]),
            Some(Language::BrazilianPortuguese)
        );
        assert_eq!(choose(["C", "", "de_DE"], &["fr-FR"]), None);
        assert_eq!(choose(["", "en_US.UTF-8", ""], &["fr-FR"]), None);
        assert_eq!(
            choose(["", "", ""], &["nl-NL", "ru-RU", "de"]),
            Some(Language::Russian)
        );
        assert_eq!(choose(["", "", ""], &["en-US", "ru-RU"]), None);
        assert_eq!(choose(["", "", ""], &[]), None);
    }
}
