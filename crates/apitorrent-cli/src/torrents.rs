//! Which torrents a command is for, and the commands that change them.

use std::fmt::Write as _;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _};
use std::path::Path;

use apitorrent_types::announce::{AnnounceReport, AnnounceRequest};
use apitorrent_types::bulk::{BulkEdit, BulkFailure, BulkLimits, BulkReport};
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
use crate::output::{self, Output, clean, torrents};
use crate::problem::{Problem, Result};
use crate::sign_in::confirm;

/// Shorter beginnings of an id are more likely a mistyped name.
const SHORTEST_ID: usize = 4;

fn could_not_read(e: &io::Error) -> Problem {
    Problem::Failed(format!("couldn't read standard input: {e}"))
}

/// The torrents `wanted` names, each once.
pub(crate) async fn find(api: &Api, wanted: &[String]) -> Result<Vec<TorrentSummary>> {
    let all: Vec<TorrentSummary> = api.get("/torrents").await?;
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
    let mut found: Vec<TorrentSummary> = Vec::new();
    for name in &names {
        let t = one(&all, name)?;
        if !found.iter().any(|f| f.id == t.id) {
            found.push(t.clone());
        }
    }
    Ok(found)
}

fn one<'a>(all: &'a [TorrentSummary], wanted: &str) -> Result<&'a TorrentSummary> {
    let hash = wanted.to_ascii_lowercase();
    let is_hash = hash.len() >= SHORTEST_ID && hash.bytes().all(|b| b.is_ascii_hexdigit());
    let begins = |h: &Option<String>| h.as_ref().is_some_and(|h| h.starts_with(&hash));
    let mut matches: Vec<&TorrentSummary> = all.iter().filter(|t| t.name == wanted).collect();
    if matches.is_empty() && is_hash {
        matches = all
            .iter()
            .filter(|t| {
                t.id.starts_with(&hash) || begins(&t.info_hash_v1) || begins(&t.info_hash_v2)
            })
            .collect();
    }
    match matches[..] {
        [t] => Ok(t),
        [] => Err(Problem::NotFound(format!(
            "no torrent has the id or the name `{}`. See them with: apitorrent list",
            clean(wanted)
        ))),
        _ => {
            let which: Vec<String> = matches
                .iter()
                .take(10)
                .map(|t| format!("  {}  {}", t.id, clean(&t.name)))
                .collect();
            Err(Problem::NotFound(format!(
                "`{}` could be any of {}. Use the id, or more of it:\n{}",
                clean(wanted),
                torrents(matches.len()),
                which.join("\n")
            )))
        }
    }
}

fn name_of<'a>(found: &'a [TorrentSummary], id: &'a str) -> &'a str {
    found
        .iter()
        .find(|t| t.id == id)
        .map_or(id, |t| t.name.as_str())
}

/// Say what was done to each torrent, and fail if anything wasn't.
fn report(out: Output, found: &[TorrentSummary], done: &str, r: &BulkReport) -> Result<()> {
    out.show(r, || {
        let mut text = String::new();
        for id in &r.updated {
            let _ = writeln!(text, "{done} {}", clean(name_of(found, id)));
        }
        text
    })?;
    failures(found, &r.failed)
}

fn failures(found: &[TorrentSummary], failed: &[BulkFailure]) -> Result<()> {
    if failed.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = failed
        .iter()
        .map(|f| format!("{}: {}", clean(name_of(found, &f.id)), f.message))
        .collect();
    Err(Problem::Failed(lines.join("\n")))
}

/// Do something to each torrent on its own: one failing leaves the others.
async fn each(
    found: &[TorrentSummary],
    act: impl AsyncFn(&TorrentSummary) -> Result<()>,
) -> Result<BulkReport> {
    let mut r = BulkReport::default();
    for t in found {
        match act(t).await {
            Ok(()) => r.updated.push(t.id.clone()),
            Err(Problem::Failed(message) | Problem::NotFound(message)) => {
                r.failed.push(BulkFailure {
                    id: t.id.clone(),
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
    let found = find(api, &args.torrents.torrents).await?;
    let r = each(&found, async |t| {
        if args.force {
            let path = format!("/torrents/{}/force-start", t.id);
            let on = ForceStartRequest { on: true };
            api.tell("PUT", &path, &on).await?;
        }
        api.call("POST", &format!("/torrents/{}/resume", t.id))
            .await
    })
    .await?;
    report(out, &found, "Started", &r)
}

pub(crate) async fn stop(api: &Api, args: &Torrents, out: Output) -> Result<()> {
    let found = find(api, &args.torrents).await?;
    let r = each(&found, async |t| {
        api.call("POST", &format!("/torrents/{}/pause", t.id)).await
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
    let found = find(api, &args.torrents.torrents).await?;
    if args.delete_files && !args.yes {
        // Ids from a pipe leave nobody to ask.
        if !io::stdin().is_terminal() {
            return Err(Problem::Usage(
                "nobody is here to ask: add --yes to delete files for good".into(),
            ));
        }
        for t in &found {
            eprintln!("  {}  {}", clean(&t.name), output::bytes(t.size));
        }
        let which = torrents(found.len());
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
        api.call("DELETE", &format!("/torrents/{}{query}", t.id))
            .await
    })
    .await?;
    let done = match (args.trash, args.delete_files) {
        (true, _) => "Removed, and its files moved to the trash:",
        (_, true) => "Removed, and its files deleted:",
        _ => "Removed",
    };
    report(out, &found, done, &r)
}

/// Change settings of several torrents with one request.
async fn change(
    api: &Api,
    wanted: &Torrents,
    out: Output,
    done: &str,
    edit: BulkEdit,
) -> Result<()> {
    let found = find(api, &wanted.torrents).await?;
    let ids = found.iter().map(|t| t.id.clone()).collect();
    let r: BulkReport = api
        .ask("PATCH", "/torrents", &BulkEdit { ids, ..edit })
        .await?;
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
        match api
            .ask::<AddTorrentResponse>("POST", "/torrents", &request)
            .await
        {
            Ok(AddTorrentResponse { id }) => {
                if !out.json {
                    // The answer has only the id; a person wants the name.
                    let name = api
                        .get::<TorrentDetail>(&format!("/torrents/{id}"))
                        .await
                        .map_or_else(|_| called.clone(), |d| d.summary.name);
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
