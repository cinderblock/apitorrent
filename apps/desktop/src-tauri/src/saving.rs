//! Saving a torrent's files from the server to this computer: one as it is, or several as a
//! zip. They can be large, so it says how far it is and can be stopped.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{Runtime, State};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::oneshot;

use apitorrent_types::ApiError;

use crate::backend::{Answer, problem};
use crate::commands::{CmdResult, ask_where};
use crate::media::is_file_content;
use crate::state::AppState;

/// How often the page hears how far a save is.
const TELL_EVERY: Duration = Duration::from_millis(500);

/// The largest playlist the page may save: it holds one link.
const MAX_PLAYLIST: usize = 16 * 1024;

/// Saves under way, by the number the page gave them.
pub type Saves = Mutex<HashMap<u32, oneshot::Sender<()>>>;

/// How far a save is.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    done: u64,
    /// `None` when the server didn't say.
    total: Option<u64>,
}

/// Why the server won't send something, as it said it.
#[derive(Debug, Clone, Serialize)]
pub struct Refusal {
    status: u16,
    code: String,
    message: String,
}

/// Whether an API path is a torrent's files in a zip (`…/torrents/<id>/archive`, with `files`).
fn is_archive(path: &str) -> bool {
    let (route, query) = path
        .split_once('?')
        .map_or((path, None), |(r, q)| (r, Some(q)));
    let id = || {
        let (_, rest) = route.split_once("/api/v1/torrents/")?;
        rest.strip_suffix("/archive")
    };
    let files = |q: &str| {
        q.strip_prefix("files=").is_some_and(|f| {
            !f.is_empty()
                && f.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b','))
        })
    };
    apitorrent_client::is_api_path(path)
        && id().is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
        && query.is_none_or(files)
}

async fn refusal(mut answer: Answer) -> CmdResult<Refusal> {
    let r = answer.read().await?;
    let message = problem(&r);
    let code =
        serde_json::from_slice::<ApiError>(&r.body).map_or_else(|_| String::new(), |e| e.code);
    Ok(Refusal {
        status: r.status,
        code,
        message,
    })
}

/// Ask for the byte at `at` of a file, or the start of an archive: `None` when the server sends
/// it, else why it can't.
#[tauri::command]
pub async fn check_content(
    state: State<'_, AppState>,
    path: String,
    at: u64,
) -> CmdResult<Option<Refusal>> {
    if !is_file_content(&path) && !is_archive(&path) {
        return Err(format!("not a torrent's files: {path}"));
    }
    let answer = state
        .backend()
        .await?
        .open(&path, Some(&format!("bytes={at}-{at}")))
        .await?;
    match answer.status() {
        200..300 => Ok(None),
        _ => refusal(answer).await.map(Some),
    }
}

/// Save what is at an API path where the user says. `false` when the user cancels, in the
/// dialog or later with [`stop_saving`]. The file gets its name once it is whole.
#[tauri::command]
pub async fn save_content<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    state: State<'_, AppState>,
    path: String,
    name: String,
    id: u32,
    progress: Channel<Progress>,
) -> CmdResult<bool> {
    // Before asking where, so that nobody picks a place for nothing.
    if let Some(refused) = check_content(state.clone(), path.clone(), 0).await? {
        return Err(refused.message);
    }
    let extension = Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("*");
    let kind = extension.to_uppercase();
    let Some(to) = ask_where(&window, &name, &kind, extension).await? else {
        return Ok(false);
    };
    let answer = state.backend().await?.open(&path, None).await?;
    if answer.status() != 200 {
        return Err(refusal(answer).await?.message);
    }
    let (stop, stopped) = oneshot::channel();
    state.saves.lock().expect("not poisoned").insert(id, stop);
    let saved = tokio::select! {
        r = write(answer, &to, &progress) => r.map(|()| true),
        _ = stopped => Ok(false),
    };
    state.saves.lock().expect("not poisoned").remove(&id);
    saved
}

/// Stop a save. What it wrote is removed.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn stop_saving(state: State<'_, AppState>, id: u32) {
    if let Some(stop) = state.saves.lock().expect("not poisoned").remove(&id) {
        let _ = stop.send(());
    }
}

/// Save a playlist the page made, where the user says.
#[tauri::command]
pub async fn save_playlist<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    name: String,
    text: String,
) -> CmdResult<bool> {
    if !text.starts_with("#EXTM3U\n") || text.len() > MAX_PLAYLIST {
        return Err("not a playlist".to_owned());
    }
    let name = format!("{}.m3u8", name.trim_end_matches(".m3u8"));
    let Some(to) = ask_where(&window, &name, "Playlist", "m3u8").await? else {
        return Ok(false);
    };
    tokio::fs::write(&to, text)
        .await
        .map_err(|e| format!("can't write {}: {e}", to.display()))?;
    Ok(true)
}

/// Write an answer to `to`, by way of a file beside it.
async fn write(mut answer: Answer, to: &Path, progress: &Channel<Progress>) -> CmdResult<()> {
    let failed = |e: std::io::Error| format!("can't write {}: {e}", to.display());
    let folder = to.parent().ok_or("a file can't be saved there")?;
    let mut part = tempfile::Builder::new();
    part.prefix(".apitorrent-").suffix(".part");
    // As any new file, not only for its owner as `tempfile` would have it.
    #[cfg(unix)]
    part.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let part = part.tempfile_in(folder).map_err(failed)?;
    let mut out = tokio::fs::File::from_std(part.reopen().map_err(failed)?);

    let total = answer.header("content-length").and_then(|n| n.parse().ok());
    let mut done = 0;
    let mut told: Option<Instant> = None;
    while let Some(chunk) = answer.chunk().await? {
        out.write_all(&chunk).await.map_err(failed)?;
        done += chunk.len() as u64;
        if told.is_none_or(|t| t.elapsed() >= TELL_EVERY) {
            told = Some(Instant::now());
            let _ = progress.send(Progress { done, total });
        }
    }
    out.flush().await.map_err(failed)?;
    drop(out);
    if total.is_some_and(|t| t != done) {
        return Err("the connection to the server broke off".to_owned());
    }
    // The dialog has asked about replacing a file that was there.
    part.persist(to).map_err(|e| failed(e.error))?;
    mark(to);
    Ok(())
}

/// Tell Windows the file came from elsewhere, as a browser does for a download, so that it asks
/// before running one.
fn mark(path: &Path) {
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        if let Err(e) = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n") {
            // Only NTFS has these.
            tracing::debug!(error = %e, "couldn't mark a saved file as downloaded");
        }
    }
    #[cfg(not(windows))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives() {
        assert!(is_archive("/api/v1/torrents/0a9f/archive"));
        assert!(is_archive(
            "/s/tv/api/v1/torrents/0a9f/archive?files=0-9,12"
        ));
        for other in [
            "/api/v1/torrents/0a9f/archive?files=",
            "/api/v1/torrents/0a9f/archive?files=1&x=2",
            "/api/v1/torrents/../archive",
            "/api/v1/torrents//archive",
            "/api/v1/settings?x=/api/v1/torrents/0a9f/archive",
            "https://example.com/api/v1/torrents/0a9f/archive",
        ] {
            assert!(!is_archive(other), "{other}");
        }
    }

    fn quiet() -> Channel<Progress> {
        Channel::new(|_| Ok(()))
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[tokio::test]
    async fn a_file_gets_its_name_once_it_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        std::fs::write(&to, "old").unwrap();
        let cut = Answer::of(200, &[b"abc"]).with_header("content-length", "8");
        assert!(write(cut, &to, &quiet()).await.is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"old");
        assert_eq!(names(dir.path()), ["a.bin"], "nothing is left behind");

        let whole = Answer::of(200, &[b"abc", b"defgh"]).with_header("content-length", "8");
        write(whole, &to, &quiet()).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
        assert_eq!(names(dir.path()), ["a.bin"]);
    }
}
