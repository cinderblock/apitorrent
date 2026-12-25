//! `apitorrent link`: a link to one file, for a player or a browser that isn't signed in.

use apitorrent_types::links::{CreateLinkRequest, CreatedLink};
use apitorrent_types::{TorrentDetail, TorrentFile};

use crate::api::Api;
use crate::args::Link;
use crate::output::{Output, clean, duration};
use crate::problem::{Problem, Result};
use crate::torrents::find;

/// How many files to name when a torrent has several.
const NAMED: usize = 20;

pub(crate) async fn link(api: &Api, args: &Link, out: Output) -> Result<()> {
    let found = find(api, std::slice::from_ref(&args.torrent)).await?;
    let [t] = &found[..] else {
        return Err(Problem::Usage(say!("a link is to a file of one torrent")));
    };
    let d: TorrentDetail = api.get(&format!("/torrents/{}", t.id)).await?;
    let file = pick(&d.files, args.file.as_deref())?;
    let made: CreatedLink = api
        .ask(
            "POST",
            "/links",
            &CreateLinkRequest {
                torrent: t.id.clone(),
                file: Some(file.index),
                inside: None,
                folder: None,
                hours: Some(args.hours),
            },
        )
        .await?;
    // Beside the link and not with it, so that a player can be given the output as it is.
    if !out.json {
        eprintln!(
            "{}",
            say!(
                "Whoever has this link can download {name} for {time}, or until you revoke it on \
                 your account page:",
                name = clean(&made.link.name),
                time = duration(u64::from(args.hours) * 3600)
            )
        );
    }
    out.show(&made, || format!("{}\n", made.url))
}

/// The file `wanted` names: its whole path or name, or else a part that only one has.
fn pick<'a>(files: &'a [TorrentFile], wanted: Option<&str>) -> Result<&'a TorrentFile> {
    let named = |f: &TorrentFile, w: &str| f.path == w || f.path.rsplit('/').next() == Some(w);
    let matches: Vec<&TorrentFile> = match wanted {
        None => files.iter().collect(),
        Some(w) => {
            let whole: Vec<_> = files.iter().filter(|f| named(f, w)).collect();
            let part = w.to_lowercase();
            if whole.is_empty() {
                files
                    .iter()
                    .filter(|f| f.path.to_lowercase().contains(&part))
                    .collect()
            } else {
                whole
            }
        }
    };
    match matches[..] {
        [f] => Ok(f),
        [] => Err(Problem::NotFound(match wanted {
            Some(w) => say!(
                "none of its files has `{text}` in its name",
                text = clean(w)
            ),
            None => say!("its files aren't known yet"),
        })),
        _ => {
            let mut which: Vec<String> = matches
                .iter()
                .take(NAMED)
                .map(|f| format!("  {}", clean(&f.path)))
                .collect();
            if matches.len() > NAMED {
                let count = matches.len() - NAMED;
                which.push(format!("  {}", say!("and {count} more", count)));
            }
            Err(Problem::NotFound(format!(
                "{}\n{}",
                say!("say which file with --file; a part of its name is enough:"),
                which.join("\n")
            )))
        }
    }
}
