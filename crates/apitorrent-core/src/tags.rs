//! A torrent's tags: any number of them, next to its one label. They only describe it: its
//! label alone picks its group and the folder a new one goes to. See
//! [`apitorrent_types::tags`] for what a tag may be.

use apitorrent_types::tags::{self, TagEdit};

use crate::{Core, CoreError, Key};

/// Tags checked and ready to keep.
pub(crate) fn checked(tags: &[String]) -> Result<Vec<String>, CoreError> {
    tags::checked(tags).map_err(CoreError::InvalidRequest)
}

impl Core {
    /// Change a torrent's tags; the ones `edit` doesn't name stay.
    pub async fn edit_tags(&self, key: &Key, edit: &TagEdit) -> Result<(), CoreError> {
        self.store_tags(key, edit).await?;
        self.refresh();
        Ok(())
    }

    /// [`Self::edit_tags`] without refreshing the list, for many of them followed by one
    /// refresh.
    pub(crate) async fn store_tags(&self, key: &Key, edit: &TagEdit) -> Result<(), CoreError> {
        // One at a time: two clients each adding a tag both get theirs in.
        let _tagging = self.inner.tagging.lock().await;
        let current = self.tags_of(key).ok_or(CoreError::NotFound)?;
        let tags = edit.apply(&current).map_err(CoreError::InvalidRequest)?;
        if tags == current {
            return Ok(());
        }
        let (k, stored) = (key.clone(), tags.clone());
        self.db(move |db| db.set_tags(&k, &stored)).await?;
        // A magnet link can become a torrent while this waits for the database: both are
        // set, the link first, as the torrent is started from it.
        if let Some(p) = self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .get_mut(key)
        {
            p.tags.clone_from(&tags);
        }
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.tags = tags;
        }
        Ok(())
    }

    fn tags_of(&self, key: &Key) -> Option<Vec<String>> {
        let pending = self.inner.pending.read().expect("pending lock poisoned");
        if let Some(p) = pending.get(key) {
            return Some(p.tags.clone());
        }
        drop(pending);
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        torrents.get(key).map(|e| e.tags.clone())
    }
}
