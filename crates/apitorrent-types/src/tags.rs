//! Tags: any number of words that describe a torrent, next to its one label.
//!
//! A label decides things (the torrent's group, the folder a new one goes to); tags only
//! describe, so a torrent can have many. Like labels they belong to a torrent in one space,
//! compare exactly (`HD` isn't `hd`), and exist while a torrent has them.

use apitorrent_text::{Text, text};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The longest tag, in characters.
pub const MAX_TAG_CHARS: usize = 100;
/// The most tags on one torrent.
pub const MAX_TAGS: usize = 100;

/// A change to a torrent's tags: replace them, then take some off, then put some on. What
/// isn't named stays, so many torrents can change without losing their other tags.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct TagEdit {
    /// Replace every tag with these.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub set: Option<Vec<String>>,
    /// Take these off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub remove: Vec<String>,
    /// Put these on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub add: Vec<String>,
}

impl TagEdit {
    /// The edit that replaces every tag with `tags`.
    #[must_use]
    pub fn replace(tags: Vec<String>) -> Self {
        Self {
            set: Some(tags),
            ..Self::default()
        }
    }

    /// Whether the edit changes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.set.is_none() && self.remove.is_empty() && self.add.is_empty()
    }

    /// `current` with this edit made.
    ///
    /// # Errors
    /// What is wrong with a tag it puts on, or that there would be too many.
    pub fn apply(&self, current: &[String]) -> Result<Vec<String>, Text> {
        let mut tags = match &self.set {
            Some(set) => checked(set)?,
            None => current.to_vec(),
        };
        tags.retain(|t| !self.remove.iter().any(|r| r.trim() == t));
        tags.extend(checked(&self.add)?);
        sorted(tags)
    }
}

/// Tags as they are kept: trimmed, sorted, each once, without empty ones.
///
/// # Errors
/// What is wrong with one of them, or that there are too many.
pub fn checked(tags: &[String]) -> Result<Vec<String>, Text> {
    let mut out = Vec::with_capacity(tags.len());
    for tag in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if tag.contains(',') {
            return Err(text!("the tag \"{tag}\" has a comma in it", tag));
        }
        if tag.chars().any(char::is_control) {
            return Err(text!(
                "the tag \"{tag}\" has a control character in it",
                tag
            ));
        }
        if tag.chars().count() > MAX_TAG_CHARS {
            return Err(text!(
                "a tag is longer than {most} characters",
                most = MAX_TAG_CHARS
            ));
        }
        out.push(tag.to_owned());
    }
    sorted(out)
}

fn sorted(mut tags: Vec<String>) -> Result<Vec<String>, Text> {
    tags.sort();
    tags.dedup();
    if tags.len() > MAX_TAGS {
        return Err(text!(
            "a torrent can have at most {most} tags",
            most = MAX_TAGS
        ));
    }
    Ok(tags)
}

/// Another client's tags as apitorrent can keep them. Nothing is refused: a comma or a
/// control character becomes a space, and what is too long or too many is cut.
#[must_use]
pub fn imported(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags
        .iter()
        .map(|t| {
            let words = t
                .split(|c: char| c == ',' || c.is_control() || c.is_whitespace())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            words.chars().take(MAX_TAG_CHARS).collect::<String>()
        })
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out.truncate(MAX_TAGS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|&t| t.to_owned()).collect()
    }

    #[test]
    fn kept_trimmed_sorted_and_once() {
        assert_eq!(
            checked(&v(&[" hd ", "", "archive", "hd", "HD"])).unwrap(),
            v(&["HD", "archive", "hd"])
        );
    }

    #[test]
    fn what_cannot_be_a_tag() {
        assert!(checked(&v(&["a,b"])).is_err());
        assert!(checked(&v(&["a\nb"])).is_err());
        assert!(checked(&["é".repeat(MAX_TAG_CHARS)]).is_ok());
        assert!(checked(&["é".repeat(MAX_TAG_CHARS + 1)]).is_err());
        let many: Vec<String> = (0..=MAX_TAGS).map(|n| n.to_string()).collect();
        assert!(checked(&many).is_err());
        assert!(checked(&many[1..]).is_ok());
    }

    #[test]
    fn an_edit_keeps_what_it_does_not_name() {
        let now = v(&["a", "b"]);
        let edit = TagEdit {
            remove: v(&[" a", "z"]),
            add: v(&["c ", "b"]),
            ..TagEdit::default()
        };
        assert_eq!(edit.apply(&now).unwrap(), v(&["b", "c"]));
        assert_eq!(TagEdit::default().apply(&now).unwrap(), now);
        assert!(TagEdit::default().is_empty());
        assert_eq!(TagEdit::replace(v(&["x"])).apply(&now).unwrap(), v(&["x"]));
        assert_eq!(TagEdit::replace(Vec::new()).apply(&now).unwrap(), v(&[]));
        let bad = TagEdit {
            add: v(&["a,b"]),
            ..TagEdit::default()
        };
        assert!(bad.apply(&now).is_err());
    }

    #[test]
    fn too_many_after_an_edit() {
        let now: Vec<String> = (0..MAX_TAGS).map(|n| n.to_string()).collect();
        let one = TagEdit {
            add: v(&["more"]),
            ..TagEdit::default()
        };
        assert!(one.apply(&now).is_err());
        let swap = TagEdit {
            remove: v(&["0"]),
            ..one
        };
        assert!(swap.apply(&now).is_ok());
    }

    #[test]
    fn imported_tags_are_made_to_fit() {
        assert_eq!(
            imported(&v(&["Action, Drama", " hd ", "a\tb", ",", "hd"])),
            v(&["Action Drama", "a b", "hd"])
        );
        assert_eq!(imported(&["x".repeat(300)])[0].len(), MAX_TAG_CHARS);
    }

    #[test]
    fn json_leaves_out_what_is_not_changed() {
        let edit: TagEdit = serde_json::from_str(r#"{"add":["x"]}"#).unwrap();
        assert_eq!(serde_json::to_string(&edit).unwrap(), r#"{"add":["x"]}"#);
        assert_eq!(
            serde_json::to_string(&TagEdit::replace(Vec::new())).unwrap(),
            r#"{"set":[]}"#
        );
    }
}
