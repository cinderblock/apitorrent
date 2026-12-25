//! Channels and subscriptions in a backup. What rules took and did is in `backup::parts`.
//!
//! Subscribers pin the key a channel is signed with, and refuse a revision that goes back. So the
//! key is in the backup too, and a restored channel's revision is ahead of any it can have had.

use apitorrent_text::{Text, text};
use std::collections::HashMap;

use apitorrent_types::automation::{ChannelSpec, SubscriptionSpec};
use apitorrent_types::backup::RestoreKind;
use apitorrent_types::spaces::SpaceId;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::channel::{ChannelKey, write_private};
use super::channels::{MAX_CHANNELS, MAX_SUBSCRIPTIONS};
use super::db::SubscriptionRow;
use super::{now_ms, valid_slug};
use crate::backup::secrets::Stripper;
use crate::backup::{Tally, why};
use crate::{Core, CoreError};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct SavedChannels {
    /// PKCS#8, in base64. `None`: it was left out.
    key: Option<String>,
    public_key: String,
    channels: Vec<SavedChannel>,
    subscriptions: Vec<SavedSubscription>,
}

impl std::fmt::Debug for SavedChannels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedChannels")
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedChannel {
    id: String,
    /// Its id in the backup's database, as below.
    space: SpaceId,
    /// A `ChannelSpec`, of the version that made the backup.
    spec: Value,
    revision: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedSubscription {
    id: String,
    space: SpaceId,
    /// A `SubscriptionSpec`, without its token.
    spec: Value,
    #[serde(default)]
    token: Option<String>,
    /// It has one, even if that was left out.
    needs_token: bool,
    /// What its feeds must be signed with.
    #[serde(default)]
    publisher_key: Option<String>,
    created_at: i64,
}

fn name(spec: &Value, id: &str) -> String {
    spec["name"].as_str().unwrap_or(id).to_owned()
}

fn read<T: serde::de::DeserializeOwned>(spec: &Value) -> Result<T, Text> {
    serde_json::from_value(spec.clone()).map_err(|e| text!("this version can't read it"; e))
}

/// The space here that something goes to.
fn space_here(ids: &HashMap<SpaceId, SpaceId>, space: SpaceId) -> Result<SpaceId, Text> {
    let here = ids.get(&space).copied();
    here.ok_or_else(|| text!("its space isn't here"))
}

impl SavedChannels {
    pub fn strip(&mut self, without: &mut Stripper) {
        self.key = None;
        for s in &mut self.subscriptions {
            s.token = None;
            without.json(&mut s.spec);
        }
    }
}

impl Core {
    /// Every space's channels and subscriptions, for a backup.
    pub(crate) async fn channels_to_save(&self) -> Result<SavedChannels, CoreError> {
        // Neither the key nor a revision changes meanwhile.
        let _feeds = self.auto().feeds.lock().await;
        let key_file = self.auto().key_file.clone();
        let key = tokio::task::spawn_blocking(move || std::fs::read(key_file))
            .await
            .expect("reading the channel key panicked")?;
        let (channels, subscriptions) = self
            .auto_db(|db| Ok((db.channels()?, db.subscriptions()?)))
            .await?;
        let json = |v: serde_json::Result<Value>| v.expect("a channel's settings serialize");
        Ok(SavedChannels {
            key: Some(B64.encode(key)),
            public_key: self.channel_public_key(),
            channels: channels
                .into_iter()
                .map(|c| SavedChannel {
                    id: c.id,
                    space: c.space,
                    spec: json(serde_json::to_value(c.spec)),
                    revision: c.revision,
                })
                .collect(),
            subscriptions: subscriptions
                .into_iter()
                .map(|s| SavedSubscription {
                    id: s.id,
                    space: s.space,
                    spec: json(serde_json::to_value(s.spec)),
                    needs_token: s.token.is_some(),
                    token: s.token,
                    publisher_key: s.publisher_key,
                    created_at: s.created_at,
                })
                .collect(),
        })
    }

    /// Add the channels that aren't here, from a backup made at `made_at`. `spaces` has the ids
    /// of its spaces here. `dry`: only count them.
    pub(crate) async fn add_saved_channels(
        &self,
        saved: &SavedChannels,
        spaces: &HashMap<SpaceId, SpaceId>,
        made_at: i64,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::Channels);
        let _feeds = self.auto().feeds.lock().await;
        let mut here: Vec<String> = self
            .auto_db(|db| Ok(db.channels()?.into_iter().map(|c| c.id).collect()))
            .await?;
        // Without channels, nobody knows the key that is here.
        if !dry
            && here.is_empty()
            && let Some(key) = &saved.key
            && let Err(e) = self.use_channel_key(key).await
        {
            out.problem(
                "Channels".into(),
                text!("their key can't be used: {why}", why = why(&e)),
            );
        }
        let same_key = self.channel_public_key() == saved.public_key;
        // It may have gone on after the backup, but not by more than one each minute.
        let later = u64::try_from((now_ms() - made_at).max(0) / 60_000).unwrap_or(0) + 1;
        for c in &saved.channels {
            out.total += 1;
            if here.contains(&c.id) {
                continue;
            }
            let added = async {
                if !valid_slug(&c.id) {
                    return Err(text!("apitorrent didn't write it"));
                }
                let (space, spec) = (space_here(spaces, c.space)?, read::<ChannelSpec>(&c.spec)?);
                Self::check_channel(&spec).map_err(|e| why(&e))?;
                if here.len() >= MAX_CHANNELS {
                    return Err(text!("at most {most} channels", most = MAX_CHANNELS));
                }
                if dry {
                    return Ok(());
                }
                let checked = self.check_selector(space, &spec).await;
                checked.map_err(|e| why(&e))?;
                let (id, revision) = (c.id.clone(), c.revision.saturating_add(later));
                self.auto_db(move |db| {
                    db.insert_channel(space, &id, &spec, now_ms())?;
                    // No hash is that of its entries, so the next feed moves it on.
                    db.set_channel_revision(&id, revision, &[], 0, now_ms())
                })
                .await
                .map_err(|e| why(&e))
            };
            match added.await {
                Ok(()) => {
                    here.push(c.id.clone());
                    out.added += 1;
                    if !same_key {
                        let why = text!(
                            "it is signed with another key here, so its subscribers have \
                                   to subscribe again"
                        );
                        out.problem(name(&c.spec, &c.id), why);
                    }
                }
                Err(why) => out.problem(name(&c.spec, &c.id), why),
            }
        }
        Ok(out)
    }

    async fn use_channel_key(&self, key: &str) -> Result<(), CoreError> {
        let invalid = |e: Text| CoreError::InvalidRequest(e);
        let der = B64.decode(key).map_err(|e| invalid(Text::raw(e)))?;
        let key = ChannelKey::from_pkcs8(&der).map_err(invalid)?;
        let file = self.auto().key_file.clone();
        tokio::task::spawn_blocking(move || write_private(&file, &der))
            .await
            .expect("writing the channel key panicked")?;
        *self.auto().key.write().expect("channel key lock poisoned") = key;
        Ok(())
    }

    /// Add the subscriptions that aren't here. They keep their ids, which rules name.
    pub(crate) async fn add_saved_subscriptions(
        &self,
        saved: &SavedChannels,
        spaces: &HashMap<SpaceId, SpaceId>,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::Subscriptions);
        let mut here: Vec<String> = self
            .auto_db(|db| Ok(db.subscriptions()?.into_iter().map(|s| s.id).collect()))
            .await?;
        for s in &saved.subscriptions {
            out.total += 1;
            if here.contains(&s.id) {
                continue;
            }
            let added = async {
                let known = s.id.len() == 16 && s.id.bytes().all(|b| b.is_ascii_hexdigit());
                if !known {
                    return Err(text!("apitorrent didn't write it"));
                }
                let mut spec = read::<SubscriptionSpec>(&s.spec)?;
                let space = space_here(spaces, s.space)?;
                if here.len() >= MAX_SUBSCRIPTIONS {
                    return Err(text!(
                        "at most {most} subscriptions",
                        most = MAX_SUBSCRIPTIONS
                    ));
                }
                if dry {
                    return Ok(false);
                }
                spec.token.clone_from(&s.token);
                spec.publisher_key.clone_from(&s.publisher_key);
                let settled = self.settle_subscription(&mut spec).await;
                settled.map_err(|e| why(&e))?;
                let without_token = s.needs_token && s.token.is_none();
                spec.enabled &= !without_token;
                let row = SubscriptionRow {
                    id: s.id.clone(),
                    space,
                    token: spec.token.take(),
                    publisher_key: spec.publisher_key.clone(),
                    spec,
                    // The next poll reads all of it: what it had offered isn't here.
                    revision: None,
                    entries: 0,
                    last_checked: None,
                    last_error: None,
                    created_at: s.created_at.min(now_ms()),
                };
                self.auto_db(move |db| db.save_subscription(&row))
                    .await
                    .map_err(|e| why(&e))?;
                Ok(without_token)
            };
            match added.await {
                Ok(without_token) => {
                    here.push(s.id.clone());
                    out.added += 1;
                    if without_token {
                        let why = text!(
                            "it is off, because its API token isn't in the backup. Enter \
                                   the token, and turn it on"
                        );
                        out.problem(name(&s.spec, &s.id), why);
                    }
                }
                Err(why) => out.problem(name(&s.spec, &s.id), why),
            }
        }
        if !dry && out.added > 0 {
            self.auto().poll_wake.notify_one();
        }
        Ok(out)
    }
}
