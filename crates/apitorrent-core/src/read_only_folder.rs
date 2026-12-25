//! The setting for the read-only folder, and how the folder is doing. `apitorrent-mount` shows
//! it: that crate reads files through this one, so it follows the setting from outside.

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use apitorrent_types::read_only_folder::{
    ReadOnlyFolder, ReadOnlyFolderState, ReadOnlyFolderStatus,
};
use tokio::sync::Notify;

use crate::{Core, CoreError};

#[derive(Debug, Default)]
pub(crate) struct FolderState {
    /// The setting changed.
    wake: Notify,
    status: Mutex<ReadOnlyFolderStatus>,
}

/// Tidy and check the setting, as far as that goes without the disk.
fn clean(f: &mut ReadOnlyFolder) -> Result<(), Text> {
    f.path = f.path.trim().to_owned();
    if f.path.is_empty() {
        return if f.enabled {
            Err(text!("the read-only folder needs a path"))
        } else {
            Ok(())
        };
    }
    if !Path::new(&f.path).is_absolute() {
        return Err(text!(
            "the read-only folder must be a full path: {path}",
            path = f.path
        ));
    }
    Ok(())
}

impl Core {
    /// Check the read-only folder of new settings. One that is as it was is fine, so that it
    /// never keeps other settings from being saved.
    pub(crate) fn check_read_only_folder(&self, f: &mut ReadOnlyFolder) -> Result<(), CoreError> {
        clean(f).map_err(CoreError::InvalidRequest)?;
        if !f.enabled || *f == self.settings().read_only_folder {
            return Ok(());
        }
        if !self.read_only_folder_status().supported {
            return Err(CoreError::InvalidRequest(text!(
                "this server can't show a read-only folder: that works on Linux only"
            )));
        }
        // Whatever looks through the downloads would find every file a second time.
        let path = Path::new(&f.path);
        if let Some(taken) = self
            .folders_in_use()
            .iter()
            .find(|t| path.starts_with(t) || t.starts_with(path))
        {
            return Err(CoreError::InvalidRequest(text!(
                "the read-only folder can't be in {taken}, nor {taken} in it: use a folder of its own",
                taken = taken.display()
            )));
        }
        Ok(())
    }

    /// The server's own folders, and those torrents download to.
    pub(crate) fn folders_in_use(&self) -> Vec<PathBuf> {
        let config = &self.inner.config;
        let mut all = vec![config.data_dir.clone(), config.download_dir.clone()];
        for s in self.spaces() {
            all.push(self.download_dir(s.id));
            all.extend(s.settings.storage_roots.iter().map(PathBuf::from));
        }
        all
    }

    /// After new settings: have whoever shows the folder look at them.
    pub(crate) fn read_only_folder_changed(&self, old: &ReadOnlyFolder) {
        if *old == self.settings().read_only_folder {
            return;
        }
        let folder = &self.inner.read_only_folder;
        {
            let mut status = folder.status.lock().expect("folder status lock poisoned");
            if status.supported {
                status.state = ReadOnlyFolderState::Changing;
                status.problem = None;
                status.error = None;
            }
        }
        folder.wake.notify_one();
    }

    pub fn read_only_folder_status(&self) -> ReadOnlyFolderStatus {
        let status = &self.inner.read_only_folder.status;
        status.lock().expect("folder status lock poisoned").clone()
    }

    /// For the one who shows the folder: say how it is doing.
    pub fn set_read_only_folder_status(&self, status: ReadOnlyFolderStatus) {
        let known = &self.inner.read_only_folder.status;
        *known.lock().expect("folder status lock poisoned") = status;
    }

    /// For the one who shows the folder: wait for its setting to change.
    pub async fn read_only_folder_setting_changed(&self) {
        self.inner.read_only_folder.wake.notified().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_needs_a_full_path_once_it_is_on() {
        let checked = |enabled, path: &str| {
            let mut f = ReadOnlyFolder {
                enabled,
                path: path.to_owned(),
                everyone: false,
            };
            clean(&mut f).map(|()| f.path)
        };
        let full = if cfg!(windows) { r"C:\media" } else { "/media" };
        assert_eq!(checked(true, &format!(" {full} ")).unwrap(), full);
        assert_eq!(checked(false, "  ").unwrap(), "");
        assert!(checked(true, " ").is_err());
        assert!(checked(true, "media").is_err());
        assert!(checked(false, "media").is_err());
    }
}
