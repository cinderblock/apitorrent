//! The app's language: of its messages, dialogs, and tray menu, and of what it asks servers to
//! answer in.
//!
//! The web UI owns the choice and tells the app through [`language_set`], as with the theme; the
//! app keeps a copy in `language.json`, for what it says before a page has loaded.

use std::path::{Path, PathBuf};

use apitorrent_text::{Language, Text, text};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime, State};

use crate::state::AppState;

#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    language: String,
}

fn file(config: &Path) -> PathBuf {
    config.join("language.json")
}

/// The saved one; none on the first start, or when it can't be read.
pub fn load(config: &Path) -> Option<Language> {
    let raw = std::fs::read(file(config)).ok()?;
    let stored: Stored = serde_json::from_slice(&raw).ok()?;
    Language::from_tag(&stored.language)
}

fn save(config: &Path, language: Language) -> std::io::Result<()> {
    std::fs::create_dir_all(config)?;
    let path = file(config);
    let tmp = path.with_extension("json.tmp");
    let language = language.tag().to_owned();
    std::fs::write(&tmp, serde_json::to_vec(&Stored { language })?)?;
    std::fs::rename(tmp, path)
}

/// The web UI shows this language: remember it, and speak it too.
// Tauri hands commands their arguments by value.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub fn language_set<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    language: String,
) -> Result<(), Text> {
    let language = Language::from_tag(&language);
    if apitorrent_text::current() == language {
        return Ok(());
    }
    apitorrent_text::set_default(language);
    crate::translate_tray(&app).map_err(Text::raw)?;
    if let Some(l) = language {
        save(&state.dirs.config, l).map_err(|e| text!("couldn't save the language"; e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), None);
        save(dir.path(), Language::Arabic).unwrap();
        assert_eq!(load(dir.path()), Some(Language::Arabic));
        std::fs::write(file(dir.path()), b"{\"language\":\"tlh\"}").unwrap();
        assert_eq!(load(dir.path()), None);
    }
}
