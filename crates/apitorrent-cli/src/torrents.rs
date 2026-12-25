//! Which torrents a command is for, and the commands that change them.

use std::fmt::Write as _;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _};
use std::path::Path;

use apitorrent_text::Text;
use apitorrent_types::announce::{AnnounceReport, AnnounceRequest};
use apitorrent_types::bulk::{BulkEdit, BulkFailure, BulkLimits, BulkReport};
use apitorrent_types::downloads::{
    AddDownloadRequest, AddDownloadResponse, DownloadSummary, EditDownloadRequest,
    InspectLinkRequest, LinkPreview, ResumeDownloadRequest,
};
use apitorrent_types::ssl::CertificateFiles;
use apitorrent_types::tags::TagEdit;
use apitorrent_types::{
    AddSource, AddTorrentRequest, AddTorrentResponse, ForceStartRequest, TorrentDetail,
    TorrentLimits, TorrentSummary,
};
use base64::Engine as _;
use serde_json::{Value, json};
use url::Url;

use crate::api::Api;
use crate::args::{Add, Label, Move, Remove, Start, Tag, Torrents};
use crate::item::{self, Item, Named};
use crate::output::{self, Output, clean, labeled, text};
use crate::problem::{Problem, Result};
use crate::sign_in::confirm;

/// Shorter beginnings of an id are more likely a mistyped name.
const SHORTEST_ID: usize = 4;

fn could_not_read(e: &io::Error) -> Problem {
    Problem::Failed(say!("couldn't read standard input"; e))
}

fn could_not_open(path: &str, e: &io::Error) -> Problem {
    Problem::Failed(format!("{} {e}", labeled(clean(path))))
}

/// The torrents `wanted` names, each once.
pub(crate) async fn find(api: &Api, wanted: &[String]) -> Result<Vec<TorrentSummary>> {
    let only_torrents = |item| match item {
        Item::Torrent(t) => Ok(*t),
        Item::File(d) => Err(Problem::Usage(say!(
            "{name} isn't a torrent, and this is only for torrents",
            name = clean(&d.name)
        ))),
    };
    let found = find_any(api, wanted).await?;
    found.into_iter().map(only_torrents).collect()
}

/// The torrents and files `wanted` names, each once.
pub(crate) async fn find_any(api: &Api, wanted: &[String]) -> Result<Vec<Item>> {
    let all = item::all(api).await?;
    let mut names = Vec::new();
    for w in wanted {
        if w == "-" {
            for line in io::stdin().lock().lines() {
                let line = line.map_err(|e| could_not_read(&e))?;
                if !line.trim().is_empty() {
                    names.push(line.trim().to_owned());
                }
            }
        } else {
            names.push(w.clone());
        }
    }
    let mut found: Vec<Item> = Vec::new();
    for name in &names {
        let t = one(&all, name)?;
        if !found.iter().any(|f| f.id() == t.id()) {
            found.push(t.clone());
        }
    }
    Ok(found)
}

fn one<'a, T: Named>(all: &'a [T], wanted: &str) -> Result<&'a T> {
    let hash = wanted.to_ascii_lowercase();
    let is_hash = hash.len() >= SHORTEST_ID && hash.bytes().all(|b| b.is_ascii_hexdigit());
    let mut matches: Vec<&T> = all.iter().filter(|t| t.name() == wanted).collect();
    if matches.is_empty() && is_hash {
        matches = all.iter().filter(|t| t.begins(&hash)).collect();
    }
    match matches[..] {
        [t] => Ok(t),
        [] => Err(Problem::NotFound(say!(
            "nothing here has the id or the name `{text}`. See what there is with: {command}",
            text = clean(wanted),
            command = "apitorrent list"
        ))),
        _ => {
            let which: Vec<String> = matches
                .iter()
                .take(10)
                .map(|t| format!("  {}  {}", t.id(), clean(t.name())))
                .collect();
            Err(Problem::NotFound(format!(
                "{}\n{}",
                say!(
                    "`{text}` could be any of {count, plural, one {# download} other {# downloads}}. \
                     Use the id, or more of it:",
                    text = clean(wanted),
                    count = matches.len()
                ),
                which.join("\n")
            )))
        }
    }
}

fn name_of<'a>(found: &'a [impl Named], id: &'a str) -> &'a str {
    found.iter().find(|t| t.id() == id).map_or(id, Named::name)
}

/// Say what was done to each, and fail if anything wasn't. `done` is the sentence for a name.
fn report(
    out: Output,
    found: &[impl Named],
    done: impl Fn(&str) -> String,
    r: &BulkReport,
) -> Result<()> {
    out.show(r, || {
        let mut text = String::new();
        for id in &r.updated {
            let _ = writeln!(text, "{}", done(&clean(name_of(found, id))));
        }
        text
    })?;
    failures(found, &r.failed)
}

fn failures(found: &[impl Named], failed: &[BulkFailure]) -> Result<()> {
    if failed.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = failed
        .iter()
        .map(|f| {
            let name = labeled(clean(name_of(found, &f.id)));
            format!("{name} {}", text(&f.message))
        })
        .collect();
    Err(Problem::Failed(lines.join("\n")))
}

/// Do something to each on its own: one failing leaves the others.
async fn each<T: Named>(found: &[T], act: impl AsyncFn(&T) -> Result<()>) -> Result<BulkReport> {
    let mut r = BulkReport::default();
    for t in found {
        match act(t).await {
            Ok(()) => r.updated.push(t.id().to_owned()),
            Err(Problem::Failed(message) | Problem::NotFound(message)) => {
                r.failed.push(BulkFailure {
                    id: t.id().to_owned(),
                    code: "failed".into(),
                    message: Text::raw(message),
                });
            }
            // Signed out, or gone: the rest would fail the same way.
            Err(e) => return Err(e),
        }
    }
    Ok(r)
}

pub(crate) async fn start(api: &Api, args: &Start, out: Output) -> Result<()> {
    let found = find_any(api, &args.torrents.torrents).await?;
    let r = each(&found, async |t| {
        let resume = format!("{}/resume", t.path());
        if matches!(t, Item::File(_)) {
            let how = ResumeDownloadRequest { force: args.force };
            return api.tell("POST", &resume, &how).await;
        }
        if args.force {
            let on = ForceStartRequest { on: true };
            api.tell("PUT", &format!("{}/force-start", t.path()), &on)
                .await?;
        }
        api.call("POST", &resume).await
    })
    .await?;
    report(out, &found, |name| say!("Started {name}", name), &r)
}

pub(crate) async fn stop(api: &Api, args: &Torrents, out: Output) -> Result<()> {
    let found = find_any(api, &args.torrents).await?;
    let r = each(&found, async |t| {
        api.call("POST", &format!("{}/pause", t.path())).await
    })
    .await?;
    report(out, &found, |name| say!("Stopped {name}", name), &r)
}

pub(crate) async fn recheck(api: &Api, args: &Torrents, out: Output) -> Result<()> {
    let found = find(api, &args.torrents).await?;
    let r = each(&found, async |t| {
        api.call("POST", &format!("/torrents/{}/recheck", t.id))
            .await
    })
    .await?;
    report(out, &found, |name| say!("Checking {name}", name), &r)
}

pub(crate) async fn announce(api: &Api, args: &Torrents, out: Output) -> Result<()> {
    let found = find(api, &args.torrents).await?;
    let ids = found.iter().map(|t| t.id.clone()).collect();
    let r: AnnounceReport = api
        .ask("POST", "/torrents/announce", &AnnounceRequest { ids })
        .await?;
    out.show(&r, || {
        let mut text = String::new();
        for t in &r.torrents {
            let name = clean(name_of(&found, &t.id));
            if t.announcing > 0 {
                let _ = writeln!(text, "{}", say!("Announcing {name}", name));
            }
            for w in &t.waiting {
                let _ = writeln!(
                    text,
                    "{} {}",
                    labeled(&name),
                    say!(
                        "{tracker} asked to wait. Next announce: {time}",
                        tracker = clean(&w.tracker),
                        time = output::until(w.at)
                    )
                );
            }
        }
        text
    })?;
    failures(&found, &r.failed)
}

pub(crate) async fn remove(api: &Api, args: &Remove, out: Output) -> Result<()> {
    let found = find_any(api, &args.torrents.torrents).await?;
    if args.delete_files && !args.yes {
        // Ids from a pipe leave nobody to ask.
        if !io::stdin().is_terminal() {
            return Err(Problem::Usage(say!(
                "nobody is here to ask: add --yes to delete files for good"
            )));
        }
        for t in &found {
            eprintln!("  {}  {}", clean(t.name()), output::bytes(t.size()));
        }
        let question = say!(
            "Remove {count, plural, one {# download} other {# downloads}} and delete the files for good?",
            count = found.len()
        );
        if !confirm(&question)? {
            return Err(Problem::Failed(say!("nothing was removed")));
        }
    }
    let query = match (args.trash, args.delete_files) {
        (true, _) => "?trash=true",
        (_, true) => "?deleteFiles=true&trash=false",
        _ => "",
    };
    let r = each(&found, async |t| {
        api.call("DELETE", &format!("{}{query}", t.path())).await
    })
    .await?;
    let done = |name: &str| match (args.trash, args.delete_files) {
        (true, _) => say!("Removed {name}, and moved its files to the trash", name),
        (_, true) => say!("Removed {name}, and deleted its files", name),
        _ => say!("Removed {name}", name),
    };
    report(out, &found, done, &r)
}

/// The part of an edit that a file from a link can have.
fn file_edit(edit: &BulkEdit) -> Result<EditDownloadRequest> {
    if edit.save_path.is_some() {
        return Err(Problem::Failed(say!("only torrents can be moved here")));
    }
    let rate_limit = edit.limits.as_ref().and_then(|l| l.download_rate);
    let changes = EditDownloadRequest {
        label: edit.label.clone(),
        tags: edit.tags.clone(),
        rate_limit,
    };
    if changes == EditDownloadRequest::default() {
        return Err(Problem::Failed(say!("only torrents have an upload limit")));
    }
    Ok(changes)
}

/// Change settings of several torrents with one request, and those of files one by one.
async fn change(
    api: &Api,
    wanted: &Torrents,
    out: Output,
    done: impl Fn(&str) -> String,
    edit: BulkEdit,
) -> Result<()> {
    let found = find_any(api, &wanted.torrents).await?;
    let (files, torrents): (Vec<Item>, Vec<Item>) = found
        .iter()
        .cloned()
        .partition(|t| matches!(t, Item::File(_)));
    let mut r = each(&files, async |f| {
        api.tell("PATCH", &f.path(), &file_edit(&edit)?).await
    })
    .await?;
    if !torrents.is_empty() {
        let ids = torrents.iter().map(|t| t.id().to_owned()).collect();
        let edit = BulkEdit { ids, ..edit };
        let mut all: BulkReport = api.ask("PATCH", "/torrents", &edit).await?;
        all.updated.append(&mut r.updated);
        all.failed.append(&mut r.failed);
        r = all;
    }
    report(out, &found, done, &r)
}

pub(crate) async fn relocate(api: &Api, args: &Move, out: Output) -> Result<()> {
    let edit = BulkEdit {
        save_path: Some(args.to.clone()),
        ..BulkEdit::default()
    };
    let done = |name: &str| say!("Moving {name}", name);
    change(api, &args.torrents, out, done, edit).await
}

pub(crate) async fn label(api: &Api, args: &Label, out: Output) -> Result<()> {
    let edit = BulkEdit {
        label: Some(args.to.set.clone().unwrap_or_default()),
        ..BulkEdit::default()
    };
    let done = |name: &str| say!("Changed the label of {name}", name);
    change(api, &args.torrents, out, done, edit).await
}

pub(crate) async fn tag(api: &Api, args: &Tag, out: Output) -> Result<()> {
    let edit = BulkEdit {
        tags: Some(TagEdit {
            add: args.add.clone(),
            remove: args.remove.clone(),
            ..TagEdit::default()
        }),
        ..BulkEdit::default()
    };
    let done = |name: &str| say!("Changed the tags of {name}", name);
    change(api, &args.torrents, out, done, edit).await
}

pub(crate) async fn set_limits(
    api: &Api,
    wanted: &Torrents,
    limits: BulkLimits,
    out: Output,
) -> Result<()> {
    let edit = BulkEdit {
        limits: Some(limits),
        ..BulkEdit::default()
    };
    let done = |name: &str| say!("Changed the limits of {name}", name);
    change(api, wanted, out, done, edit).await
}

/// Something to add, and how to call it without giving away a passkey in it.
#[derive(Debug, PartialEq)]
struct Source {
    called: String,
    what: What,
}

#[derive(Debug, PartialEq)]
enum What {
    Torrent(AddSource),
    Nzb {
        /// In base64.
        data: String,
        name: Option<String>,
    },
}

/// A `.torrent` file, or an `.nzb` file, which `name` is for.
fn file(called: String, data: &[u8], name: Option<String>) -> Source {
    let is_nzb = is_nzb(data);
    let data = base64::engine::general_purpose::STANDARD.encode(data);
    let what = if is_nzb {
        What::Nzb { data, name }
    } else {
        What::Torrent(AddSource::TorrentFile { data })
    };
    Source { called, what }
}

/// An NZB file is XML. The server reads the rest.
fn is_nzb(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with('<') && head.contains("<nzb")
}

/// A magnet link or a web address; `None` for anything else.
fn link(text: &str) -> Option<Source> {
    let url = Url::parse(text).ok()?;
    let (called, source) = match url.scheme() {
        "magnet" => {
            let hash = url
                .query_pairs()
                .find(|(k, _)| k == "xt" || k.starts_with("xt."))
                .map_or_else(String::new, |(_, v)| v.into_owned());
            let uri = text.to_owned();
            (format!("magnet:?xt={hash}"), AddSource::Magnet { uri })
        }
        "http" | "https" => {
            let host = url.host_str().unwrap_or_default();
            let url = text.to_owned();
            (say!("the link to {host}", host), AddSource::Url { url })
        }
        _ => return None,
    };
    let what = What::Torrent(source);
    Some(Source { called, what })
}

/// What `-` stands for: a `.torrent` file, an `.nzb` file, or links.
fn from_input(data: &[u8]) -> Result<Vec<Source>> {
    // Every .torrent file is a bencoded dictionary; no link starts like one.
    if data.starts_with(b"d") && std::str::from_utf8(data).is_ok_and(|t| link(t).is_none())
        || std::str::from_utf8(data).is_err()
        || is_nzb(data)
    {
        return Ok(vec![file(say!("standard input"), data, None)]);
    }
    let mut sources = Vec::new();
    for (i, line) in String::from_utf8_lossy(data).lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        sources.push(link(line).ok_or_else(|| {
            Problem::Usage(say!(
                "line {number} of standard input is neither a magnet link nor a web address",
                number = i + 1
            ))
        })?);
    }
    if sources.is_empty() {
        return Err(Problem::Usage(say!("standard input is empty")));
    }
    Ok(sources)
}

fn sources(wanted: &[String]) -> Result<Vec<Source>> {
    let mut sources = Vec::new();
    for w in wanted {
        if w == "-" {
            let mut data = Vec::new();
            let read = io::stdin().lock().read_to_end(&mut data);
            read.map_err(|e| could_not_read(&e))?;
            sources.extend(from_input(&data)?);
        } else if let Some(l) = link(w) {
            sources.push(l);
        } else {
            let data = std::fs::read(w).map_err(|e| could_not_open(w, &e))?;
            let name = Path::new(w).file_stem();
            let name = name.map(|n| n.to_string_lossy().into_owned());
            sources.push(file(w.clone(), &data, name));
        }
    }
    Ok(sources)
}

/// What a link leads to. A server from before it downloaded files takes only torrents.
async fn follow(api: &Api, url: String) -> Result<LinkPreview> {
    let ask = InspectLinkRequest {
        url: url.clone(),
        ..InspectLinkRequest::default()
    };
    match api.ask("POST", "/downloads/inspect", &ask).await {
        Err(Problem::NotFound(_)) => Ok(LinkPreview::Torrent {
            source: AddSource::Url { url },
        }),
        led => led,
    }
}

/// Download a file, or a post: `from` says which. Gives its path in the API.
async fn add_file(api: &Api, args: &Add, from: AddDownloadRequest) -> Result<(String, String)> {
    let request = AddDownloadRequest {
        save_path: args.to.clone(),
        label: args.label.clone(),
        tags: args.tag.clone(),
        paused: args.paused,
        web_page: args.web_page,
        ..from
    };
    Ok(match api.ask("POST", "/downloads", &request).await? {
        AddDownloadResponse::Torrent { id } => (format!("/torrents/{id}"), id),
        AddDownloadResponse::Download { id } => {
            let path = format!("/downloads/{id}");
            if let Some(rate) = args.down {
                let limit = EditDownloadRequest {
                    rate_limit: Some(rate),
                    ..EditDownloadRequest::default()
                };
                api.tell("PATCH", &path, &limit).await?;
            }
            (path, id)
        }
    })
}

fn post(nzb: Option<String>, name: Option<String>) -> AddDownloadRequest {
    AddDownloadRequest {
        nzb,
        name,
        ..AddDownloadRequest::default()
    }
}

/// Add one, and give its path in the API, and its id.
async fn add_one(api: &Api, args: &Add, request: AddTorrentRequest) -> Result<(String, String)> {
    let source = match request.source {
        AddSource::Url { url } => match follow(api, url.clone()).await? {
            LinkPreview::Torrent { source } => source,
            LinkPreview::File { .. } => {
                let from = AddDownloadRequest {
                    url,
                    ..AddDownloadRequest::default()
                };
                return add_file(api, args, from).await;
            }
            // Not asked for again: some links work only once.
            LinkPreview::Usenet { name, nzb, .. } => {
                return add_file(api, args, post(nzb, Some(name))).await;
            }
        },
        source => source,
    };
    let request = AddTorrentRequest { source, ..request };
    let AddTorrentResponse { id } = api.ask("POST", "/torrents", &request).await?;
    Ok((format!("/torrents/{id}"), id))
}

/// The name of something that was just added. The answer to adding has only the id.
async fn added_name(api: &Api, path: &str, id: &str) -> Option<String> {
    if path.starts_with("/torrents/") {
        let d: TorrentDetail = api.get(path).await.ok()?;
        return Some(d.summary.name);
    }
    let all: Vec<DownloadSummary> = api.get("/downloads").await.ok()?;
    all.into_iter().find(|d| d.id == id).map(|d| d.name)
}

pub(crate) async fn add(api: &Api, args: &Add, out: Output) -> Result<()> {
    let limits = (args.down.is_some() || args.up.is_some()).then(|| TorrentLimits {
        download_rate: args.down.unwrap_or(0),
        upload_rate: args.up.unwrap_or(0),
        ..TorrentLimits::default()
    });
    // Everything is read before anything is added.
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|e| could_not_open(&path.to_string_lossy(), &e))
    };
    let certificate = match (&args.certificate, &args.key) {
        (Some(certificate), Some(key)) => Some(CertificateFiles {
            certificate: read(certificate)?,
            private_key: Some(read(key)?),
            dh_params: None,
        }),
        _ => None,
    };
    let sources = sources(&args.sources)?;
    let mut added: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut lines = String::new();
    let mut problems = Vec::new();
    for Source { called, what } in sources {
        let result = match what {
            What::Torrent(source) => {
                let request = AddTorrentRequest {
                    save_path: args.to.clone(),
                    paused: args.paused,
                    label: args.label.clone(),
                    tags: args.tag.clone(),
                    limits,
                    sequential: args.sequential,
                    queue_top: args.first,
                    certificate: certificate.clone(),
                    ..AddTorrentRequest::new(source)
                };
                add_one(api, args, request).await
            }
            What::Nzb { data, name } => add_file(api, args, post(Some(data), name)).await,
        };
        match result {
            Ok((path, id)) => {
                if !out.json {
                    // A person wants the name.
                    let name = added_name(api, &path, &id).await;
                    let name = name.unwrap_or_else(|| called.clone());
                    let added = say!("Added {id}", id = &id[..id.len().min(8)]);
                    let _ = writeln!(lines, "{added}  {}", clean(&name));
                }
                added.push(json!({ "source": called, "id": id }));
            }
            Err(Problem::Failed(m) | Problem::NotFound(m)) => {
                problems.push(format!("{} {m}", labeled(clean(&called))));
                failed.push(json!({ "source": called, "message": m }));
            }
            Err(e) => {
                output::print(&lines)?;
                return Err(e);
            }
        }
    }
    out.show(&json!({ "added": added, "failed": failed }), || lines)?;
    if problems.is_empty() {
        Ok(())
    } else {
        Err(Problem::Failed(problems.join("\n")))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn torrent(id: &str, name: &str) -> TorrentSummary {
        serde_json::from_value(json!({
            "id": id, "name": name, "infoHashV1": id, "infoHashV2": null, "state": "seeding",
            "progress": 1.0, "size": 1024, "piecesHave": 1, "piecesTotal": 1, "downloaded": 1024,
            "uploaded": 2048, "downloadRate": 0, "uploadRate": 0, "peers": 0, "seeds": 0,
            "addedAt": 0, "label": null, "savePath": "/d", "private": false, "error": null,
            "queuePosition": 0, "group": null, "supersededBy": null,
        }))
        .unwrap()
    }

    #[test]
    fn a_torrent_goes_by_its_id_or_its_whole_name() {
        let all = [
            torrent("abcd1111", "One"),
            torrent("abcd2222", "Two"),
            torrent("ffff3333", "abcd"),
            torrent("eeee4444", "Twin"),
            torrent("eeee5555", "Twin"),
        ];
        let id = |w| one(&all, w).map(|t| t.id.as_str());
        assert_eq!(id("abcd1"), Ok("abcd1111"));
        assert_eq!(id("ABCD2222"), Ok("abcd2222"));
        assert_eq!(id("Two"), Ok("abcd2222"));
        assert_eq!(id("abcd"), Ok("ffff3333"), "a whole name goes first");
        for w in ["abc", "T", "two", "", "9999", "zzzz"] {
            assert!(matches!(id(w), Err(Problem::NotFound(_))), "{w}");
        }
        let Err(Problem::NotFound(m)) = id("Twin") else {
            panic!("two have this name");
        };
        assert!(m.contains("eeee4444") && m.contains("eeee5555"), "{m}");
        assert!(id("eeee").is_err());
    }

    #[test]
    fn links_are_named_without_their_secrets() {
        let magnet = "magnet:?xt=urn:btih:aa&tr=https://t.example/SECRET/announce";
        let m = link(magnet).unwrap();
        assert_eq!(m.called, "magnet:?xt=urn:btih:aa");
        let uri = magnet.into();
        assert_eq!(m.what, What::Torrent(AddSource::Magnet { uri }));
        let url = "https://t.example/dl/1?passkey=SECRET";
        assert_eq!(link(url).unwrap().called, "the link to t.example");
        assert_eq!(link("a.torrent"), None);
        assert_eq!(link(r"C:\a.torrent"), None);
    }

    #[test]
    fn standard_input_is_a_file_or_links() {
        let file = b"d4:infod4:name1:aee";
        let s = from_input(file).unwrap();
        let is_torrent =
            |s: &Source| matches!(s.what, What::Torrent(AddSource::TorrentFile { .. }));
        assert!(matches!(&s[..], [s] if is_torrent(s)));
        let nzb = b"\xef\xbb\xbf<?xml version='1.0'?>\n<!DOCTYPE nzb>\n<nzb xmlns=''></nzb>";
        let s = from_input(nzb).unwrap();
        assert!(matches!(&s[..], [s] if matches!(s.what, What::Nzb { name: None, .. })));
        let s = from_input(b"d4:info\xff\xfe").unwrap();
        assert_eq!(s.len(), 1);
        let s = from_input(b"\nmagnet:?xt=urn:btih:aa\r\nhttps://t.example/x\n").unwrap();
        assert_eq!(s.len(), 2);
        assert!(
            matches!(&s[0].what, What::Torrent(AddSource::Magnet { uri }) if !uri.ends_with('\r'))
        );
        for bad in [&b""[..], b"\n\n", b"https://t.example/x\nnonsense\n"] {
            assert!(matches!(from_input(bad), Err(Problem::Usage(_))));
        }
    }
}
