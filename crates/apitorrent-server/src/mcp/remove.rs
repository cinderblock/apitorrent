//! Removing torrents, in two calls: what would go, and then, with the code from that answer,
//! doing it.
//!
//! The code stands for who asks, the torrents as they are, and what becomes of their files. So
//! nothing is removed that wasn't shown first, and a text that talks an assistant into one
//! call isn't enough.

use std::fmt::Write as _;

use axum::http::Method;
use rmcp::model::JsonObject;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use apitorrent_types::TorrentDetail;

use super::api::{Caller, Refused};
use super::text;
use super::tools::{Answer, arguments, checked_ids, detail, each, failures, notice};

/// How many torrents one call may remove: few enough for a person to read.
const MOST: usize = 20;
/// How many of a torrent's files are named before it says how many more there are.
const NAMED_FILES: usize = 10;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RemoveTorrents {
    /// The torrents' ids, from `list_torrents`. At most 20.
    ids: Vec<String>,
    /// What becomes of the downloaded files. Default: trash. Use `delete_permanently` only when
    /// the person asked for exactly that.
    files: Option<Files>,
    /// The code from the first answer, once the person agreed. Leave it out in the first call.
    confirm: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum Files {
    Trash,
    Keep,
    DeletePermanently,
}

impl Files {
    fn query(self) -> &'static str {
        match self {
            Self::Trash => "?trash=true",
            Self::Keep => "",
            Self::DeletePermanently => "?deleteFiles=true&trash=false",
        }
    }

    fn says(self) -> &'static str {
        match self {
            Self::Trash => {
                "The torrents are removed, and their downloaded files go to the trash. Files that \
                 another torrent uses stay."
            }
            Self::Keep => "The torrents are removed, and their files stay where they are.",
            Self::DeletePermanently => {
                "The torrents are removed, and their downloaded files are deleted for good. This \
                 can't be undone. Files that another torrent uses stay."
            }
        }
    }
}

/// Makes the codes. They hold until the server restarts, or the torrents change.
pub(super) struct Codes([u8; 32]);

impl Codes {
    pub(super) fn new() -> Self {
        let mut salt = [0; 32];
        getrandom::fill(&mut salt).expect("the system has random numbers");
        Self(salt)
    }

    fn code(&self, c: &Caller, files: Files, torrents: &[TorrentDetail]) -> String {
        let mut hash = Sha256::new_with_prefix(self.0);
        // Each with its length, so that no two lists look the same.
        let mut add = |part: &str| {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        };
        add(c.ctx.principal.as_ref().map_or("", |p| &p.user.id));
        add(c.ctx.space.as_ref().map_or("", |s| &s.slug));
        add(files.query());
        for d in torrents {
            let t = &d.summary;
            add(&t.id);
            add(&t.name);
            add(&t.save_path);
            add(t.root.as_deref().unwrap_or_default());
            add(&t.size.to_string());
            for f in &d.files {
                add(&f.path);
            }
        }
        hash.finalize()[..8]
            .iter()
            .fold(String::new(), |mut out, b| {
                let _ = write!(out, "{b:02x}");
                out
            })
    }
}

/// One torrent of the list to agree to. With `files`, those that were downloaded, at least in
/// part.
fn shown(d: &TorrentDetail) -> Value {
    let t = &d.summary;
    let here: Vec<_> = d.files.iter().filter(|f| f.progress > 0.0).collect();
    let named: Vec<String> = here
        .iter()
        .take(NAMED_FILES)
        .map(|f| text::name(f.moved_to.as_ref().unwrap_or(&f.path)))
        .collect();
    let more = here.len() - named.len();
    json!({
        "id": t.id,
        "name": text::name(&t.name),
        "size": t.size,
        "folder": text::name(&t.save_path),
        "files": named,
        "more_files": (more > 0).then_some(more),
    })
}

pub(super) async fn remove_torrents(c: &Caller, codes: &Codes, given: JsonObject) -> Answer {
    let q: RemoveTorrents = arguments(given)?;
    let mut ids = checked_ids(&q.ids, MOST)?;
    ids.sort_unstable();
    let files = q.files.unwrap_or(Files::Trash);
    let mut torrents = Vec::with_capacity(ids.len());
    for id in &ids {
        let d = detail(c, id).await.map_err(|e| Refused {
            message: format!("{id}: {}. Nothing was removed.", e.message),
            ..e
        })?;
        torrents.push(d);
    }
    let code = codes.code(c, files, &torrents);
    let agreed = match q.confirm.as_deref().map(str::trim) {
        Some(given) if given == code => true,
        Some(_) => {
            return Err(Refused::new(
                "confirm_again",
                "nothing was removed: this code isn't for these torrents as they are now, with \
                 files set as it is. Call without confirm to see what would be removed.",
            ));
        }
        None => false,
    };
    let list: Vec<Value> = torrents.iter().map(shown).collect();
    if !agreed {
        return Ok(json!({
            "notice": notice("name and files"),
            "removed": false,
            "would_happen": files.says(),
            "torrents": list,
            "confirm": code,
            "next": "Nothing was removed yet. Show this list to the person you work for. If they \
                     agree, call remove_torrents with the same ids and files, and this confirm \
                     code.",
        }));
    }
    let query = files.query();
    let report = each(c, Method::DELETE, &ids, |id| {
        format!("/torrents/{id}{query}")
    })
    .await;
    let removed: Vec<Value> = list
        .into_iter()
        .filter(|t| report.updated.iter().any(|id| t["id"] == id.as_str()))
        .collect();
    Ok(json!({
        "notice": notice("name and files"),
        "removed": !removed.is_empty(),
        "happened": (!removed.is_empty()).then(|| files.says()),
        "torrents": removed,
        "failed": (!report.failed.is_empty()).then(|| failures(&report.failed)),
    }))
}
