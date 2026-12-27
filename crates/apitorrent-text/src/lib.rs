//! Text for people, in their language.
//!
//! What the server has to say (why something failed, say) is written once, in English, where it
//! happens:
//!
//! ```
//! use apitorrent_text::text;
//!
//! let path = "/srv/media";
//! let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
//! let why = text!("can't read {path}", path; e);
//! assert_eq!(why.to_string(), "can't read /srv/media: permission denied");
//! ```
//!
//! What comes after the `;` is the *detail*: the words of the system, of a tracker, or of another
//! program. It stays as it is, in any language.
//!
//! A [`Text`] keeps its template and its values, and becomes a string when it is serialized, in
//! the language of whoever asked ([`in_language`]). [`Display`](std::fmt::Display) is always
//! English, for logs. `bun run i18n:extract` finds every `text!` in the source, and puts it in
//! the catalogs in `locales/` (see `docs/translating.md`).

mod catalog;
#[doc(hidden)]
pub mod detail;
mod isolate;
mod language;
mod template;

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::Deserializer;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

pub use language::{InLanguage, Language, current, in_language, set_default, with_language};
#[doc(hidden)]
pub use template::fits;

/// What `english`, a text without placeholders, is in the current language, if that has it. For
/// words that don't come from a [`text!`]; the extraction has to find those some other way.
pub fn translated(english: &str) -> Option<&'static str> {
    catalog::translation(current()?, english)
}

/// Comes before the detail in a text written for someone, so that a client can set the detail
/// apart. It is invisible (U+2063, "invisible separator").
pub const DETAIL: char = '\u{2063}';

/// Something to tell a person. Cheap to clone.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Text(Arc<Parts>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Parts {
    /// The English, with `{name}` and `{count, plural, one {…} other {…}}`. Empty when there is
    /// only a detail.
    template: Cow<'static, str>,
    values: Vec<(Cow<'static, str>, Value)>,
    detail: Option<Value>,
    /// The template in other languages, when it isn't in our catalogs: a plugin's.
    said: Vec<(Language, String)>,
}

/// The longest template taken from a plugin, in bytes: writing one nests as deep as its plurals.
const MAX_FOREIGN: usize = 4096;

/// What goes in a placeholder.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Value {
    /// A name, a path, or anything else that isn't translated.
    Plain(String),
    Number(u64),
    Text(Text),
}

/// A [`Text`] from a template in the source.
///
/// `text!("…{name}…", name)` takes a variable, `text!("…{name}…", name = expression)` anything
/// else, and `text!("…"; detail)` ends with someone else's words. The template must be a literal:
/// it is found by reading the source. A placeholder without a value, or the other way around,
/// doesn't compile.
#[macro_export]
macro_rules! text {
    ($template:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::text!($template $(, $name $(= $value)?)* ;)
    };
    ($template:literal $(, $name:ident $(= $value:expr)?)* ; $($detail:expr)?) => {{
        const _: () = assert!(
            $crate::fits($template, &[$(stringify!($name)),*]),
            "the template's placeholders aren't the values given"
        );
        #[allow(unused_mut, reason = "without a detail")]
        let mut text = $crate::Text::from_template(
            $template,
            vec![$((stringify!($name), $crate::text!(@value $name $(= $value)?))),*],
        );
        $(
            text = text.with_detail({
                #[allow(unused_imports, reason = "one of them")]
                use $crate::detail::{Ours as _, Words as _};
                (&$crate::detail::Detail(&$detail)).value()
            });
        )?
        text
    }};
    (@value $name:ident) => { $crate::ToValue::to_value(&$name) };
    (@value $name:ident = $value:expr) => { $crate::ToValue::to_value(&$value) };
}

impl Text {
    #[doc(hidden)]
    pub fn from_template(template: &'static str, values: Vec<(&'static str, Value)>) -> Self {
        Self(Arc::new(Parts {
            template: Cow::Borrowed(template),
            values: values
                .into_iter()
                .map(|(n, v)| (Cow::Borrowed(n), v))
                .collect(),
            detail: None,
            said: Vec::new(),
        }))
        .in_order()
    }

    /// By name, so that equal texts are equal wherever they come from.
    fn in_order(mut self) -> Self {
        Arc::make_mut(&mut self.0)
            .values
            .sort_by(|a, b| a.0.cmp(&b.0));
        self
    }

    /// Words that aren't ours to translate, with nothing around them.
    pub fn raw(words: impl fmt::Display) -> Self {
        Self(Arc::new(Parts {
            template: Cow::Borrowed(""),
            values: Vec::new(),
            detail: Some(Value::Plain(words.to_string())),
            said: Vec::new(),
        }))
    }

    #[doc(hidden)]
    #[must_use]
    pub fn with_detail(mut self, detail: Value) -> Self {
        if detail != Value::Plain(String::new()) {
            Arc::make_mut(&mut self.0).detail = Some(detail);
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.is_raw() && self.words().is_empty()
    }

    /// The bytes it holds on the heap, about.
    pub fn heap_size(&self) -> u64 {
        let p = &*self.0;
        let of = |v: &Value| match v {
            Value::Plain(s) => s.len() as u64,
            Value::Number(_) => 0,
            Value::Text(t) => t.heap_size(),
        };
        let own =
            size_of::<Parts>() + p.values.capacity() * size_of::<(Cow<'static, str>, Value)>();
        own as u64
            + p.said.iter().map(|(_, s)| s.len() as u64).sum::<u64>()
            + p.values.iter().map(|(_, v)| of(v)).sum::<u64>()
            + p.detail.as_ref().map_or(0, of)
    }

    /// The same with every name, path and foreign word in it passed through `change`, to hide a
    /// secret, say.
    #[must_use]
    pub fn map_words(&self, change: &dyn Fn(&str) -> String) -> Self {
        let map = |v: &Value| match v {
            Value::Plain(s) => Value::Plain(change(s)),
            Value::Number(n) => Value::Number(*n),
            Value::Text(t) => Value::Text(t.map_words(change)),
        };
        let p = &*self.0;
        Self(Arc::new(Parts {
            template: p.template.clone(),
            values: p.values.iter().map(|(k, v)| (k.clone(), map(v))).collect(),
            detail: p.detail.as_ref().map(map),
            said: p.said.clone(),
        }))
    }

    /// What `e` says: the message of ours that caused it, if there is one, or else its own words
    /// and those of its causes, which often say more ("error sending request").
    pub fn of(e: &(dyn std::error::Error + 'static)) -> Self {
        let mut cause = Some(e);
        while let Some(c) = cause {
            if let Some(ours) = c.downcast_ref::<Text>() {
                return ours.clone();
            }
            let io = c.downcast_ref::<std::io::Error>();
            if let Some(Value::Text(ours)) = io.map(ToValue::to_value) {
                return ours;
            }
            if let Some(ours) = printed(c) {
                return ours;
            }
            cause = c.source();
        }
        let mut words = e.to_string();
        let mut cause = e.source();
        while let Some(c) = cause {
            let more = c.to_string();
            if !words.contains(&more) {
                words.push_str(": ");
                words.push_str(&more);
            }
            cause = c.source();
        }
        Self::raw(words)
    }

    /// The same with someone else's words after it.
    #[must_use]
    pub fn with_words(self, words: impl fmt::Display) -> Self {
        self.with_detail(Value::Plain(words.to_string()))
    }

    /// Whether it is only someone else's words.
    pub fn is_raw(&self) -> bool {
        self.0.template.is_empty()
    }

    /// Someone else's words, if it ends with any.
    fn words(&self) -> &str {
        match &self.0.detail {
            Some(Value::Plain(words)) => words,
            _ => "",
        }
    }

    /// It in `language`, or in English where that has no translation.
    pub fn in_language(&self, language: Language) -> String {
        self.write(Some(language))
    }

    /// It in the current language, for a program that shows it itself, such as in a menu.
    pub fn shown(&self) -> String {
        self.write(current()).replace(DETAIL, "")
    }

    fn write(&self, language: Option<Language>) -> String {
        let mut out = String::new();
        let mut details = Vec::new();
        self.sentence(language, &mut out, &mut details);
        if !details.is_empty() {
            if !out.is_empty() {
                out.push_str(colon(language));
                if language.is_some() {
                    out.push(DETAIL);
                }
            }
            for (i, d) in details.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                out.push_str(&isolate::value(d, language));
            }
        }
        out
    }

    /// The part in our words. The details of the texts in it all go to the end.
    fn sentence<'a>(
        &'a self,
        language: Option<Language>,
        out: &mut String,
        details: &mut Vec<&'a str>,
    ) {
        let Parts {
            template,
            values,
            detail,
            said,
        } = &*self.0;
        let translated = language.and_then(|l| {
            let own = said.iter().find(|(of, _)| *of == l);
            own.map(|(_, s)| s.as_str())
                .or_else(|| catalog::translation(l, template))
        });
        let (shown, language_of) = match &translated {
            Some(t) => (*t, language.unwrap_or(Language::English)),
            None => (&**template, Language::English),
        };
        template::write(shown, language_of, out, &mut |name, out| {
            match values.iter().find(|(n, _)| n == name).map(|(_, v)| v) {
                // A raw one belongs in its place: it would leave a hole.
                Some(Value::Text(t)) if t.is_raw() => {
                    out.push_str(&isolate::value(t.words(), language));
                    None
                }
                Some(Value::Text(t)) => {
                    t.sentence(language, out, details);
                    None
                }
                Some(Value::Plain(s)) => {
                    out.push_str(&isolate::value(s, language));
                    None
                }
                Some(Value::Number(n)) => {
                    out.push_str(&n.to_string());
                    Some(*n)
                }
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                    None
                }
            }
        });
        match detail {
            Some(Value::Plain(words)) => details.push(words),
            Some(Value::Text(t)) => {
                // Only someone's words get theirs at the end.
                if !t.is_raw() {
                    out.push_str(colon(language));
                }
                t.sentence(language, out, details);
            }
            Some(Value::Number(_)) | None => {}
        }
    }

    /// For the database: with its parts, so that it can be read in any language later.
    pub fn to_stored(&self) -> String {
        if self.is_raw() {
            return self.words().to_owned();
        }
        self.to_json().to_string()
    }

    /// From the database, or from another server's answer. One that isn't from
    /// [`Text::to_stored`] is taken as it is.
    pub fn from_stored(stored: &str) -> Self {
        serde_json::from_str::<serde_json::Value>(stored)
            .ok()
            .and_then(|v| Self::from_json(&v))
            .unwrap_or_else(|| Self::raw(stored))
    }

    /// A plugin's text, as its SDK writes one: like [`Text::to_stored`], as JSON. `translation`
    /// has the plugin's own translations, which stay with the text; ours are there for what we
    /// told the plugin. `hide` takes secrets out of all of it. `None` when it isn't one.
    pub fn from_plugin(
        json: &serde_json::Value,
        translation: &dyn Fn(Language, &str) -> Option<String>,
        hide: &dyn Fn(&str) -> String,
    ) -> Option<Self> {
        Self::from_json(json)?.adopted(translation, hide)
    }

    fn adopted(
        mut self,
        translation: &dyn Fn(Language, &str) -> Option<String>,
        hide: &dyn Fn(&str) -> String,
    ) -> Option<Self> {
        let adopt = |v: &mut Value| {
            match v {
                Value::Plain(s) => *s = hide(s),
                Value::Number(_) => {}
                Value::Text(t) => *t = std::mem::take(t).adopted(translation, hide)?,
            }
            Some(())
        };
        let p = Arc::make_mut(&mut self.0);
        if p.template.len() > MAX_FOREIGN {
            return None;
        }
        p.said.clear();
        if !p.template.is_empty() {
            for l in Language::ALL {
                match translation(l, &p.template) {
                    Some(said) if said.len() <= MAX_FOREIGN && l.is_rtl() => {
                        p.said.push((l, isolate::terms(&said)));
                    }
                    Some(said) if said.len() <= MAX_FOREIGN => p.said.push((l, said)),
                    _ => {}
                }
            }
        }
        let shown = hide(&p.template);
        if shown != *p.template {
            p.template = Cow::Owned(shown);
        }
        for (_, v) in &mut p.values {
            adopt(v)?;
        }
        if let Some(d) = &mut p.detail {
            adopt(d)?;
        }
        Some(self)
    }

    fn to_json(&self) -> serde_json::Value {
        let mut o = serde_json::Map::new();
        o.insert("text".to_owned(), (*self.0.template).into());
        if !self.0.values.is_empty() {
            let values = (self.0.values.iter()).map(|(n, v)| (n.clone().into_owned(), v.to_json()));
            o.insert(
                "values".to_owned(),
                values.collect::<serde_json::Map<_, _>>().into(),
            );
        }
        if let Some(d) = &self.0.detail {
            o.insert("detail".to_owned(), d.to_json());
        }
        if !self.0.said.is_empty() {
            let said = (self.0.said.iter()).map(|(l, s)| (l.tag().to_owned(), s.as_str().into()));
            o.insert(
                "said".to_owned(),
                said.collect::<serde_json::Map<_, _>>().into(),
            );
        }
        o.into()
    }

    fn from_json(json: &serde_json::Value) -> Option<Self> {
        let o = json.as_object()?;
        let template = o.get("text")?.as_str()?.to_owned();
        let mut values = Vec::new();
        for (name, v) in o
            .get("values")
            .and_then(|v| v.as_object())
            .into_iter()
            .flatten()
        {
            values.push((Cow::Owned(name.clone()), Value::from_json(v)?));
        }
        let detail = o.get("detail").and_then(Value::from_json);
        let said = o.get("said").and_then(|v| v.as_object());
        let said = Language::ALL.into_iter().filter_map(|l| {
            let said = said?.get(l.tag())?.as_str()?;
            Some((l, said.to_owned()))
        });
        let text = Self(Arc::new(Parts {
            template: Cow::Owned(template),
            values,
            detail,
            said: said.collect(),
        }));
        Some(text.in_order())
    }
}

/// Nothing to say.
impl Default for Text {
    fn default() -> Self {
        Self::raw("")
    }
}

impl Value {
    fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Plain(s) => s.as_str().into(),
            Self::Number(n) => (*n).into(),
            Self::Text(t) => t.to_json(),
        }
    }

    fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(match v {
            serde_json::Value::String(s) => Self::Plain(s.clone()),
            serde_json::Value::Number(n) => Self::Number(n.as_u64()?),
            other => Self::Text(Text::from_json(other)?),
        })
    }
}

/// What comes between our words and someone else's.
fn colon(language: Option<Language>) -> &'static str {
    match language {
        Some(Language::French) => "\u{a0}: ",
        Some(Language::SimplifiedChinese) => "：",
        _ => ": ",
    }
}

/// English.
impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        PRINTED.with_borrow_mut(|printed| {
            if let Printed::Nothing = printed {
                *printed = Printed::First(self.clone());
            }
        });
        f.pad(&self.write(None))
    }
}

/// What was printed while [`printed`] looks.
enum Printed {
    NotLooking,
    Nothing,
    First(Text),
}

thread_local! {
    static PRINTED: RefCell<Printed> = const { RefCell::new(Printed::NotLooking) };
}

/// The text of ours that is all `e` prints, as most of our error types do. They can't be asked
/// for it, because here their type isn't known.
fn printed(e: &dyn std::error::Error) -> Option<Text> {
    struct Stop;
    impl Drop for Stop {
        fn drop(&mut self) {
            PRINTED.set(Printed::NotLooking);
        }
    }
    let _stop = Stop;
    PRINTED.set(Printed::Nothing);
    let words = e.to_string();
    match PRINTED.replace(Printed::NotLooking) {
        Printed::First(text) if !text.is_raw() && text.write(None) == words => Some(text),
        _ => None,
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.write(None), f)
    }
}

thread_local! {
    static STORING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `write`, which serializes something to keep: every [`Text`] in it goes in as
/// [`Text::to_stored`] has it, so that it can be read in any language later.
pub fn storing<T>(write: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            STORING.set(self.0);
        }
    }
    let _back = Back(STORING.replace(true));
    write()
}

/// A string, in the language of whoever asked. To keep one, use [`Text::to_stored`] or
/// [`storing`].
impl Serialize for Text {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if STORING.get() {
            return s.serialize_str(&self.to_stored());
        }
        s.serialize_str(&self.write(current()))
    }
}

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(|s| Self::from_stored(&s))
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.write(None) == other
    }
}

impl PartialEq<String> for Text {
    fn eq(&self, other: &String) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self == *other
    }
}

impl ts_rs::TS for Text {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;

    fn name(_: &ts_rs::Config) -> String {
        "string".to_owned()
    }

    fn inline(_: &ts_rs::Config) -> String {
        "string".to_owned()
    }
}

impl utoipa::PartialSchema for Text {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        String::schema()
    }
}

impl utoipa::ToSchema for Text {}

#[cfg(feature = "rusqlite")]
impl rusqlite::ToSql for Text {
    fn to_sql(&self, a: rusqlite::types::Assign<'_>) -> rusqlite::Result<()> {
        self.to_stored().to_sql(a)
    }
}

#[cfg(feature = "rusqlite")]
impl rusqlite::types::FromSql for Text {
    fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        v.as_str().map(Self::from_stored)
    }
}

/// All of them as one: "a, b, and c".
#[must_use]
pub fn all_of(parts: Vec<Text>) -> Text {
    let many = parts.len() > 2;
    let mut parts = parts.into_iter();
    let Some(mut so_far) = parts.next() else {
        return Text::default();
    };
    while let Some(next) = parts.next() {
        so_far = match (parts.len(), many) {
            (0, true) => text!("{list}, and {last}", list = so_far, last = next),
            (0, false) => text!("{first} and {second}", first = so_far, second = next),
            _ => text!("{list}, {next}", list = so_far, next),
        };
    }
    so_far
}

/// Several messages in a row, in one: "a; b; c".
#[must_use]
pub fn in_a_row(parts: impl IntoIterator<Item = Text>) -> Text {
    let all = parts.into_iter();
    all.reduce(|before, next| text!("{before}; {next}", before, next))
        .unwrap_or_default()
}

/// A translation that came from elsewhere, such as a plugin's, as a reader of `language` gets it:
/// in one that runs from right to left, its Latin terms don't reorder the text around them.
#[must_use]
pub fn arranged(translation: &str, language: Language) -> Cow<'_, str> {
    if language.is_rtl() {
        isolate::terms(translation).into()
    } else {
        translation.into()
    }
}

/// For an error of ours that has a `text(&self) -> Text`: its use in another text.
#[macro_export]
macro_rules! told {
    ($($error:ty),+ $(,)?) => {$(
        impl $crate::ToValue for $error {
            fn to_value(&self) -> $crate::Value {
                $crate::Value::Text(self.text())
            }
        }

        impl ::std::convert::From<$error> for $crate::Text {
            fn from(e: $error) -> Self {
                e.text()
            }
        }

        impl ::std::convert::From<&$error> for $crate::Text {
            fn from(e: &$error) -> Self {
                e.text()
            }
        }
    )+};
}

/// For a name of something, such as an address or a protocol: the same in every language.
#[macro_export]
macro_rules! named {
    ($($name:ty),+ $(,)?) => {$(
        impl $crate::ToValue for $name {
            fn to_value(&self) -> $crate::Value {
                $crate::Value::Plain(self.to_string())
            }
        }
    )+};
}

/// What can go in a placeholder. An error isn't one: its words are someone else's, so they are a
/// detail, or a [`Text::raw`].
pub trait ToValue {
    fn to_value(&self) -> Value;
}

/// So that an [`std::io::Error`] can carry one.
impl std::error::Error for Text {}

/// The system's words, or the text it carries.
impl ToValue for std::io::Error {
    fn to_value(&self) -> Value {
        let ours = self.get_ref().and_then(|e| e.downcast_ref::<Text>());
        ours.map_or_else(|| Value::Plain(self.to_string()), ToValue::to_value)
    }
}

impl From<std::io::Error> for Text {
    fn from(e: std::io::Error) -> Self {
        Self::from(&e)
    }
}

impl From<&std::io::Error> for Text {
    fn from(e: &std::io::Error) -> Self {
        match e.to_value() {
            Value::Text(ours) => ours,
            _ => Self::raw(e),
        }
    }
}

impl<T: ToValue + ?Sized> ToValue for &mut T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ToValue + ?Sized> ToValue for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl ToValue for Text {
    fn to_value(&self) -> Value {
        Value::Text(self.clone())
    }
}

impl ToValue for Path {
    fn to_value(&self) -> Value {
        Value::Plain(self.display().to_string())
    }
}

impl ToValue for PathBuf {
    fn to_value(&self) -> Value {
        self.as_path().to_value()
    }
}

macro_rules! plain {
    ($($t:ty),*) => {$(
        impl ToValue for $t {
            fn to_value(&self) -> Value {
                Value::Plain(self.to_string())
            }
        }
    )*};
}

plain!(
    str,
    String,
    Cow<'_, str>,
    std::path::Display<'_>,
    fmt::Arguments<'_>,
    char,
    f64,
    IpAddr,
    SocketAddr
);

macro_rules! numbers {
    ($($t:ty),*) => {$(
        impl ToValue for $t {
            fn to_value(&self) -> Value {
                // Below zero there is no plural to choose.
                u64::try_from(*self).map_or_else(|_| Value::Plain(self.to_string()), Value::Number)
            }
        }
    )*};
}

numbers!(u8, u16, u32, u64, usize, i32, i64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_english_until_someone_asks() {
        let name = "ubuntu.iso";
        let t = text!("{count, plural, one {# file} other {# files}} of {name}", count = 2, name; "EIO");
        assert_eq!(t.to_string(), "2 files of ubuntu.iso: EIO");
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            "\"2 files of ubuntu.iso: EIO\""
        );
        assert_eq!(
            text!("{count, plural, one {# file} other {# files}}", count = 1),
            "1 file"
        );
    }

    #[test]
    fn the_detail_is_marked_for_a_reader() {
        let t = text!("nothing like this is translated"; "EIO");
        let json = with_language(Some(Language::German), || {
            serde_json::to_string(&t).unwrap()
        });
        assert_eq!(json, "\"nothing like this is translated: \u{2063}EIO\"");
    }

    #[test]
    fn details_of_nested_texts_go_to_the_end() {
        let inner = text!("the file can't be read"; "EIO");
        let t = text!("{name}: {inner}, so it stays", name = "a", inner);
        assert_eq!(t, "a: the file can't be read, so it stays: EIO");
        let t = text!("it stays"; text!("the file can't be read"; "EIO"));
        assert_eq!(t, "it stays: the file can't be read: EIO");
        assert_eq!(Text::from_stored(&t.to_stored()), t);
        let t = text!("{who} said: {what}", who = "x", what = Text::raw("no"));
        assert_eq!(t, "x said: no");
        let t = text!("it failed"; Text::raw("no"));
        assert_eq!(t, "it failed: no");
    }

    #[test]
    fn it_survives_the_database() {
        let inner = text!("the file can't be read"; "EIO");
        let t = text!("{name}: {inner} {n}", name = "a", inner, n = 3u8);
        assert_eq!(Text::from_stored(&t.to_stored()), t);
        for old in ["the disk is full", "", "{\"a\": 1}", "12"] {
            assert_eq!(Text::from_stored(old).to_string(), old);
        }
        assert_eq!(
            Text::raw("the disk is full").to_stored(),
            "the disk is full"
        );
    }

    #[test]
    fn our_message_is_found_inside_an_error() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("it failed")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let ours = text!("the proxy didn't answer");
        let e = Outer(std::io::Error::other(ours.clone()));
        assert_eq!(Text::of(&e), ours);
        let e = Outer(std::io::Error::other("EIO"));
        assert_eq!(Text::of(&e), Text::raw("it failed: EIO"));
    }

    #[test]
    fn an_error_that_prints_our_message_says_it() {
        #[derive(Debug)]
        struct Ours(&'static str, Text);
        impl fmt::Display for Ours {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}{}", self.0, self.1)
            }
        }
        impl std::error::Error for Ours {}
        let why = text!("{name} is gone", name = "a"; "EIO");
        assert_eq!(Text::of(&Ours("", why.clone())), why);
        let outer = text!("it failed: {why}", why);
        assert_eq!(Text::of(&Ours("", outer.clone())), outer);
        // Not when it says more than that.
        let more = Text::of(&Ours("then ", why));
        assert_eq!(more, Text::raw("then a is gone: EIO"));
    }

    #[test]
    fn it_survives_inside_stored_json() {
        let t = vec![(1, text!("{name} is gone", name = "a"; "EIO"))];
        let kept = storing(|| serde_json::to_string(&t).unwrap());
        assert_eq!(serde_json::from_str::<Vec<(i32, Text)>>(&kept).unwrap(), t);
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"[[1,"a is gone: EIO"]]"#
        );
    }

    #[test]
    fn a_plugins_text_brings_its_translations() {
        let json = serde_json::json!({
            "text": "{host} answered {why}",
            "values": { "host": "key.example", "why": { "text": "with {n}", "values": { "n": 404 } } },
            "detail": "EIO key",
        });
        let said = |l: Language, english: &str| {
            let german = match english {
                "{host} answered {why}" => "{host} antwortete {why}",
                "with {n}" => "mit {n}",
                _ => return None,
            };
            (l == Language::German).then(|| german.to_owned())
        };
        let t = Text::from_plugin(&json, &said, &|s| s.replace("key", "…")).unwrap();
        assert_eq!(t, "….example answered with 404: EIO …");
        let german = "….example antwortete mit 404: \u{2063}EIO …";
        assert_eq!(t.in_language(Language::German), german);
        // Wherever it is kept, or put.
        let kept = Text::from_stored(&t.to_stored());
        assert_eq!(kept, t);
        let outer = text!("{name}: {kept}", name = "a", kept);
        assert_eq!(outer.in_language(Language::German), format!("a: {german}"));
        assert_eq!(
            t.in_language(Language::French),
            "….example answered with 404\u{a0}: \u{2063}EIO …"
        );
    }

    #[test]
    fn a_plugins_text_is_not_trusted() {
        let read = |json| Text::from_plugin(&json, &|_, _| None, &str::to_owned);
        assert_eq!(read(serde_json::json!("words")), None);
        let deep = "{n, plural, other {".repeat(10_000);
        assert_eq!(read(serde_json::json!({ "text": deep })), None);
        for odd in ["{", "}", "{n", "{n, plural, other {", "#}{é", "{,}", ""] {
            let t = read(serde_json::json!({ "text": odd, "values": { "n": 1 } })).unwrap();
            let _ = (t.to_string(), t.in_language(Language::Arabic));
        }
    }

    #[test]
    fn templates_and_values_must_fit() {
        assert!(fits("a {b} c", &["b"]));
        assert!(fits(
            "{n, plural, one {# in {d}} other {# in {d}}}",
            &["n", "d"]
        ));
        assert!(!fits("a {b} c", &[]));
        assert!(!fits("a c", &["b"]));
        assert!(!fits("a {b c", &["b"]));
        assert!(!fits("a {bc}", &["b"]));
    }
}
