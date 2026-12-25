//! Saved filters: each user's own, in each space.

use apitorrent_text::{Text, text};
use apitorrent_types::filters::{MAX_NAME, MAX_SAVED, SaveFilterRequest, SavedFilter};
use apitorrent_types::spaces::SpaceId;

use crate::{Core, CoreError};

impl Core {
    /// One user's saved filters in a space, by name.
    pub async fn saved_filters(
        &self,
        space: SpaceId,
        user: &str,
    ) -> Result<Vec<SavedFilter>, CoreError> {
        let user = user.to_owned();
        self.db(move |db| db.saved_filters(space, &user)).await
    }

    /// Save filters under a name the user doesn't use yet in this space.
    pub async fn save_filter(
        &self,
        space: SpaceId,
        user: &str,
        req: SaveFilterRequest,
    ) -> Result<SavedFilter, CoreError> {
        let name = checked_name(&req)?;
        let user = user.to_owned();
        self.db(move |db| {
            let have = db.saved_filters(space, &user)?;
            if have.len() >= MAX_SAVED {
                return Ok(Err(text!("at most {max} saved filters", max = MAX_SAVED)));
            }
            if have.iter().any(|f| f.name == name) {
                return Ok(Err(taken(&name)));
            }
            let id = db.insert_saved_filter(space, &user, &name, &req.filters)?;
            Ok(Ok(SavedFilter {
                id,
                name,
                filters: req.filters,
            }))
        })
        .await?
        .map_err(CoreError::InvalidRequest)
    }

    /// Give one another name, other filters, or both.
    pub async fn change_saved_filter(
        &self,
        space: SpaceId,
        user: &str,
        id: i64,
        req: SaveFilterRequest,
    ) -> Result<SavedFilter, CoreError> {
        let name = checked_name(&req)?;
        let user = user.to_owned();
        self.db(move |db| {
            let have = db.saved_filters(space, &user)?;
            if have.iter().any(|f| f.name == name && f.id != id) {
                return Ok(Err(CoreError::InvalidRequest(taken(&name))));
            }
            let saved = SavedFilter {
                id,
                name,
                filters: req.filters,
            };
            Ok(if db.update_saved_filter(space, &user, &saved)? {
                Ok(saved)
            } else {
                Err(gone())
            })
        })
        .await?
    }

    pub async fn delete_saved_filter(
        &self,
        space: SpaceId,
        user: &str,
        id: i64,
    ) -> Result<(), CoreError> {
        let user = user.to_owned();
        if self
            .db(move |db| db.delete_saved_filter(space, &user, id))
            .await?
        {
            Ok(())
        } else {
            Err(gone())
        }
    }

    /// Forget everything saved for a user who was deleted.
    pub async fn forget_user(&self, user: &str) -> Result<(), CoreError> {
        let user = user.to_owned();
        self.db(move |db| db.delete_users_filters(&user)).await
    }
}

fn taken(name: &str) -> Text {
    text!("there is already a saved filter named \"{name}\"", name)
}

fn gone() -> CoreError {
    CoreError::InvalidRequest(text!("no such saved filter; it may have been deleted"))
}

/// The name to save under, once it and the filters are fine.
pub(crate) fn checked_name(req: &SaveFilterRequest) -> Result<String, CoreError> {
    req.filters.check().map_err(CoreError::InvalidRequest)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidRequest(text!("a name is needed")));
    }
    if name.chars().count() > MAX_NAME {
        return Err(CoreError::InvalidRequest(text!(
            "a name may have at most {most} characters",
            most = MAX_NAME
        )));
    }
    Ok(name.to_owned())
}
