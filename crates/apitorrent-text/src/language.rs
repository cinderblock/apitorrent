//! The languages there are, and which one the current work is for.

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Context, Poll};

/// A language that text can be shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    English,
    German,
    Spanish,
    French,
    BrazilianPortuguese,
    Russian,
    Arabic,
    SimplifiedChinese,
}

impl Language {
    pub const ALL: [Self; 8] = [
        Self::English,
        Self::German,
        Self::Spanish,
        Self::French,
        Self::BrazilianPortuguese,
        Self::Russian,
        Self::Arabic,
        Self::SimplifiedChinese,
    ];

    /// Its BCP 47 tag, the same as in the web UI.
    pub fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::German => "de",
            Self::Spanish => "es",
            Self::French => "fr",
            Self::BrazilianPortuguese => "pt-BR",
            Self::Russian => "ru",
            Self::Arabic => "ar",
            Self::SimplifiedChinese => "zh-Hans",
        }
    }

    /// The one for a tag such as `de-AT`, `pt`, or `zh_CN.UTF-8`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let tag = tag.split(['.', '@']).next().unwrap_or(tag);
        let mut parts = tag.trim().split(['-', '_']);
        let language = parts.next()?.to_ascii_lowercase();
        // Traditional Chinese, and European Portuguese: not what we have (as in the web UI).
        let other: &[&str] = match language.as_str() {
            "zh" => &["hant", "tw", "hk", "mo"],
            "pt" => &["pt", "ao", "mz"],
            _ => &[],
        };
        if parts.any(|p| other.contains(&p.to_ascii_lowercase().as_str())) {
            return None;
        }
        Self::ALL
            .into_iter()
            .find(|l| l.tag().split('-').next() == Some(language.as_str()))
    }

    /// The best one for an `Accept-Language` header.
    pub fn accepted(header: &str) -> Option<Self> {
        let mut wanted: Vec<(f32, &str)> = header
            .split(',')
            .take(32)
            .filter_map(|part| {
                let mut part = part.split(';');
                let tag = part.next()?.trim();
                let weight = part
                    .find_map(|p| p.trim().strip_prefix("q="))
                    .map_or(1.0, |q| q.trim().parse().unwrap_or(0.0));
                (weight > 0.0).then_some((weight, tag))
            })
            .collect();
        // Stable, so that equal ones stay in the order they were given.
        wanted.sort_by(|a, b| b.0.total_cmp(&a.0));
        wanted.into_iter().find_map(|(_, tag)| Self::from_tag(tag))
    }

    /// Written from right to left.
    pub fn is_rtl(self) -> bool {
        self == Self::Arabic
    }

    /// The plural form that the whole number `n` takes, by the CLDR's rules.
    pub(crate) fn form(self, n: u64) -> &'static str {
        let million = n != 0 && n.is_multiple_of(1_000_000);
        match self {
            Self::English | Self::German | Self::Spanish if n == 1 => "one",
            Self::French | Self::BrazilianPortuguese if n < 2 => "one",
            Self::Spanish | Self::French | Self::BrazilianPortuguese if million => "many",
            Self::Russian => match (n % 10, n % 100) {
                (1, h) if h != 11 => "one",
                (2..=4, h) if !(12..=14).contains(&h) => "few",
                _ => "many",
            },
            Self::Arabic => match (n, n % 100) {
                (0, _) => "zero",
                (1, _) => "one",
                (2, _) => "two",
                (_, 3..=10) => "few",
                (_, 11..=99) => "many",
                _ => "other",
            },
            _ => "other",
        }
    }
}

/// Whom the current work is for.
#[derive(Clone, Copy)]
enum For {
    /// Nobody in particular, so in the process's own language.
    Anyone,
    /// Someone who reads this language, or plain English.
    Reader(Option<Language>),
}

thread_local! {
    static CURRENT: Cell<For> = const { Cell::new(For::Anyone) };
}

/// One more than the index in [`Language::ALL`] of the process's language; 0 for none.
static DEFAULT: AtomicU8 = AtomicU8::new(0);

/// Write every [`crate::Text`] in `language`, wherever nothing else says for whom it is: for a
/// program that one person uses, such as the desktop app. A server leaves it alone.
pub fn set_default(language: Option<Language>) {
    let at = language.and_then(|l| Language::ALL.iter().position(|a| *a == l));
    let at = at.map_or(0, |i| u8::try_from(i + 1).expect("few languages"));
    DEFAULT.store(at, Ordering::Relaxed);
}

/// The language that a [`crate::Text`] is written in when it is serialized. Outside
/// [`in_language`] and [`with_language`] it is the process's ([`set_default`]). `None` is plain
/// English.
pub fn current() -> Option<Language> {
    match CURRENT.get() {
        For::Reader(language) => language,
        For::Anyone => {
            let at = usize::from(DEFAULT.load(Ordering::Relaxed));
            at.checked_sub(1).map(|i| Language::ALL[i])
        }
    }
}

struct Restore(For);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// Run `f` for someone who reads `language`.
pub fn with_language<T>(language: Option<Language>, f: impl FnOnce() -> T) -> T {
    let _restore = Restore(CURRENT.replace(For::Reader(language)));
    f()
}

/// Run `future` for someone who reads `language`. What it spawns isn't part of it.
pub fn in_language<F: Future>(language: Option<Language>, future: F) -> InLanguage<F> {
    InLanguage {
        language,
        future: Box::pin(future),
    }
}

/// See [`in_language`].
#[derive(Debug)]
pub struct InLanguage<F> {
    language: Option<Language>,
    future: Pin<Box<F>>,
}

impl<F: Future> Future for InLanguage<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let language = self.language;
        with_language(language, || self.future.as_mut().poll(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_finds_its_language() {
        for (tag, language) in [
            ("de-AT", Some(Language::German)),
            ("pt", Some(Language::BrazilianPortuguese)),
            ("zh_CN.UTF-8", Some(Language::SimplifiedChinese)),
            ("zh-Hant-TW", None),
            ("pt-PT", None),
            ("en-XA", Some(Language::English)),
            ("tlh", None),
            ("C", None),
            ("", None),
        ] {
            assert_eq!(Language::from_tag(tag), language, "{tag}");
        }
        for l in Language::ALL {
            assert_eq!(Language::from_tag(l.tag()), Some(l));
        }
    }

    #[test]
    fn the_header_goes_by_weight() {
        let accepted = Language::accepted;
        assert_eq!(accepted("nl, fr;q=0.5, ru;q=0.9"), Some(Language::Russian));
        assert_eq!(accepted("es, de"), Some(Language::Spanish));
        assert_eq!(accepted("de;q=0, *"), None);
        assert_eq!(accepted(""), None);
    }

    #[test]
    fn numbers_take_their_form() {
        let forms = |l: Language, n: &[u64]| n.iter().map(|n| l.form(*n)).collect::<Vec<_>>();
        assert_eq!(
            forms(Language::English, &[0, 1, 2]),
            ["other", "one", "other"]
        );
        assert_eq!(
            forms(Language::French, &[0, 2, 1_000_000]),
            ["one", "other", "many"]
        );
        assert_eq!(
            forms(Language::Russian, &[1, 11, 21, 3, 13, 5]),
            ["one", "many", "one", "few", "many", "many"]
        );
        assert_eq!(
            forms(Language::Arabic, &[0, 1, 2, 3, 11, 100, 103]),
            ["zero", "one", "two", "few", "many", "other", "few"]
        );
    }

    #[test]
    fn a_language_ends_with_its_work() {
        with_language(Some(Language::German), || {
            assert_eq!(current(), Some(Language::German));
            with_language(None, || assert_eq!(current(), None));
            assert_eq!(current(), Some(Language::German));
        });
        assert_eq!(current(), None);
    }
}
