//! Spaces: named partitions of the instance, each with its own storage, limits, labels,
//! automation and members (members live in `auth.db`; see `apitorrent-auth`).
//!
//! A space's torrents are keyed by `(space, torrent id)` (see [`crate::Key`]). The same
//! torrent in two spaces is one swarm in the engine with one entry per space; see
//! `Core::spawn_entry` and `Core::place_secondaries`.

use apitorrent_text::{Text, text};
use std::path::{Component, Path, PathBuf};

use apitorrent_engine::limits::GroupLimits;
use apitorrent_types::QueueSettings;
use apitorrent_types::spaces::{
    CreateSpaceRequest, DEFAULT_SPACE, PatchSpaceRequest, SPACE_COLORS, Space, SpaceId,
    SpaceMatchKind, SpaceMatchReason, SpaceMatchRules, SpaceSettings, SpaceSuggestion,
    UpdateSpaceRequest, valid_slug,
};

use crate::{Core, CoreError};

/// A space's rates and connections, as engine limits.
pub fn engine_limits(s: &SpaceSettings) -> GroupLimits {
    GroupLimits {
        download_rate: s.download_rate,
        upload_rate: s.upload_rate,
        max_connections: s.max_connections as usize,
    }
}

/// The queue limits a space's torrents are planned with first (the instance's apply
/// across all spaces after that).
pub fn queue_settings(s: &SpaceSettings, instance: &QueueSettings) -> QueueSettings {
    QueueSettings {
        max_active: s.max_active,
        max_active_downloads: s.max_active_downloads,
        max_active_seeds: s.max_active_seeds,
        ..*instance
    }
}

pub fn queue_limited(s: &SpaceSettings) -> bool {
    s.max_active > 0 || s.max_active_downloads > 0 || s.max_active_seeds > 0
}

/// A path without `..` or `.` parts, so a prefix check means what it says.
pub(crate) fn plain(path: &Path) -> bool {
    path.components()
        .all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
}

/// Normalize and validate an optional custom space icon/letter (1–2 visible characters or
/// an emoji; empty resets to `None`).
pub fn normalize_space_icon(raw: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if s.chars().any(char::is_control) {
        return Err(CoreError::InvalidRequest(text!(
            "a space's icon cannot contain control characters"
        )));
    }
    let scalar_count = s.chars().count();
    let visible_count = s
        .chars()
        .filter(|&c| !matches!(c, '\u{FE0E}' | '\u{FE0F}'))
        .count();
    if scalar_count > 8 || s.len() > 32 || (!s.contains('\u{200D}') && visible_count > 2) {
        return Err(CoreError::InvalidRequest(text!(
            "a space's icon must be 1 or 2 characters"
        )));
    }
    Ok(Some(s.to_owned()))
}

/// Normalize and validate an optional badge color name (empty resets to `None`).
pub fn normalize_space_color(raw: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Ok(None);
    }
    if !SPACE_COLORS.contains(&s.as_str()) {
        return Err(CoreError::InvalidRequest(text!(
            "unknown space color \"{color}\" (expected one of: {colors})",
            color = raw.trim(),
            colors = SPACE_COLORS.join(", ")
        )));
    }
    Ok(Some(s))
}

pub(crate) fn validate(s: &SpaceSettings) -> Result<(), CoreError> {
    let absolute = |p: &str, what: Text| {
        let path = Path::new(p);
        if path.is_absolute() && plain(path) {
            Ok(())
        } else {
            Err(CoreError::InvalidRequest(text!(
                "{what}: \"{path}\" isn't an absolute path without `..`",
                what,
                path = p
            )))
        }
    };
    for r in &s.storage_roots {
        absolute(r, text!("Storage root"))?;
    }
    if let Some(d) = &s.download_dir {
        absolute(d, text!("Download folder"))?;
        if !within_roots(&s.storage_roots, Path::new(d)) {
            return Err(CoreError::InvalidRequest(text!(
                "the download folder must be inside one of the space's storage roots"
            )));
        }
    }
    if let Some(m) = &s.move_completed {
        crate::files::validate_move(m).map_err(CoreError::InvalidRequest)?;
        for to in std::iter::once(&m.to).chain(m.rules.iter().map(|r| &r.to)) {
            let to = to.trim();
            if to.is_empty() {
                continue;
            }
            absolute(to, text!("Folder for completed files"))?;
            if crate::trash::inside(Path::new(to)) {
                return Err(CoreError::InvalidRequest(text!(
                    "a torrent can't be saved in the trash"
                )));
            }
            if !within_roots(&s.storage_roots, Path::new(to)) {
                return Err(CoreError::InvalidRequest(text!(
                    "the folder for completed files must be inside one of the space's \
                     storage roots"
                )));
            }
        }
    }
    if let Some(own) = s.networks.as_ref().and_then(|n| n.own.as_ref()) {
        crate::settings::validate_networks(own).map_err(CoreError::InvalidRequest)?;
    }
    let mut labels = std::collections::HashSet::new();
    for r in &s.folder_rules {
        if r.label.trim().is_empty() || r.folder.trim().is_empty() {
            return Err(CoreError::InvalidRequest(text!(
                "a folder rule needs a label and a folder"
            )));
        }
        if !labels.insert(r.label.as_str()) {
            return Err(CoreError::InvalidRequest(text!(
                "label \"{label}\" has two folder rules",
                label = r.label
            )));
        }
        if !plain(Path::new(&r.folder)) {
            return Err(CoreError::InvalidRequest(text!(
                "folder \"{folder}\" must not contain `..`",
                folder = r.folder
            )));
        }
    }
    Ok(())
}

/// Normalize a tracker rule: accepts a bare domain/host (`example.org`, `*.example.org`)
/// or a full announce URL (`https://tracker.example.org:443/announce?passkey=…`), stripping
/// any scheme, path, query and port.
fn normalize_tracker_rule(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let host = if s.contains("://") {
        crate::client_import::tracker_host(s)?
    } else {
        let stripped = s.trim_start_matches("*.").trim_start_matches('.');
        let before_slash = stripped.split('/').next().unwrap_or(stripped);
        let host = before_slash
            .split_once(':')
            .map_or(before_slash, |(h, _)| h);
        host.trim().trim_end_matches('.').to_ascii_lowercase()
    };
    (!host.is_empty()).then_some(host)
}

/// Normalize a file extension rule (`*.MKV`, `.mkv`, `mkv` -> `mkv`).
fn normalize_file_type(raw: &str) -> Option<String> {
    let s = raw
        .trim()
        .trim_start_matches('*')
        .trim_start_matches('.')
        .trim()
        .to_ascii_lowercase();
    (!s.is_empty()).then_some(s)
}

/// Clean up a space's auto-match rules: strip URLs/passkeys to hostnames, normalize
/// extensions, drop empty entries and deduplicate while preserving order.
pub fn normalize_match_rules(rules: &SpaceMatchRules) -> SpaceMatchRules {
    let mut trackers = Vec::new();
    for t in &rules.trackers {
        if let Some(h) = normalize_tracker_rule(t)
            && !trackers.contains(&h)
        {
            trackers.push(h);
        }
    }
    let mut keywords = Vec::new();
    let mut kw_seen = std::collections::HashSet::new();
    for k in &rules.keywords {
        let trimmed = k.trim();
        if !trimmed.is_empty() && kw_seen.insert(trimmed.to_lowercase()) {
            keywords.push(trimmed.to_owned());
        }
    }
    let mut file_types = Vec::new();
    for ft in &rules.file_types {
        if let Some(ext) = normalize_file_type(ft)
            && !file_types.contains(&ext)
        {
            file_types.push(ext);
        }
    }
    let default_label = rules
        .default_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    SpaceMatchRules {
        trackers,
        keywords,
        file_types,
        default_label,
    }
}

fn tracker_matches(host: &str, rule: &str) -> bool {
    host == rule
        || host
            .strip_suffix(rule)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn file_extension(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (_, ext) = name.rsplit_once('.')?;
    let ext = ext.trim();
    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// Score one space's auto-match rules against a torrent's metadata.
/// Returns `None` when none of the space's rules match.
pub fn score_space(
    space: &Space,
    name: &str,
    trackers: &[String],
    files: &[(String, u64)],
) -> Option<SpaceSuggestion> {
    let rules = &space.settings.match_rules;
    let mut score: u32 = 0;
    let mut reasons = Vec::new();

    // Trackers are the most specific signal.
    let mut tracker_hits = 0u32;
    for rule in &rules.trackers {
        let Some(norm) = normalize_tracker_rule(rule) else {
            continue;
        };
        if trackers.iter().any(|h| tracker_matches(h, &norm)) {
            score += if tracker_hits == 0 { 100 } else { 20 };
            tracker_hits += 1;
            reasons.push(SpaceMatchReason {
                kind: SpaceMatchKind::Tracker,
                rule: norm,
            });
        }
    }

    // Keywords match torrent name or any file path (case-insensitive).
    let name_lower = name.to_lowercase();
    let file_lowers: Vec<String> = files.iter().map(|(p, _)| p.to_lowercase()).collect();
    for kw in &rules.keywords {
        let trimmed = kw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let needle = trimmed.to_lowercase();
        if name_lower.contains(&needle) || file_lowers.iter().any(|p| p.contains(&needle)) {
            score += 50;
            reasons.push(SpaceMatchReason {
                kind: SpaceMatchKind::Keyword,
                rule: trimmed.to_owned(),
            });
        }
    }

    // File types match file extensions, with a bonus when matching files hold most of the bytes.
    if !rules.file_types.is_empty() && !files.is_empty() {
        let total_bytes: u64 = files.iter().map(|(_, len)| *len).sum();
        let mut matched_bytes: u64 = 0;
        let mut ext_matched = false;
        for ft in &rules.file_types {
            let Some(ext) = normalize_file_type(ft) else {
                continue;
            };
            let mut bytes_for_ext: u64 = 0;
            let mut hit = false;
            for (path, len) in files {
                if file_extension(path).as_deref() == Some(ext.as_str()) {
                    hit = true;
                    bytes_for_ext = bytes_for_ext.saturating_add(*len);
                }
            }
            if hit {
                score += 25;
                ext_matched = true;
                matched_bytes = matched_bytes.saturating_add(bytes_for_ext);
                reasons.push(SpaceMatchReason {
                    kind: SpaceMatchKind::FileType,
                    rule: ext,
                });
            }
        }
        if ext_matched && total_bytes > 0 && matched_bytes.saturating_mul(2) >= total_bytes {
            score += 15;
        }
    }

    if reasons.is_empty() {
        return None;
    }
    Some(SpaceSuggestion {
        space_id: space.id,
        slug: space.slug.clone(),
        name: space.name.clone(),
        score,
        reasons,
        default_label: rules.default_label.clone(),
    })
}

/// Pick the best matching space from `spaces` for an incoming torrent, if any space matches.
pub fn suggest_space(
    spaces: &[Space],
    name: &str,
    trackers: &[String],
    files: &[(String, u64)],
) -> Option<SpaceSuggestion> {
    spaces
        .iter()
        .filter_map(|s| score_space(s, name, trackers, files))
        .max_by(|a, b| {
            a.score
                .cmp(&b.score)
                .then_with(|| a.reasons.len().cmp(&b.reasons.len()))
                .then_with(|| (a.space_id != DEFAULT_SPACE).cmp(&(b.space_id != DEFAULT_SPACE)))
                .then_with(|| b.space_id.cmp(&a.space_id))
        })
}

/// Whether `path` is inside one of `roots` (any path, when there are none).
fn within_roots(roots: &[String], path: &Path) -> bool {
    roots.is_empty() || roots.iter().any(|r| path.starts_with(r))
}

impl Core {
    /// Every space, by id.
    pub fn spaces(&self) -> Vec<Space> {
        self.inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .values()
            .cloned()
            .collect()
    }

    pub fn space(&self, id: SpaceId) -> Result<Space, CoreError> {
        self.inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .get(&id)
            .cloned()
            .ok_or(CoreError::NotFound)
    }

    pub fn space_by_slug(&self, slug: &str) -> Option<Space> {
        self.inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .values()
            .find(|s| s.slug == slug)
            .cloned()
    }

    pub async fn create_space(&self, mut req: CreateSpaceRequest) -> Result<Space, CoreError> {
        let slug = req.slug.trim().to_owned();
        if !valid_slug(&slug) {
            return Err(CoreError::InvalidRequest(text!(
                "a space's slug is 1 to 40 lowercase letters, digits and dashes"
            )));
        }
        let name = req.name.trim().to_owned();
        if name.is_empty() {
            return Err(CoreError::InvalidRequest(text!("a space needs a name")));
        }
        req.settings.match_rules = normalize_match_rules(&req.settings.match_rules);
        req.settings.networks.get_or_insert_default();
        req.settings.icon = normalize_space_icon(req.settings.icon.as_deref())?;
        req.settings.color = normalize_space_color(req.settings.color.as_deref())?;
        validate(&req.settings)?;
        if self.space_by_slug(&slug).is_some() {
            return Err(CoreError::Duplicate);
        }
        let (s, n, d, settings) = (
            slug.clone(),
            name.clone(),
            req.description.clone(),
            req.settings.clone(),
        );
        let id = self
            .db(move |db| db.insert_space(&s, &n, &d, &settings, crate::now_ms()))
            .await?;
        let space = Space {
            id,
            slug,
            name,
            description: req.description,
            settings: req.settings,
        };
        self.inner
            .spaces
            .write()
            .expect("spaces lock poisoned")
            .insert(id, space.clone());
        self.apply_networks().await?;
        self.apply_space_limits();
        tracing::info!(space = %space.slug, "space created");
        Ok(space)
    }

    pub async fn update_space(
        &self,
        id: SpaceId,
        mut req: UpdateSpaceRequest,
    ) -> Result<Space, CoreError> {
        let mut space = self.space(id)?;
        let name = req.name.trim().to_owned();
        if name.is_empty() {
            return Err(CoreError::InvalidRequest(text!("a space needs a name")));
        }
        req.settings.match_rules = normalize_match_rules(&req.settings.match_rules);
        if req.settings.networks.is_none() {
            req.settings.networks = space.settings.networks.take();
        }
        req.settings.icon = normalize_space_icon(req.settings.icon.as_deref())?;
        req.settings.color = normalize_space_color(req.settings.color.as_deref())?;
        validate(&req.settings)?;
        let (n, d, settings) = (name.clone(), req.description.clone(), req.settings.clone());
        self.db(move |db| db.update_space(id, &n, &d, &settings))
            .await?;
        let moves_changed = space.settings.move_completed != req.settings.move_completed;
        space.name = name;
        space.description = req.description;
        space.settings = req.settings;
        self.inner
            .spaces
            .write()
            .expect("spaces lock poisoned")
            .insert(id, space.clone());
        // First, so nothing the rest starts goes out the old way.
        self.apply_networks().await?;
        self.apply_space_limits();
        self.apply_queue().await;
        self.refresh();
        if moves_changed {
            self.files_settings_changed(None);
        }
        Ok(space)
    }

    /// Update a space's display fields (name, description, badge icon, badge color) without
    /// touching its storage, limits or match rules. Safe for space admins as well as server
    /// admins.
    pub async fn patch_space(
        &self,
        id: SpaceId,
        req: PatchSpaceRequest,
    ) -> Result<Space, CoreError> {
        let mut space = self.space(id)?;
        if let Some(name) = req.name {
            let trimmed = name.trim().to_owned();
            if trimmed.is_empty() {
                return Err(CoreError::InvalidRequest(text!("a space needs a name")));
            }
            space.name = trimmed;
        }
        if let Some(description) = req.description {
            description.trim().clone_into(&mut space.description);
        }
        if let Some(icon) = req.icon {
            space.settings.icon = normalize_space_icon(Some(&icon))?;
        }
        if let Some(color) = req.color {
            space.settings.color = normalize_space_color(Some(&color))?;
        }
        let (n, d, settings) = (
            space.name.clone(),
            space.description.clone(),
            space.settings.clone(),
        );
        self.db(move |db| db.update_space(id, &n, &d, &settings))
            .await?;
        self.inner
            .spaces
            .write()
            .expect("spaces lock poisoned")
            .insert(id, space.clone());
        Ok(space)
    }

    /// Update only a space's auto-match rules (safe for space admins as well as server admins).
    pub async fn update_space_match_rules(
        &self,
        id: SpaceId,
        match_rules: SpaceMatchRules,
    ) -> Result<Space, CoreError> {
        let mut space = self.space(id)?;
        space.settings.match_rules = normalize_match_rules(&match_rules);
        let (n, d, settings) = (
            space.name.clone(),
            space.description.clone(),
            space.settings.clone(),
        );
        self.db(move |db| db.update_space(id, &n, &d, &settings))
            .await?;
        self.inner
            .spaces
            .write()
            .expect("spaces lock poisoned")
            .insert(id, space.clone());
        Ok(space)
    }

    /// Delete an empty space. The `default` space and spaces with torrents stay.
    pub async fn delete_space(&self, id: SpaceId) -> Result<(), CoreError> {
        self.space(id)?;
        if id == DEFAULT_SPACE {
            return Err(CoreError::InvalidRequest(text!(
                "the default space can't be deleted"
            )));
        }
        if self.inner.automation.space_in_use(id)? {
            return Err(CoreError::InvalidRequest(text!(
                "the space still has rules, channels or subscriptions"
            )));
        }
        // What it did until now is the server's too.
        self.count_transfer();
        if !self.db(move |db| db.delete_space(id)).await? {
            return Err(CoreError::InvalidRequest(text!(
                "the space still has torrents; remove them first"
            )));
        }
        self.inner
            .spaces
            .write()
            .expect("spaces lock poisoned")
            .remove(&id);
        self.inner.session.remove_space(&crate::engine_space(id));
        self.forget_transfer(id);
        self.stop_sharing(id).await?;
        self.apply_networks().await
    }

    /// Where a space's new torrents go by default: its download folder; for `default`,
    /// the instance's download directory; else its first storage root, or a folder named
    /// after it in the instance's download directory.
    pub fn download_dir(&self, space: SpaceId) -> PathBuf {
        let instance = &self.inner.config.download_dir;
        match self.space(space) {
            Ok(s) => crate::client_import::default_folder(s.id, &s.slug, &s.settings, instance),
            Err(_) => instance.clone(),
        }
    }

    /// The save path for a new torrent: the one asked for, else the folder its label's rule
    /// names, else the space's download folder. It must be inside the space's storage roots.
    pub fn resolve_save_path(
        &self,
        space: SpaceId,
        requested: Option<&str>,
        label: Option<&str>,
    ) -> Result<PathBuf, CoreError> {
        let s = self.space(space)?;
        let base = self.download_dir(space);
        let path = match requested {
            Some(p) => {
                let p = PathBuf::from(p);
                if !p.is_absolute() {
                    return Err(CoreError::InvalidRequest(text!(
                        "save path must be absolute"
                    )));
                }
                p
            }
            None => label
                .and_then(|l| s.settings.folder_rules.iter().find(|r| r.label == l))
                .map_or(base.clone(), |r| base.join(&r.folder)),
        };
        self.check_save_path(space, &path)?;
        Ok(path)
    }

    /// The spaces whose entries share a torrent's swarm, its primary (whose files the
    /// engine uses) first; empty when no space runs it.
    pub fn swarm_spaces(&self, id: &str) -> Vec<SpaceId> {
        let Some(primary) = self
            .inner
            .swarms
            .lock()
            .expect("swarms lock poisoned")
            .get(id)
            .map(|s| s.primary)
        else {
            return Vec::new();
        };
        let mut keys = self.keys_in_all_spaces(id);
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        keys.retain(|k| k.space != primary && torrents.contains_key(k));
        // In the order of their ids, as the spaces are.
        let others = keys.into_iter().map(|k| k.space);
        std::iter::once(primary).chain(others).collect()
    }

    /// Refuse a save path outside the space's storage roots.
    pub fn check_save_path(&self, space: SpaceId, path: &Path) -> Result<(), CoreError> {
        let s = self.space(space)?;
        if !plain(path) {
            return Err(CoreError::InvalidRequest(text!(
                "save path must not contain `..`"
            )));
        }
        if crate::trash::inside(path) {
            return Err(CoreError::InvalidRequest(text!(
                "a torrent can't be saved in the trash"
            )));
        }
        if !within_roots(&s.settings.storage_roots, path) {
            return Err(CoreError::InvalidRequest(text!(
                "{folder} is outside space {space}'s storage roots",
                folder = path.display(),
                space = s.slug
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::spaces::FolderRule;

    fn abs(p: &str) -> String {
        if cfg!(windows) {
            format!("C:\\{}", p.replace('/', "\\"))
        } else {
            format!("/{p}")
        }
    }

    #[test]
    fn settings_are_checked() {
        let ok = SpaceSettings {
            storage_roots: vec![abs("tv")],
            download_dir: Some(abs("tv/new")),
            folder_rules: vec![FolderRule {
                label: "x".into(),
                folder: "x".into(),
            }],
            ..SpaceSettings::default()
        };
        assert!(validate(&ok).is_ok());
        for bad in [
            SpaceSettings {
                storage_roots: vec!["relative".into()],
                ..SpaceSettings::default()
            },
            SpaceSettings {
                storage_roots: vec![abs("tv")],
                download_dir: Some(abs("movies")),
                ..SpaceSettings::default()
            },
            SpaceSettings {
                folder_rules: vec![FolderRule {
                    label: "x".into(),
                    folder: "../escape".into(),
                }],
                ..SpaceSettings::default()
            },
        ] {
            assert!(validate(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn roots_contain_paths() {
        let roots = vec![abs("tv")];
        assert!(within_roots(&roots, Path::new(&abs("tv/show"))));
        assert!(!within_roots(&roots, Path::new(&abs("tvx/show"))));
        assert!(within_roots(&[], Path::new(&abs("anything"))));
    }

    #[test]
    fn match_rules_normalize_urls_and_extensions() {
        let norm = normalize_match_rules(&SpaceMatchRules {
            trackers: vec![
                "https://Tracker.Example.ORG:443/announce?passkey=secret".into(),
                "*.movies.test".into(),
                "tracker.example.org".into(),
                "  ".into(),
            ],
            keywords: vec![
                " 1080p ".into(),
                "1080P".into(),
                "S01".into(),
                String::new(),
            ],
            file_types: vec!["*.MKV".into(), ".mkv".into(), "flac".into(), ".".into()],
            default_label: Some("  hd  ".into()),
        });
        assert_eq!(norm.trackers, vec!["tracker.example.org", "movies.test"]);
        assert_eq!(norm.keywords, vec!["1080p", "S01"]);
        assert_eq!(norm.file_types, vec!["mkv", "flac"]);
        assert_eq!(norm.default_label.as_deref(), Some("hd"));
    }

    #[test]
    fn suggest_space_prefers_tracker_and_majority_file_types() {
        let make = |id: SpaceId, slug: &str, name: &str, match_rules: SpaceMatchRules| Space {
            id,
            slug: slug.into(),
            name: name.into(),
            description: String::new(),
            settings: SpaceSettings {
                match_rules,
                ..SpaceSettings::default()
            },
        };
        let spaces = vec![
            make(1, "default", "Default", SpaceMatchRules::default()),
            make(
                2,
                "movies",
                "Movies",
                SpaceMatchRules {
                    trackers: vec!["movies.example".into()],
                    keywords: vec!["BluRay".into()],
                    file_types: vec!["mkv".into(), "mp4".into()],
                    default_label: Some("film".into()),
                },
            ),
            make(
                3,
                "docs",
                "Docs",
                SpaceMatchRules {
                    trackers: vec![],
                    keywords: vec![],
                    file_types: vec!["txt".into(), "nfo".into()],
                    default_label: None,
                },
            ),
            make(
                4,
                "music",
                "Music",
                SpaceMatchRules {
                    trackers: vec!["music.example".into()],
                    keywords: vec!["FLAC".into()],
                    file_types: vec!["flac".into()],
                    default_label: Some("lossless".into()),
                },
            ),
        ];

        // Subdomain tracker match wins and brings default label.
        let hit = suggest_space(
            &spaces,
            "Some.Album.2026",
            &["announce.music.example".into()],
            &[("track01.flac".into(), 50_000_000)],
        )
        .unwrap();
        assert_eq!(hit.slug, "music");
        assert_eq!(hit.default_label.as_deref(), Some("lossless"));
        assert!(
            hit.reasons
                .iter()
                .any(|r| r.kind == SpaceMatchKind::Tracker)
        );
        assert!(
            hit.reasons
                .iter()
                .any(|r| r.kind == SpaceMatchKind::FileType)
        );

        // Large .mkv + tiny .nfo favors movies over docs thanks to byte-share bonus.
        let hit = suggest_space(
            &spaces,
            "Indie.Film.2025",
            &["public.tracker.net".into()],
            &[
                ("Indie.Film.2025.mkv".into(), 4_000_000_000),
                ("readme.nfo".into(), 1024),
            ],
        )
        .unwrap();
        assert_eq!(hit.slug, "movies");

        // No match returns None.
        assert!(
            suggest_space(
                &spaces,
                "ubuntu-26.04.iso",
                &["torrent.ubuntu.com".into()],
                &[("ubuntu-26.04.iso".into(), 2_000_000_000)],
            )
            .is_none()
        );
    }

    #[test]
    fn icon_and_color_validation() {
        assert_eq!(normalize_space_icon(None).unwrap(), None);
        assert_eq!(normalize_space_icon(Some("   ")).unwrap(), None);
        assert_eq!(
            normalize_space_icon(Some(" M ")).unwrap().as_deref(),
            Some("M")
        );
        assert_eq!(
            normalize_space_icon(Some("4K")).unwrap().as_deref(),
            Some("4K")
        );
        assert_eq!(
            normalize_space_icon(Some("🎬")).unwrap().as_deref(),
            Some("🎬")
        );
        assert_eq!(
            normalize_space_icon(Some("🎞️")).unwrap().as_deref(),
            Some("🎞️")
        );
        assert_eq!(
            normalize_space_icon(Some("🏴‍☠️")).unwrap().as_deref(),
            Some("🏴‍☠️")
        );
        assert!(normalize_space_icon(Some("Movies")).is_err());
        assert!(normalize_space_icon(Some("A\nB")).is_err());

        assert_eq!(normalize_space_color(None).unwrap(), None);
        assert_eq!(normalize_space_color(Some("  ")).unwrap(), None);
        assert_eq!(
            normalize_space_color(Some(" Blue ")).unwrap().as_deref(),
            Some("blue")
        );
        assert!(normalize_space_color(Some("chartreuse")).is_err());
    }
}
