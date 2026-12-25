//! `tag.config` and `categories.config`: which downloads have a tag, and the options of tags
//! and categories.

use apitorrent_text::Text;
use std::collections::HashMap;

use apitorrent_bencode::{Dict, List, Value};
use data_encoding::BASE32_NOPAD;

use super::{Error, Install, dicts, int, list_of, read, text, thousandths};

/// The type of the tags the user makes. The others are the client's own, by state or tracker.
const MANUAL: &[u8] = b"3";
/// A tag's folder is for the data, not only for the `.torrent`.
const MOVES_DATA: i64 = 1;

#[derive(Debug, Clone, Default)]
pub(super) struct Tag {
    pub name: String,
    /// Where its downloads go once they finish.
    pub move_completed: Option<String>,
    notes: Vec<Text>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Tags {
    /// In the order they were made.
    tags: Vec<Tag>,
    /// The tags of each download, by its id.
    by_id: HashMap<String, Vec<usize>>,
    categories: Vec<Text>,
}

impl Tags {
    pub(super) fn read(install: &Install) -> Result<Self, Error> {
        let mut out = Self::default();
        let name = "tag.config";
        if let Some(bytes) = read(&install.files, &install.dir, name)? {
            out.add_tags(&list_of(install, name, &bytes)?);
        }
        let name = "categories.config";
        if let Some(bytes) = read(&install.files, &install.dir, name)? {
            out.add_categories(&list_of(install, name, &bytes)?);
        }
        Ok(out)
    }

    fn add_tags(&mut self, root: &Dict<'_>) {
        let Some(manual) = root.get_dict(MANUAL) else {
            return;
        };
        // Its options are beside the tags, whose names are numbers.
        let mut tags: Vec<(u32, &Dict<'_>)> = manual
            .iter()
            .filter_map(|(key, tag)| {
                Some((std::str::from_utf8(key).ok()?.parse().ok()?, tag.as_dict()?))
            })
            .collect();
        tags.sort_unstable_by_key(|(id, _)| *id);
        for (_, tag) in tags {
            let Some(name) = text(tag, b"n") else {
                continue;
            };
            let options = tag.get_dict(b"c");
            for hash in tag
                .get_list(b"o")
                .into_iter()
                .flat_map(List::iter)
                .filter_map(Value::as_bytes)
            {
                let hash = hash.to_ascii_uppercase();
                if let Ok(hash) = BASE32_NOPAD.decode(hash.trim_ascii()) {
                    self.by_id
                        .entry(hex::encode(hash))
                        .or_default()
                        .push(self.tags.len());
                }
            }
            let moves = options
                .and_then(|o| o.get_int(b"fl.comp.o"))
                .unwrap_or(MOVES_DATA)
                & MOVES_DATA
                != 0;
            self.tags.push(Tag {
                name,
                move_completed: options.and_then(|o| text(o, b"fl.comp")).filter(|_| moves),
                notes: tag_notes(options),
            });
        }
    }

    fn add_categories(&mut self, root: &Dict<'_>) {
        for c in dicts(root, b"categories") {
            let Some(name) = text(c, b"name") else {
                continue;
            };
            let who = match name.as_str() {
                "Categories.uncategorized" => text!("downloads without a category"),
                "Categories.all" => text!("all downloads together"),
                name => text!("category {name}", name),
            };
            for note in rates(int(Some(c), b"maxdown"), int(Some(c), b"maxup")) {
                self.categories
                    .push(text!("{who}: {note}", who = who.clone(), note));
            }
        }
    }

    /// The tags of a download.
    pub(super) fn of(&self, id: &str) -> impl Iterator<Item = &Tag> {
        self.by_id
            .get(id)
            .into_iter()
            .flatten()
            .map(|&i| &self.tags[i])
    }

    /// Options of theirs that have no equivalent here, in plain words.
    pub(super) fn notes(&self) -> Vec<Text> {
        self.tags
            .iter()
            .flat_map(|t| {
                t.notes
                    .iter()
                    .map(|note| text!("tag {name}: {note}", name = t.name, note))
            })
            .chain(self.categories.iter().cloned())
            .collect()
    }
}

/// Limits that a group's downloads share, in bytes per second.
fn rates(down: i64, up: i64) -> impl Iterator<Item = Text> {
    let kilobytes = |n: i64| (n > 0).then(|| n.div_euclid(1024).max(1));
    let down = kilobytes(down).map(|n| text!("at most {n} KiB/s down together", n));
    let up = kilobytes(up).map(|n| text!("at most {n} KiB/s up together", n));
    down.into_iter().chain(up)
}

fn tag_notes(options: Option<&Dict<'_>>) -> Vec<Text> {
    let mut notes: Vec<Text> = rates(int(options, b"rl.down"), int(options, b"rl.up")).collect();
    let ratio = |key: &[u8]| Some(int(options, key)).filter(|n| *n > 0).map(thousandths);
    if let Some(ratio) = ratio(b"rl.minsr") {
        notes.push(text!("seeding first until a ratio of {ratio}", ratio));
    }
    if let Some(ratio) = ratio(b"rl.maxsr") {
        notes.push(text!("seeding until a ratio of {ratio}", ratio));
    }
    if let Some(ratio) = ratio(b"rl.maxaggsr") {
        notes.push(text!(
            "seeding until together they have a ratio of {ratio}",
            ratio
        ));
    }
    let folder = |key: &[u8]| options.and_then(|o| text(o, key));
    if let Some(dir) = folder(b"fl.init") {
        notes.push(text!("new downloads go in {dir}", dir));
    }
    if let Some(dir) = folder(b"fl.copy") {
        notes.push(text!("finished downloads are copied to {dir}", dir));
    }
    if let Some(dir) = folder(b"fl.ass") {
        notes.push(text!("downloads given it are moved to {dir}", dir));
    }
    if let Some(dir) = folder(b"fl.rem") {
        notes.push(text!("removed downloads are moved to {dir}", dir));
    }
    if folder(b"eos.scr").is_some() {
        notes.push(text!("a script it runs"));
    }
    notes
}
