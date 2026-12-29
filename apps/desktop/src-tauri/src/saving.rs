//! Saving a torrent's files from the server to this computer: one as it is, or several as a
//! zip. The page asks for one here, and then it is up to `save_queue`.

use apitorrent_text::{Text, text};
use std::path::Path;

use serde::Serialize;
use tauri::{Runtime, State};

use apitorrent_types::ApiError;

use crate::backend::{Answer, problem};
use crate::commands::{CmdResult, ask_where};
use crate::media::is_file_content;
use crate::save_queue::SavesView;
use crate::state::AppState;

/// The largest playlist the page may save: it holds one link.
const MAX_PLAYLIST: usize = 16 * 1024;
/// How a config file of `apitorrent-dlnad` starts, and the largest that the page may save.
const TV_CONFIG: &str = "# The settings of apitorrent-dlnad";
const MAX_TV_CONFIG: usize = 16 * 1024;

/// Why the server won't send something, as it said it.
#[derive(Debug, Clone, Serialize)]
pub struct Refusal {
    pub status: u16,
    pub code: String,
    pub message: Text,
}

/// Whether an API path is a torrent's files in a zip (`…/torrents/<id>/archive`, with `files`).
pub(crate) fn is_archive(path: &str) -> bool {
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

pub(crate) async fn refusal(mut answer: Answer) -> CmdResult<Refusal> {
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
        return Err(text!("not a torrent's files: {path}", path));
    }
    let answer = state
        .backend()
        .await?
        .open(&path, Some(&format!("bytes={at}-{at}")), None)
        .await?;
    match answer.status() {
        200..300 => Ok(None),
        _ => refusal(answer).await.map(Some),
    }
}

/// Ask where to save what is at an API path, and put it in the queue. `false` when the user
/// cancels. `id` is the page's own number for it: one that comes again is the same call, sent
/// once more by a page that is gone, and does nothing.
#[tauri::command]
pub async fn save_content<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    state: State<'_, AppState>,
    path: String,
    name: String,
    id: u32,
) -> CmdResult<bool> {
    if !state.saves.is_new(id) {
        return Ok(false);
    }
    let from = {
        let active = state.active.read().await;
        active.as_ref().map(|a| a.profile.id.clone())
    };
    let from = from.ok_or(text!("not connected: choose a profile first"))?;
    // Before asking where, so that nobody picks a place for nothing.
    if let Some(refused) = check_content(state.clone(), path.clone(), 0).await? {
        return Err(refused.message);
    }
    let extension = Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("*");
    let kind = Text::raw(extension.to_uppercase());
    let Some(to) = ask_where(&window, &name, &kind, extension).await? else {
        return Ok(false);
    };
    // As the user called it.
    let name = to.file_name().map_or(name, |n| n.display().to_string());
    state.saves.add(id, (from, path), name, to)?;
    Ok(true)
}

/// The files being saved, in the order they were asked for.
// Tauri hands commands their arguments by value.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_list(state: State<'_, AppState>) -> SavesView {
    state.saves.view()
}

/// Take one out of the list: what there is of it is removed, unless it is whole.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_remove(state: State<'_, AppState>, id: u32) {
    state.saves.remove(id);
}

/// Stop one, and keep what there is of it.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_stop(state: State<'_, AppState>, id: u32) {
    state.saves.stop(id);
}

/// Go on with one that was stopped or failed.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_retry(state: State<'_, AppState>, id: u32) {
    state.saves.retry(id);
}

/// Take the saved ones out of the list.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_clear(state: State<'_, AppState>) {
    state.saves.clear();
}

/// How many to save at once; `None` for all of them.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_at_once(state: State<'_, AppState>, at_once: Option<u32>) -> CmdResult<()> {
    if at_once == Some(0) {
        return Err(text!("at least one at a time"));
    }
    state.saves.set_at_once(at_once);
    Ok(())
}

/// Whether new ones have another name until they are whole.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn saves_temporary_names(state: State<'_, AppState>, on: bool) {
    state.saves.set_temporary_names(on);
}

/// Save a playlist the page made, where the user says.
#[tauri::command]
pub async fn save_playlist<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    name: String,
    text: String,
) -> CmdResult<bool> {
    if !text.starts_with("#EXTM3U\n") || text.len() > MAX_PLAYLIST {
        return Err(text!("not a playlist"));
    }
    let name = format!("{}.m3u8", name.trim_end_matches(".m3u8"));
    let Some(to) = ask_where(&window, &name, &text!("Playlist"), "m3u8").await? else {
        return Ok(false);
    };
    tokio::fs::write(&to, text)
        .await
        .map_err(|e| text!("can't write {path}", path = to.display(); e))?;
    Ok(true)
}

/// Save a config file of `apitorrent-dlnad` that the page made, where the user says.
#[tauri::command]
pub async fn save_tv_config<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    text: String,
) -> CmdResult<bool> {
    if !text.starts_with(TV_CONFIG) || text.len() > MAX_TV_CONFIG {
        return Err(text!("not a config file of apitorrent-dlnad"));
    }
    let name = "apitorrent-dlnad.toml";
    let Some(to) = ask_where(&window, name, &text!("Config file"), "toml").await? else {
        return Ok(false);
    };
    tokio::fs::write(&to, text)
        .await
        .map_err(|e| text!("can't write {path}", path = to.display(); e))?;
    Ok(true)
}

/// Tell Windows the file came from elsewhere, as a browser does for a download, so that it asks
/// before running one.
pub(crate) fn mark(path: &Path) {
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
}
