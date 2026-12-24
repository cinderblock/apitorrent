//! Which torrents a command is for, and the commands that change them.

use std::fmt::Write as _;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _};
use std::path::Path;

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
use crate::output::{self, Output, clean, downloads};
use crate::problem::{Problem, Result};
use crate::sign_in::confirm;

/// Shorter beginnings of an id are more likely a mistyped name.
const SHORTEST_ID: usize = 4;

fn could_not_read(e: &io::Error) -> Problem {
    Problem::Failed(format!("couldn't read standard input: {e}"))
}

/// The torrents `wanted` names, each once.
pub(crate) async fn find(api: &Api, wanted: &[String]) -> Result<Vec<TorrentSummary>> {
    let only_torrents = |item| match item {
        Item::Torrent(t) => Ok(*t),
        Item::File(d) => Err(Problem::Usage(format!(
            "{} is a file from a link, and this is only for torrents",
            clean(&d.name)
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
        [] => Err(Problem::NotFound(format!(
            "nothing here has the id or the name `{}`. See what there is with: apitorrent list",
            clean(wanted)
        ))),
        _ => {
            let which: Vec<String> = matches
                .iter()
                .take(10)
                .map(|t| format!("  {}  {}", t.id(), clean(t.name())))
                .collect();
            Err(Problem::NotFound(format!(
                "`{}` could be any of {}. Use the id, or more of it:\n{}",
                clean(wanted),
                downloads(matches.len()),
                which.join("\n")
            )))
        }
    }
}

fn name_of<'a>(found: &'a [impl Named], id: &'a str) -> &'a str {
    found.iter().find(|t| t.id() == id).map_or(id, Named::name)
}

/// Say what was done to each, and fail if anything wasn't.
fn report(out: Output, found: &[impl Named], done: &str, r: &BulkReport) -> Result<()> {
    out.show(r, || {
        let mut text = String::new();
        for id in &r.updated {
            let _ = writeln!(text, "{done} {}", clean(name_of(found, id)));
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
        .map(|f| format!("{}: {}", clean(name_of(found, &f.id)), f.message))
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
                    message,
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
    report(out, &found, "Started", &r)
}

pub(crate) async fn stop(api: &Api, args: &Torrents, out: Output) -> Result<()> {
    let found = find_any(api, &args.torrents).await?;
    let r = each(&found, async |t| {
        api.call("POST", &format!("{}/pause", t.path())).await
    })
    .await?;
    report(out, &found, "Stopped", &r)
}

pub(crate) async fn recheck(api: &Api, args: &Torrents, out: Output) -> Result<()> {
    let found = find(api, &args.torrents).await?;
    let r = each(&found, async |t| {
        api.call("POST", &format!("/torrents/{}/recheck", t.id))
            .await
    })
    .await?;
    report(out, &found, "Checking", &r)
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
                let _ = writeln!(text, "Announcing {name}");
            }
            for w in &t.waiting {
                let _ = writeln!(
                    text,
                    "{name}: {} asked to wait. Next announce: {}",
                    clean(&w.tracker),
                    output::until(w.at)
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
            return Err(Problem::Usage(
                "nobody is here to ask: add --yes to delete files for good".into(),
            ));
        }
        for t in &found {
            eprintln!("  {}  {}", clean(t.name()), output::bytes(t.size()));
        }
        let which = downloads(found.len());
        if !confirm(&format!("Remove {which} and delete the files for good?"))? {
            return Err(Problem::Failed("nothing was removed".into()));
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
    let done = match (args.trash, args.delete_files) {
        (true, _) => "Removed, and its files moved to the trash:",
        (_, true) => "Removed, and its files deleted:",
        _ => "Removed",
    };
    report(out, &found, done, &r)
}

/// The part of an edit that a file from a link can have.
fn file_edit(edit: &BulkEdit) -> Result<EditDownloadRequest> {
    if edit.save_path.is_some() {
        return Err(Problem::Failed(
            "a file from a link can't be moved here".into(),
        ));
    }
    let rate_limit = edit.limits.as_ref().and_then(|l| l.download_rate);
    let changes = EditDownloadRequest {
        label: edit.label.clone(),
        tags: edit.tags.clone(),
        rate_limit,
    };
    if changes == EditDownloadRequest::default() {
        return Err(Problem::Failed(
            "a file from a link has only a download limit".into(),
        ));
    }
    Ok(changes)
}

/// Change settings of several torrents with one request, and those of files one by one.
async fn change(
    api: &Api,
    wanted: &Torrents,
    out: Output,
    done: &str,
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
        let mut done: BulkReport = api.ask("PATCH", "/torrents", &edit).await?;
        done.updated.append(&mut r.updated);
        done.failed.append(&mut r.failed);
        r = done;
    }
    report(out, &found, done, &r)
}

pub(crate) async fn relocate(api: &Api, args: &Move, out: Output) -> Result<()> {
    let edit = BulkEdit {
        save_path: Some(args.to.clone()),
        ..BulkEdit::default()
    };
    change(api, &args.torrents, out, "Moving", edit).await
}

pub(crate) async fn label(api: &Api, args: &Label, out: Output) -> Result<()> {
    let edit = BulkEdit {
        label: Some(args.to.set.clone().unwrap_or_default()),
        ..BulkEdit::default()
    };
    change(api, &args.torrents, out, "Changed the label of", edit).await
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
    change(api, &args.torrents, out, "Changed the tags of", edit).await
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
    change(api, wanted, out, "Changed the limits of", edit).await
}

/// Something to add, and how to call it without giving away a passkey in it.
#[derive(Debug, PartialEq)]
struct Source {
    called: String,
    source: AddSource,
}

fn torrent_file(called: String, data: &[u8]) -> Source {
    Source {
        called,
        source: AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(data),
        },
    }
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
            (format!("the link to {host}"), AddSource::Url { url })
        }
        _ => return None,
    };
    Some(Source { called, source })
}

/// What `-` stands for: a `.torrent` file, or links.
fn from_input(data: &[u8]) -> Result<Vec<Source>> {
    // Every .torrent file is a bencoded dictionary; no link starts like one.
    if data.starts_with(b"d") && std::str::from_utf8(data).is_ok_and(|t| link(t).is_none())
        || std::str::from_utf8(data).is_err()
    {
        return Ok(vec![torrent_file("standard input".into(), data)]);
    }
    let mut sources = Vec::new();
    for (i, line) in String::from_utf8_lossy(data).lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        sources.push(link(line).ok_or_else(|| {
            Problem::Usage(format!(
                "line {} of standard input is neither a magnet link nor a web address",
                i + 1
            ))
        })?);
    }
    if sources.is_empty() {
        return Err(Problem::Usage("standard input is empty".into()));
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
            let data =
                std::fs::read(w).map_err(|e| Problem::Failed(format!("{}: {e}", clean(w))))?;
            sources.push(torrent_file(w.clone(), &data));
        }
    }
    Ok(sources)
}

/// What a link leads to. A server from before it downloaded files takes only torrents.
async fn follow(api: &Api, url: String) -> Result<LinkPreview> {
    let ask = InspectLinkRequest {
        url: url.clone(),
        login: None,
    };
    match api.ask("POST", "/downloads/inspect", &ask).await {
        Err(Problem::NotFound(_)) => Ok(LinkPreview::Torrent {
            source: AddSource::Url { url },
        }),
        led => led,
    }
}

/// Download the file at `url`. Gives its path in the API.
async fn add_file(api: &Api, args: &Add, url: String) -> Result<(String, String)> {
    let request = AddDownloadRequest {
        url,
        save_path: args.to.clone(),
        label: args.label.clone(),
        tags: args.tag.clone(),
        paused: args.paused,
        web_page: args.web_page,
        ..AddDownloadRequest::default()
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

/// Add one, and give its path in the API, and its id.
async fn add_one(api: &Api, args: &Add, request: AddTorrentRequest) -> Result<(String, String)> {
    let source = match request.source {
        AddSource::Url { url } => match follow(api, url.clone()).await? {
            LinkPreview::Torrent { source } => source,
            LinkPreview::File { .. } => return add_file(api, args, url).await,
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
        std::fs::read_to_string(path)
            .map_err(|e| Problem::Failed(format!("{}: {e}", clean(&path.to_string_lossy()))))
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
    for Source { called, source } in sources {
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
        match add_one(api, args, request).await {
            Ok((path, id)) => {
                if !out.json {
                    // A person wants the name.
                    let name = added_name(api, &path, &id).await;
                    let name = name.unwrap_or_else(|| called.clone());
                    let _ = writeln!(lines, "Added {}  {}", &id[..id.len().min(8)], clean(&name));
                }
                added.push(json!({ "source": called, "id": id }));
            }
            Err(Problem::Failed(m) | Problem::NotFound(m)) => {
                problems.push(format!("{}: {m}", clean(&called)));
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
        assert_eq!(m.source, AddSource::Magnet { uri: magnet.into() });
        let url = "https://t.example/dl/1?passkey=SECRET";
        assert_eq!(link(url).unwrap().called, "the link to t.example");
        assert_eq!(link("a.torrent"), None);
        assert_eq!(link(r"C:\a.torrent"), None);
    }

    #[test]
    fn standard_input_is_a_file_or_links() {
        let file = b"d4:infod4:name1:aee";
        let s = from_input(file).unwrap();
        assert!(matches!(&s[..], [s] if matches!(s.source, AddSource::TorrentFile { .. })));
        let s = from_input(b"d4:info\xff\xfe").unwrap();
        assert_eq!(s.len(), 1);
        let s = from_input(b"\nmagnet:?xt=urn:btih:aa\r\nhttps://t.example/x\n").unwrap();
        assert_eq!(s.len(), 2);
        assert!(matches!(&s[0].source, AddSource::Magnet { uri } if !uri.ends_with('\r')));
        for bad in [&b""[..], b"\n\n", b"https://t.example/x\nnonsense\n"] {
            assert!(matches!(from_input(bad), Err(Problem::Usage(_))));
        }
    }
}
