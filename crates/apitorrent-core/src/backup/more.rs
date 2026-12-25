//! What a backup brings back beside torrents, spaces, settings, rules, users, and plugins.
//!
//! There is one function for each kind of thing. With [`Cx::dry`] it changes nothing and says
//! what it would add, so a preview can't say anything else than what happens. All of them add:
//! what is here stays as it is. A backup may come from anywhere, so what it says is checked as if
//! someone had just asked for it.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use apitorrent_fetch::{Checksum, Saved};
use apitorrent_metainfo::{Torrent, sanitize};
use apitorrent_types::backup::{RestoreKind, RestoreMore, RestoreSkip};
use apitorrent_types::cross_seed::CrossSeedMatch;
use apitorrent_types::downloads::DownloadKind;
use apitorrent_types::filters::{MAX_SAVED, SaveFilterRequest};
use apitorrent_types::spaces::SpaceId;

use super::parts::{BackupUsers, IdsHere};
use super::plan::{Target, here_string};
use super::restore::{Map, Staged};
use super::{blocking, secrets, why};
use crate::db::backup::SavedCrossSeeds;
use crate::db::cross_seed::MatchRow;
use crate::db::downloads::DownloadRow;
use crate::db::{Database, ReuseRow};
use crate::downloads::part_name;
use crate::{Core, CoreError, Key, import, media, now_ms, saved_filters, tags};

/// How many things of one kind a backup has, and what became of them.
#[derive(Debug)]
pub(crate) struct Tally {
    pub kind: RestoreKind,
    pub total: u32,
    /// Those that were added, or would be.
    pub added: u32,
    /// Those that weren't, or that need something done.
    pub problems: Vec<RestoreSkip>,
}

impl Tally {
    pub fn new(kind: RestoreKind) -> Self {
        Self {
            kind,
            total: 0,
            added: 0,
            problems: Vec::new(),
        }
    }

    pub fn problem(&mut self, name: String, reason: Text) {
        self.problems.push(RestoreSkip { name, reason });
    }

    pub fn shown(&self) -> RestoreMore {
        RestoreMore::new(self.kind, self.total, self.added)
    }
}

impl From<RestoreMore> for Tally {
    fn from(m: RestoreMore) -> Self {
        Self {
            total: m.total,
            added: m.to_add,
            ..Self::new(m.kind)
        }
    }
}

/// What is restored, and what is here.
pub(super) struct Cx {
    pub staged: Arc<Staged>,
    pub map: Map,
    /// In a preview, a space or a user that isn't here yet has a stand-in.
    pub ids: IdsHere,
    /// Where each space of the backup goes, by its id there.
    pub targets: HashMap<SpaceId, Target>,
    /// The torrents that are here, or will be.
    pub torrents: HashSet<Key>,
    /// The settings are restored too.
    pub settings: bool,
    pub dry: bool,
}

impl Cx {
    /// Read from the backup's database.
    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Database) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, CoreError> {
        let staged = self.staged.clone();
        let read = blocking(move || f(&staged.db.lock().expect("backup lock poisoned")));
        Ok(read.await?)
    }

    fn key(&self, key: &Key) -> Option<Key> {
        let space = *self.ids.spaces.get(&key.space)?;
        let key = Key::new(space, key.id.as_str());
        self.torrents.contains(&key).then_some(key)
    }
}

fn count<T>(all: &HashSet<T>) -> u32 {
    u32::try_from(all.len()).unwrap_or(u32::MAX)
}

/// A download from a backup, ready to be added, and what someone has to know about it.
/// `Err` says why it can't be.
fn download_here(
    mut d: DownloadRow,
    has_post: bool,
    target: &Target,
    map: &Map,
) -> Result<(DownloadRow, Option<Text>), Text> {
    let written_by_us =
        (8..=64).contains(&d.id.len()) && d.id.bytes().all(|b| b.is_ascii_alphanumeric());
    let plain = |f: &String| {
        let f = Path::new(f);
        f.components().all(|c| matches!(c, Component::Normal(_)))
    };
    if !written_by_us || !d.files.iter().all(plain) {
        return Err(text!("apitorrent didn't write it"));
    }
    d.space = target.space;
    d.name = sanitize::component(d.name.as_bytes());
    d.tags = tags::checked(&d.tags).map_err(|e| why(&e))?;
    if let Some(login) = &d.login {
        let usable = login.header();
        usable.map_err(|e| text!("its credentials can't be used"; e))?;
    }
    if let Some(c) = &d.checksum {
        let known = c.parse::<Checksum>();
        known.map_err(|e| text!("its checksum can't be used"; e))?;
    }
    let link = d.kind == DownloadKind::Link;
    if link && url::Url::parse(&d.url).is_err() {
        return Err(text!("its link can't be used"));
    }
    let folder = target.place(&d.save_path, map)?;
    d.save_path = folder.to_string_lossy().into_owned();
    let file = target.place(&d.file, map);
    if d.completed_at.is_some() {
        let file = file?;
        // Removing it with its files deletes this.
        if file.parent() != Some(&folder) {
            return Err(text!("apitorrent didn't write it"));
        }
        d.file = file.to_string_lossy().into_owned();
        return Ok((d, None));
    }
    if !link && !has_post {
        return Err(text!("its NZB file isn't in the backup"));
    }
    // Removing it deletes this file, so it is one of ours, or a new one.
    let part = part_name(&d.name, &d.id);
    let file = file
        .ok()
        .filter(|f| f.file_name().is_some_and(|n| n == &*part));
    let there = file.as_ref().is_some_and(|f| {
        std::fs::symlink_metadata(f).is_ok_and(|m| {
            if link {
                m.is_file() && m.len() >= d.saved.written
            } else {
                m.is_dir()
            }
        })
    });
    let file = file.unwrap_or_else(|| folder.join(part));
    d.file = file.to_string_lossy().into_owned();
    let mut problem = None;
    if !there && d.saved.written > 0 {
        let done = folder.join(&d.name);
        let whole = |m: std::fs::Metadata| m.is_file() && Some(m.len()) == d.saved.total;
        if link && std::fs::symlink_metadata(&done).is_ok_and(whole) {
            // It went on after the backup.
            d.file = done.to_string_lossy().into_owned();
            d.completed_at = Some(now_ms());
            (d.login, d.forced, d.problem) = (None, false, None);
            return Ok((d, None));
        }
        d.saved = Saved {
            total: d.saved.total,
            ..Saved::default()
        };
        d.paused = true;
        problem = Some(text!(
            "it is paused: what was downloaded isn't there any more, so it would start from the \
                 beginning"
        ));
    }
    if secrets::left_out(d.url.as_bytes()) {
        d.paused = true;
        problem = Some(text!(
            "it is paused: the key in its link isn't in the backup, so add it again with the \
                 full link"
        ));
    }
    Ok((d, problem))
}

fn is_i2p_key(keys: &str) -> bool {
    keys.parse::<apitorrent_i2p::sam::Keys>().is_ok()
}

/// Whether what is stored can be read.
type Valid = fn(&str) -> bool;

impl Core {
    /// Files from links and from Usenet. `first` says where each space's queue goes on.
    pub(super) async fn more_downloads(
        &self,
        cx: &Cx,
        first: &HashMap<SpaceId, u32>,
        paused: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::Downloads);
        let mut here: HashSet<String> = self.downloads(None).into_iter().map(|d| d.id).collect();
        let mut rows = cx.read(Database::downloads).await?;
        rows.sort_by_key(|d| (d.queue_position, d.added_at));
        for row in rows {
            out.total += 1;
            if !here.insert(row.id.clone()) {
                continue;
            }
            let (id, name) = (row.id.clone(), row.name.clone());
            let Some(target) = cx.targets.get(&row.space).cloned() else {
                out.problem(name, text!("its space isn't here"));
                continue;
            };
            let post = if row.kind == DownloadKind::Usenet && row.completed_at.is_none() {
                cx.read(move |db| db.download_post(&id)).await?
            } else {
                None
            };
            let (map, has_post) = (cx.map.clone(), post.is_some());
            let row = blocking(move || download_here(row, has_post, &target, &map)).await;
            let (mut row, problem) = match row {
                Ok(ready) => ready,
                Err(why) => {
                    out.problem(name, why);
                    continue;
                }
            };
            out.added += 1;
            if let Some(why) = problem {
                out.problem(name, why);
            }
            if cx.dry {
                continue;
            }
            let after = first.get(&row.space).copied().unwrap_or(0);
            row.queue_position = row.queue_position.saturating_add(after);
            row.paused |= paused && row.completed_at.is_none();
            row.forced &= !row.paused;
            self.add_saved_download(row, post).await?;
        }
        if !cx.dry && out.added > 0 {
            self.saved_downloads_added().await;
        }
        Ok(out)
    }

    /// Usenet servers, credentials, media servers, channels, and subscriptions.
    pub(super) async fn more_services(&self, cx: &Cx) -> Result<Vec<Tally>, CoreError> {
        let about = &cx.staged.manifest;
        let news = cx.read(Database::news_servers).await?;
        let mut out = vec![
            self.add_saved_news_servers(news, about.secrets, cx.dry)
                .await?,
            self.more_logins(cx).await?,
        ];
        let media = cx.read(|db| db.meta(media::servers::SERVERS_KEY)).await?;
        if let Some(stored) = media {
            out.push(self.add_saved_media_servers(&stored, cx.dry).await?);
        }
        let (saved, spaces) = (&cx.staged.parts.channels, &cx.ids.spaces);
        out.push(
            self.add_saved_channels(saved, spaces, about.created_at, cx.dry)
                .await?,
        );
        out.push(self.add_saved_subscriptions(saved, spaces, cx.dry).await?);
        Ok(out)
    }

    async fn more_logins(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::ServerLogins);
        for (&from, &to) in &cx.ids.spaces {
            let saved = cx.read(move |db| db.logins(from)).await?;
            let here = self.db(move |db| db.logins(to)).await?;
            for (server, login, at) in saved {
                out.total += 1;
                if here.iter().any(|(s, ..)| *s == server) {
                    continue;
                }
                if let Err(e) = login.header() {
                    out.problem(server.to_string(), Text::from(e));
                    continue;
                }
                out.added += 1;
                if !cx.dry {
                    let at = at.min(now_ms());
                    self.db(move |db| db.put_login(to, &server, &login, at))
                        .await?;
                }
            }
        }
        Ok(out)
    }

    /// How others know this server, where nobody does yet. Before the settings: turning
    /// something on would make new ones.
    pub(super) async fn more_identities(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::Identities);
        let known: [(&str, &str, Valid); 3] = [
            (media::IDENTITY_KEY, "Media sharing", media::is_identity),
            (crate::i2p::ALONE_KEY, "I2P address", is_i2p_key),
            (crate::i2p::MIXED_KEY, "I2P address", is_i2p_key),
        ];
        let mut saved = Vec::new();
        for (key, name, valid) in known {
            let value = self.saved_meta(cx, key).await?;
            let Some(value) = value else { continue };
            out.total += 1;
            if valid(&value) {
                saved.push((key, value));
            } else {
                out.problem(name.to_owned(), text!("its key can't be read"));
            }
        }
        let dry = cx.dry;
        out.added = self
            .db(move |db| {
                let mut added = 0;
                for (key, value) in saved {
                    if db.meta(key)?.is_none() {
                        added += 1;
                        if !dry {
                            db.set_meta(key, &value)?;
                        }
                    }
                }
                Ok(added)
            })
            .await?;
        Ok(out)
    }

    async fn saved_meta(&self, cx: &Cx, key: &'static str) -> Result<Option<String>, CoreError> {
        cx.read(move |db| db.meta(key)).await
    }

    /// The switch for alternative speeds, as the backup's settings go with it.
    pub(super) async fn more_speeds(&self, cx: &Cx) -> Result<(), CoreError> {
        match self.saved_meta(cx, crate::speeds::SWITCH_KEY).await? {
            Some(switch) => self.restore_switch(&switch).await,
            None => Ok(()),
        }
    }

    /// Which files in watch folders were added, so they aren't again. Before the settings, which
    /// start watching.
    pub(super) async fn more_watched_files(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::WatchedFiles);
        let now = self.settings();
        let then = cx
            .settings
            .then(|| cx.staged.settings_here(&cx.map, &now, &cx.ids.spaces))
            .flatten();
        let watched: HashSet<String> = then
            .unwrap_or(now)
            .watch_folders
            .into_iter()
            .map(|w| w.path)
            .collect();
        let files = cx.read(Database::all_watched_files).await?;
        out.total = u32::try_from(files.len()).unwrap_or(u32::MAX);
        let (map, dry) = (cx.map.clone(), cx.dry);
        out.added = self
            .db(move |db| {
                let mut here: HashMap<String, HashSet<String>> = HashMap::new();
                let mut added = 0;
                for (folder, name, stamp) in files {
                    let folder = here_string(&folder, &map);
                    if !watched.contains(&folder) {
                        continue;
                    }
                    let known = match here.entry(folder.clone()) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            let files = db.watched_files(&folder)?;
                            e.insert(files.into_iter().map(|(name, _)| name).collect())
                        }
                    };
                    if known.insert(name.clone()) {
                        added += 1;
                        if !dry {
                            db.remember_watched_file(&folder, &name, stamp)?;
                        }
                    }
                }
                Ok(added)
            })
            .await?;
        Ok(out)
    }

    /// Saved filters, library folders, totals, cross-seeds, and which files were reused.
    pub(super) async fn more_extras(&self, cx: &Cx) -> Result<Vec<Tally>, CoreError> {
        Ok(vec![
            self.more_filters(cx).await?,
            self.more_library_folders(cx).await?,
            self.more_totals(cx).await?,
            self.more_cross_seeds(cx).await?,
            self.more_reuse(cx).await?,
        ])
    }

    async fn more_filters(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::SavedFilters);
        let mut here: HashMap<(SpaceId, String), HashSet<String>> = HashMap::new();
        for (space, user, saved) in cx.read(Database::all_saved_filters).await? {
            out.total += 1;
            let (Some(&space), Some(user)) = (cx.ids.spaces.get(&space), cx.ids.users.get(&user))
            else {
                continue;
            };
            let req = SaveFilterRequest {
                name: saved.name,
                filters: saved.filters,
            };
            let name = match saved_filters::checked_name(&req) {
                Ok(name) => name,
                Err(e) => {
                    out.problem(req.name, why(&e));
                    continue;
                }
            };
            let whose = (space, user.clone());
            if !here.contains_key(&whose) {
                let names = self.saved_filters(space, user).await?;
                here.insert(whose.clone(), names.into_iter().map(|f| f.name).collect());
            }
            let names = here.get_mut(&whose).expect("just added");
            if names.len() >= MAX_SAVED {
                out.problem(
                    name,
                    text!("at most {most} saved filters", most = MAX_SAVED),
                );
                continue;
            }
            if !names.insert(name) {
                continue;
            }
            out.added += 1;
            if !cx.dry {
                self.save_filter(space, user, req).await?;
            }
        }
        Ok(out)
    }

    async fn more_library_folders(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::LibraryFolders);
        let here = self.db(|db| db.library_folders()).await?;
        let mut here: HashSet<PathBuf> = here.into_iter().map(|f| f.path.into()).collect();
        for folder in cx.read(Database::library_folders).await? {
            out.total += 1;
            let path = here_string(&folder.path, &cx.map);
            if !here.insert(PathBuf::from(&path)) {
                continue;
            }
            let at = PathBuf::from(&path);
            if !blocking(move || at.is_absolute() && at.is_dir()).await {
                out.problem(path, text!("there is no such folder on this server"));
                continue;
            }
            if !cx.dry
                && let Err(e) = self.add_library_folder(&path).await
            {
                out.problem(path, why(&e));
                continue;
            }
            out.added += 1;
        }
        Ok(out)
    }

    async fn more_totals(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let space = |id: SpaceId| match id {
            crate::transfer::SERVER => Some(id),
            _ => cx.ids.spaces.get(&id).copied(),
        };
        let totals = cx.read(Database::transfer_totals).await?;
        let totals = totals
            .into_iter()
            .filter_map(|(id, t)| Some((space(id)?, t)))
            .collect();
        let mut history = Vec::new();
        if !cx.dry {
            history = cx.read(Database::all_transfers).await?;
            history.retain_mut(|h| space(h.space).inspect(|id| h.space = *id).is_some());
            let saved = self
                .saved_meta(cx, crate::library_index::TOTALS_KEY)
                .await?;
            if let Some(saved) = saved {
                self.restore_dedupe_totals(saved).await?;
            }
        }
        let made_at = cx.staged.manifest.created_at;
        self.add_saved_transfer(totals, history, made_at, cx.dry)
            .await
    }

    /// What was found for torrents that have nothing here yet.
    async fn more_cross_seeds(&self, cx: &Cx) -> Result<Tally, CoreError> {
        fn torrents(db: &Database) -> rusqlite::Result<HashSet<Key>> {
            let searched = db.cross_seed_searches()?.into_iter().map(|(key, ..)| key);
            let found = db.cross_seed_matches(None)?.into_iter().map(|m| m.key);
            Ok(searched.chain(found).collect())
        }
        let mut out = Tally::new(RestoreKind::CrossSeeds);
        let here = self.db(|db| torrents(db)).await?;
        let saved = cx.read(torrents).await?;
        out.total = count(&saved);
        let ids: HashMap<Key, Key> = saved
            .into_iter()
            .filter_map(|k| Some((k.clone(), cx.key(&k)?)))
            .filter(|(_, k)| !here.contains(k))
            .collect();
        out.added = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        if cx.dry || ids.is_empty() {
            return Ok(out);
        }
        let saved = cx
            .read(move |db| {
                let known = |rows: Vec<(Key, String, i64)>| -> Vec<(Key, String, i64)> {
                    let now = now_ms();
                    let rows = rows.into_iter();
                    rows.filter_map(|(key, what, at)| {
                        Some((ids.get(&key)?.clone(), what, at.min(now)))
                    })
                    .collect()
                };
                let mut matches = Vec::new();
                for m in db.cross_seed_matches(None)? {
                    let Some(key) = ids.get(&m.key) else { continue };
                    let Some((_, file)) = db.cross_seed_match(&m.key, &m.id)? else {
                        continue;
                    };
                    if is_match(&m, &file) {
                        let key = key.clone();
                        matches.push((MatchRow { key, ..m }, file));
                    }
                }
                Ok(SavedCrossSeeds {
                    searches: known(db.cross_seed_searches()?),
                    compared: known(db.all_cross_seed_compared()?),
                    matches,
                })
            })
            .await?;
        self.db(move |db| db.add_cross_seeds(&saved)).await?;
        self.restore_cross_seeds().await?;
        Ok(out)
    }

    /// Which files of torrents came from others, for torrents that nothing is known of.
    async fn more_reuse(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::FileReuse);
        let here = self.db(|db| db.reuse()).await?;
        let here: HashSet<String> = here.into_iter().map(|r| r.torrent).collect();
        let saved = cx.read(Database::reuse).await?;
        out.total = count(&saved.iter().map(|r| &r.torrent).collect());
        let ids: HashSet<&str> = cx.torrents.iter().map(|k| k.id.as_str()).collect();
        let rows: Vec<ReuseRow> = saved
            .iter()
            .filter(|r| ids.contains(r.torrent.as_str()) && !here.contains(&r.torrent))
            .map(|r| ReuseRow {
                // A torrent's id, or a file's path.
                source: import::remap(&r.source, &cx.map),
                ..r.clone()
            })
            .collect();
        out.added = count(&rows.iter().map(|r| &r.torrent).collect());
        if !cx.dry && !rows.is_empty() {
            let kept = rows.clone();
            self.db(move |db| db.add_reuse(&kept)).await?;
            self.inner.reuse.load(rows);
        }
        Ok(out)
    }

    /// Sessions, API tokens, paired devices, invitations, and links.
    pub(super) async fn more_access(
        &self,
        cx: &Cx,
        users: Arc<dyn BackupUsers>,
    ) -> Result<Vec<Tally>, CoreError> {
        let (staged, ids, dry) = (cx.staged.clone(), cx.ids.clone(), cx.dry);
        if staged.parts.access.is_null() {
            return Ok(Vec::new());
        }
        let added = blocking(move || users.add_access(&staged.parts.access, &ids, dry)).await;
        let added = added.map_err(CoreError::InvalidRequest)?;
        Ok(added.into_iter().map(Tally::from).collect())
    }

    pub(super) async fn more_sign_in_log(
        &self,
        cx: &Cx,
        users: Arc<dyn BackupUsers>,
    ) -> Result<Vec<Tally>, CoreError> {
        let (staged, ids, dry) = (cx.staged.clone(), cx.ids.clone(), cx.dry);
        if staged.parts.sign_in_log.is_null() {
            return Ok(Vec::new());
        }
        let added = blocking(move || users.add_log(&staged.parts.sign_in_log, &ids, dry)).await;
        Ok(vec![added.map_err(CoreError::InvalidRequest)?.into()])
    }

    pub(super) async fn more_trash(&self, cx: &Cx) -> Result<Tally, CoreError> {
        let saved = cx
            .read(|db| {
                let mut out = Vec::new();
                for row in db.trash(true)? {
                    if let Some((_, files)) = db.trash_files(row.id)? {
                        out.push((row, files));
                    }
                }
                Ok(out)
            })
            .await?;
        let place = |p: &Path| PathBuf::from(here_string(&p.to_string_lossy(), &cx.map));
        let saved = saved
            .into_iter()
            .map(|(mut row, mut files)| {
                row.space = row.space.and_then(|s| cx.ids.spaces.get(&s).copied());
                row.source = here_string(&row.source, &cx.map);
                for f in &mut files {
                    (f.at, f.from) = (place(&f.at), place(&f.from));
                }
                (row, files)
            })
            .collect();
        self.add_saved_trash(saved, cx.dry).await
    }
}

/// Whether a match in a backup is one. Its page is a link that people follow.
fn is_match(m: &MatchRow, file: &[u8]) -> bool {
    let web = |url: &str| url.starts_with("https://") || url.starts_with("http://");
    serde_json::from_str::<CrossSeedMatch>(&m.record)
        .is_ok_and(|m| m.details.as_deref().is_none_or(web))
        && Torrent::from_bytes(file).is_ok()
}
