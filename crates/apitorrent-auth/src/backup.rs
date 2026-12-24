//! Users in a backup of the server, and adding them from one.
//!
//! - A backup has who there is and how they sign in: password hashes, and the public keys of
//!   passkeys. It never has sessions, API tokens, paired devices, or links. One that was
//!   revoked must not work again.
//! - Adding never changes who is here. A backup may come from anywhere, so everything in it is
//!   checked, and the caller makes sure that a server admin who signed in recently asks for it.

use std::collections::HashMap;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use webauthn_rs::prelude::Passkey;

use apitorrent_types::auth::Role;
use apitorrent_types::backup::RestoreUser;
use apitorrent_types::spaces::{SpaceId, SpaceRole};

use crate::enroll::is_constraint;
use crate::store::{self, PasskeyRow, UserRow};
use crate::{
    Auth, AuthError, ClientMeta, Result, clean_label, internal, normalize_username, password,
    secret,
};

/// A user as a backup has them.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedUser {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub role: Role,
    #[serde(default)]
    pub password_hash: Option<String>,
    #[serde(default)]
    pub disabled: bool,
    /// By the spaces' ids in the backup.
    #[serde(default)]
    pub spaces: Vec<(SpaceId, SpaceRole)>,
    #[serde(default)]
    pub passkeys: Vec<SavedPasskey>,
}

/// A passkey's public half. It works only on servers with the same address.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPasskey {
    pub rp_id: String,
    pub name: String,
    pub passkey: serde_json::Value,
    pub created_at: i64,
}

impl std::fmt::Debug for SavedUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedUser")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SavedPasskey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedPasskey")
            .field("rp_id", &self.rp_id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A [`SavedUser`] that was checked.
struct Checked {
    user: UserRow,
    passkeys: Vec<(SavedPasskey, Passkey)>,
}

fn check(u: &SavedUser) -> Result<Checked> {
    let invalid = |why: &str| AuthError::InvalidRequest(why.to_owned());
    let id = Uuid::parse_str(&u.id).map_err(|_| invalid("their id isn't one"))?;
    if let Some(hash) = &u.password_hash
        && !password::acceptable(hash)
    {
        return Err(invalid("their password can't be checked by this version"));
    }
    let passkeys = u
        .passkeys
        .iter()
        .map(|p| {
            let key = serde_json::from_value(p.passkey.clone())
                .map_err(|_| invalid("one of their passkeys can't be read"))?;
            let name = clean_label(&p.name, "passkey names")?;
            Ok((SavedPasskey { name, ..p.clone() }, key))
        })
        .collect::<Result<_>>()?;
    Ok(Checked {
        user: UserRow {
            id: id.to_string(),
            name: normalize_username(&u.name)?,
            display_name: clean_label(&u.display_name, "display names")?,
            role: u.role,
            password_hash: u.password_hash.clone(),
            disabled: u.disabled,
        },
        passkeys,
    })
}

impl Auth {
    /// Every user, for a backup.
    pub fn users_to_save(&self) -> Result<Vec<SavedUser>> {
        let users = store::users(&self.db())?;
        users
            .into_iter()
            .map(|u| {
                let passkeys = store::passkeys_for_user(&self.db(), &u.id, None)?
                    .into_iter()
                    .map(|p| {
                        Ok(SavedPasskey {
                            rp_id: p.rp_id,
                            name: p.name,
                            passkey: serde_json::from_str(&p.passkey).map_err(internal)?,
                            created_at: p.created_at,
                        })
                    })
                    .collect::<Result<_>>()?;
                Ok(SavedUser {
                    spaces: self.memberships(&u.id)?,
                    passkeys,
                    id: u.id,
                    name: u.name,
                    display_name: u.display_name,
                    role: u.role,
                    password_hash: u.password_hash,
                    disabled: u.disabled,
                })
            })
            .collect()
    }

    fn saved_user_is_here(&self, u: &UserRow) -> Result<bool> {
        let conn = self.db();
        Ok(store::user_by_id(&conn, &u.id)?.is_some()
            || store::user_by_name(&conn, &u.name)?.is_some())
    }

    /// What [`Self::add_saved_user`] would do.
    pub fn preview_saved_user(&self, u: &SavedUser) -> Result<RestoreUser> {
        let (here, problem) = match check(u) {
            Ok(c) => (self.saved_user_is_here(&c.user)?, None),
            Err(e) => (false, Some(e.to_string())),
        };
        Ok(RestoreUser {
            name: u.name.clone(),
            display_name: u.display_name.clone(),
            server_admin: u.role == Role::Admin,
            disabled: u.disabled,
            here,
            problem,
        })
    }

    /// Add a user from a backup, whose spaces have the ids here that `spaces` says. `false` if
    /// they are here, or someone else with their name is: nothing changes.
    pub fn add_saved_user(
        &self,
        u: &SavedUser,
        spaces: &HashMap<SpaceId, SpaceId>,
    ) -> Result<bool> {
        let Checked { user, passkeys } = check(u)?;
        if self.saved_user_is_here(&user)? {
            return Ok(false);
        }
        let now = self.now();
        let mut conn = self.db();
        let tx = conn.transaction()?;
        store::insert_user(&tx, &user, now)?;
        if user.disabled {
            tx.execute(
                "UPDATE users SET disabled_at = ?2 WHERE id = ?1",
                params![user.id, now],
            )?;
        }
        let mut first = None;
        for (space, role) in &u.spaces {
            let Some(space) = spaces.get(space) else {
                continue;
            };
            first.get_or_insert(*space);
            tx.execute(
                "INSERT OR IGNORE INTO space_members (user_id, space_id, role)
                 VALUES (?1, ?2, ?3)",
                params![user.id, space, role.as_str()],
            )?;
        }
        tx.execute(
            "UPDATE users SET last_space_id = ?2 WHERE id = ?1",
            params![user.id, first],
        )?;
        for (saved, key) in passkeys {
            let row = PasskeyRow {
                id: secret::public_id(),
                user_id: user.id.clone(),
                rp_id: saved.rp_id,
                name: saved.name,
                passkey: serde_json::to_string(&key).map_err(internal)?,
                created_at: saved.created_at,
                last_used_at: None,
            };
            match store::insert_passkey(&tx, &row, key.cred_id().as_ref()) {
                Err(e) if is_constraint(&e) => {
                    return Err(AuthError::Conflict(
                        "one of their passkeys is someone else's here".into(),
                    ));
                }
                other => other?,
            }
        }
        tx.commit()?;
        self.log_with(
            &conn,
            "user_restored",
            Some(&user.id),
            &ClientMeta::default(),
            &user.name,
        );
        Ok(true)
    }
}
