//! The instance database: SQLite in WAL mode with embedded, forward-only migrations.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::types::{Assign, FromSql, FromSqlResult, ToSql, ValueRef};
use rusqlite::{Connection, OptionalExtension, params};

use apitorrent_metainfo::InfoHashes;
use apitorrent_types::filters::{SavedFilter, TorrentFilters};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::spaces::{Space, SpaceId, SpaceSettings};
use apitorrent_types::ssl::CertificateFiles;
use apitorrent_types::{ClientKind, ImportOrigin};

use crate::Key;
use crate::catch_up::ImportChoices;
use crate::watch_folders::Stamp;

pub(crate) mod backup;
pub mod cross_seed;
pub(crate) mod downloads;
pub mod following;
mod library;
pub mod moves;
pub(crate) mod transfer;
mod trash;
pub use library::{FolderFile, FolderRow};
pub(crate) use trash::TrashRow;

/// Each entry upgrades the schema by one version. Never edit a released migration; add a
/// new one.
const MIGRATIONS: &[&str] = &[
    // 1: torrents and instance metadata.
    "
    CREATE TABLE torrents (
        id               TEXT PRIMARY KEY,
        info_hash_v1     TEXT,
        info_hash_v2     TEXT,
        name             TEXT NOT NULL,
        torrent          BLOB NOT NULL,
        save_path        TEXT NOT NULL,
        label            TEXT,
        added_at         INTEGER NOT NULL,
        paused           INTEGER NOT NULL DEFAULT 0,
        have             BLOB,
        file_priorities  BLOB,
        downloaded_total INTEGER NOT NULL DEFAULT 0,
        uploaded_total   INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE meta (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    ",
    // 2: where each file's data lives (save, held, part store), and the held area.
    "
    ALTER TABLE torrents ADD COLUMN placements BLOB;
    ALTER TABLE torrents ADD COLUMN held_path TEXT;
    ALTER TABLE torrents ADD COLUMN unwanted_policy INTEGER NOT NULL DEFAULT 0;
    ",
    // 3: queue order and per-torrent limits. Existing torrents queue in the order added.
    "
    ALTER TABLE torrents ADD COLUMN queue_position INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE torrents ADD COLUMN download_rate INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE torrents ADD COLUMN upload_rate INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE torrents ADD COLUMN max_connections INTEGER;
    UPDATE torrents SET queue_position = (
        SELECT COUNT(*) FROM torrents AS t
        WHERE t.added_at < torrents.added_at
           OR (t.added_at = torrents.added_at AND t.id < torrents.id)
    );
    ",
    // 4: magnet links. Until the metadata arrives, `torrent` is empty.
    "
    ALTER TABLE torrents ADD COLUMN magnet TEXT;
    ",
    // 5: naming: 0 portable, 1 native (case-sensitive filesystem), 2 native (case-insensitive).
    "
    ALTER TABLE torrents ADD COLUMN naming INTEGER NOT NULL DEFAULT 0;
    ",
    // 6: the content library: files linked from other torrents, and which torrents a pack
    // has taken over.
    "
    ALTER TABLE torrents ADD COLUMN linked BLOB;
    CREATE TABLE superseded (
        torrent    TEXT PRIMARY KEY,
        by_torrent TEXT NOT NULL
    );
    ",
    // 7: per-file paths that differ from the naming policy's (files renamed in Deluge, or
    // laid out the way libtorrent did), as a JSON list of path component lists.
    "
    ALTER TABLE torrents ADD COLUMN file_paths TEXT;
    ",
    // 8: fingerprints of files on disk (see `fingerprint`), keyed by absolute path.
    "
    CREATE TABLE fingerprints (
        path        TEXT PRIMARY KEY,
        size        INTEGER NOT NULL,
        mtime_ns    INTEGER NOT NULL,
        pieces_root BLOB NOT NULL,
        sha256      BLOB NOT NULL,
        computed_at INTEGER NOT NULL
    );
    ",
    // 9: seeding time and seed limits per torrent (see `seeding`). `limits` is JSON.
    "
    CREATE TABLE seeding (
        torrent   TEXT PRIMARY KEY REFERENCES torrents(id) ON DELETE CASCADE,
        seed_secs INTEGER NOT NULL DEFAULT 0,
        limits    TEXT,
        reached   INTEGER NOT NULL DEFAULT 0
    );
    ",
    // 10: spaces. Everything so far goes into the `default` space (id 1), and a torrent is
    // keyed by its space and id, so the same torrent can be in several spaces. `settings`
    // is JSON (`apitorrent_types::SpaceSettings`). The child tables are copied before their
    // parent is dropped: dropping `torrents` first would cascade into `seeding`.
    "
    CREATE TABLE spaces (
        id          INTEGER PRIMARY KEY,
        slug        TEXT NOT NULL UNIQUE,
        name        TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        settings    TEXT NOT NULL DEFAULT '{}',
        created_at  INTEGER NOT NULL
    );
    INSERT INTO spaces (id, slug, name, description, settings, created_at)
        VALUES (1, 'default', 'Default', '', '{}', 0);
    CREATE TABLE torrents_v10 (
        space_id         INTEGER NOT NULL DEFAULT 1 REFERENCES spaces(id),
        id               TEXT NOT NULL,
        info_hash_v1     TEXT,
        info_hash_v2     TEXT,
        name             TEXT NOT NULL,
        torrent          BLOB NOT NULL,
        save_path        TEXT NOT NULL,
        label            TEXT,
        added_at         INTEGER NOT NULL,
        paused           INTEGER NOT NULL DEFAULT 0,
        have             BLOB,
        file_priorities  BLOB,
        downloaded_total INTEGER NOT NULL DEFAULT 0,
        uploaded_total   INTEGER NOT NULL DEFAULT 0,
        placements       BLOB,
        held_path        TEXT,
        unwanted_policy  INTEGER NOT NULL DEFAULT 0,
        queue_position   INTEGER NOT NULL DEFAULT 0,
        download_rate    INTEGER NOT NULL DEFAULT 0,
        upload_rate      INTEGER NOT NULL DEFAULT 0,
        max_connections  INTEGER,
        magnet           TEXT,
        naming           INTEGER NOT NULL DEFAULT 0,
        linked           BLOB,
        file_paths       TEXT,
        PRIMARY KEY (space_id, id)
    );
    INSERT INTO torrents_v10 (space_id, id, info_hash_v1, info_hash_v2, name, torrent,
        save_path, label, added_at, paused, have, file_priorities, downloaded_total,
        uploaded_total, placements, held_path, unwanted_policy, queue_position, download_rate,
        upload_rate, max_connections, magnet, naming, linked, file_paths)
    SELECT 1, id, info_hash_v1, info_hash_v2, name, torrent, save_path, label, added_at,
        paused, have, file_priorities, downloaded_total, uploaded_total, placements,
        held_path, unwanted_policy, queue_position, download_rate, upload_rate,
        max_connections, magnet, naming, linked, file_paths
    FROM torrents;
    CREATE TABLE seeding_v10 (
        space_id  INTEGER NOT NULL DEFAULT 1,
        torrent   TEXT NOT NULL,
        seed_secs INTEGER NOT NULL DEFAULT 0,
        limits    TEXT,
        reached   INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (space_id, torrent),
        FOREIGN KEY (space_id, torrent) REFERENCES torrents_v10(space_id, id) ON DELETE CASCADE
    );
    INSERT INTO seeding_v10 (space_id, torrent, seed_secs, limits, reached)
        SELECT 1, torrent, seed_secs, limits, reached FROM seeding;
    CREATE TABLE superseded_v10 (
        space_id   INTEGER NOT NULL DEFAULT 1,
        torrent    TEXT NOT NULL,
        by_torrent TEXT NOT NULL,
        PRIMARY KEY (space_id, torrent)
    );
    INSERT INTO superseded_v10 (space_id, torrent, by_torrent)
        SELECT 1, torrent, by_torrent FROM superseded;
    DROP TABLE seeding;
    DROP TABLE superseded;
    DROP TABLE torrents;
    ALTER TABLE torrents_v10 RENAME TO torrents;
    ALTER TABLE seeding_v10 RENAME TO seeding;
    ALTER TABLE superseded_v10 RENAME TO superseded;
    CREATE INDEX torrents_by_id ON torrents(id);
    ",
    // 11: each entry's own tracker list, once edited (JSON tiers; NULL = the .torrent's).
    "
    ALTER TABLE torrents ADD COLUMN trackers TEXT;
    ",
    // 12: library folders (files outside torrents that new torrents may reuse) and what
    // their last walk found; see `db::library`. A file's root and SHA-256 are NULL until it
    // is fingerprinted, and cleared when its size or time changes.
    "
    CREATE TABLE library_folders (
        id           INTEGER PRIMARY KEY,
        path         TEXT NOT NULL UNIQUE,
        added_at     INTEGER NOT NULL,
        last_scan_at INTEGER,
        error        TEXT
    );
    CREATE TABLE library_files (
        folder_id   INTEGER NOT NULL REFERENCES library_folders(id) ON DELETE CASCADE,
        path        TEXT NOT NULL,
        size        INTEGER NOT NULL,
        mtime_ns    INTEGER NOT NULL,
        pieces_root BLOB,
        sha256      BLOB,
        PRIMARY KEY (folder_id, path)
    );
    CREATE INDEX library_files_by_size ON library_files(size);
    CREATE INDEX library_files_by_root ON library_files(pieces_root);
    ",
    // 13: where the content library supplied a file's bytes from (see `share`), per
    // torrent id (the swarm's files, whatever spaces hold it). `method`: 0 hard link,
    // 1 clone, 2 copy, 3 piece sharing.
    "
    CREATE TABLE file_reuse (
        torrent     TEXT NOT NULL,
        file        INTEGER NOT NULL,
        source      TEXT NOT NULL,
        source_name TEXT NOT NULL,
        method      INTEGER NOT NULL,
        bytes       INTEGER NOT NULL,
        PRIMARY KEY (torrent, file)
    );
    ",
    // 14: torrents imported from another client (see `client_import`). `source` is the
    // client's config directory; `taken_over_at` is NULL while the other client still
    // runs the torrent, and set once apitorrent has taken it over.
    "
    CREATE TABLE imported (
        space_id      INTEGER NOT NULL,
        torrent       TEXT NOT NULL,
        source        TEXT NOT NULL,
        imported_at   INTEGER NOT NULL,
        taken_over_at INTEGER,
        PRIMARY KEY (space_id, torrent)
    );
    ",
    // 15: the other client's own id for an imported torrent, when it isn't apitorrent's
    // (Deluge names a hybrid or v2 torrent by its v1 info-hash). NULL: the same.
    "
    ALTER TABLE imported ADD COLUMN source_id TEXT;
    ",
    // 16: an imported torrent that was only a `.torrent` file left in the other client's
    // state directory, which the client itself didn't list.
    "
    ALTER TABLE imported ADD COLUMN leftover INTEGER NOT NULL DEFAULT 0;
    ",
    // 17: an entry's file order, sequential files, move-when-complete setting and moved
    // files, as JSON (`files::FileOptions`); NULL for none.
    "
    ALTER TABLE torrents ADD COLUMN file_options TEXT;
    ",
    // 18: a torrent's own upload slots; NULL for the server's default.
    "
    ALTER TABLE torrents ADD COLUMN upload_slots INTEGER;
    ",
    // 19: when the other client let go of an imported torrent for good (it no longer has
    // it, or its config directory is gone), so starting it here stops asking that client.
    "
    ALTER TABLE imported ADD COLUMN released_at INTEGER;
    ",
    // 20: whether what superseded a torrent is a newer version rather than a pack that holds
    // its files.
    "
    ALTER TABLE superseded ADD COLUMN is_update INTEGER NOT NULL DEFAULT 0;
    ",
    // 21: when a torrent first had every file it wants; NULL until then, 0 for an unknown
    // date (see `Completed`), as for every torrent from before this.
    "
    ALTER TABLE torrents ADD COLUMN completed_at INTEGER;
    UPDATE torrents SET completed_at = 0 WHERE length(torrent) > 0;
    ",
    // 22: which client an imported torrent came from (`ClientKind::slug`). Until now only
    // Deluge's could be imported.
    "
    ALTER TABLE imported ADD COLUMN client TEXT NOT NULL DEFAULT 'deluge';
    ",
    // 23: whether the client an imported torrent came from was running it (see `There`);
    // NULL for those imported before this.
    "
    ALTER TABLE imported ADD COLUMN there INTEGER;
    ",
    // 24: what the import was told (`catch_up::ImportChoices`, as JSON), to read the torrent
    // again the same way when it is taken over; NULL for those imported before this.
    "
    ALTER TABLE imported ADD COLUMN choices TEXT;
    ",
    // 25: a torrent's tags, as a JSON list; NULL for none. Its label stays what it was.
    "
    ALTER TABLE torrents ADD COLUMN tags TEXT;
    ",
    // 26: torrents started by force, which run whatever the queue says.
    "
    ALTER TABLE torrents ADD COLUMN forced INTEGER NOT NULL DEFAULT 0;
    ",
    // 27: files in watch folders that were dealt with and stay there, so they aren't added
    // again.
    "
    CREATE TABLE watched_files (
        folder TEXT NOT NULL,
        name TEXT NOT NULL,
        size INTEGER NOT NULL,
        modified INTEGER NOT NULL,
        PRIMARY KEY (folder, name)
    ) WITHOUT ROWID;
    ",
    // 28: files about to move (`journal::Record`, as JSON), until they have.
    "
    CREATE TABLE file_moves (
        space_id INTEGER NOT NULL,
        torrent TEXT NOT NULL,
        record TEXT NOT NULL,
        PRIMARY KEY (space_id, torrent)
    ) WITHOUT ROWID;
    ",
    // 29: what is in the trash (see `trash`). `files` and `folders` are JSON. `done` is 0
    // until every file is there.
    "
    CREATE TABLE trash (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        space_id   INTEGER,
        name       TEXT NOT NULL,
        reason     INTEGER NOT NULL,
        source     TEXT NOT NULL,
        folders    TEXT NOT NULL,
        files      TEXT NOT NULL,
        file_count INTEGER NOT NULL,
        bytes      INTEGER NOT NULL,
        frees      INTEGER NOT NULL,
        trashed_at INTEGER NOT NULL,
        done       INTEGER NOT NULL DEFAULT 0
    );
    ",
    // 30: moves of torrents from clients on other machines (see `db::moves`), and the machine
    // an imported torrent came from; NULL for this one.
    "
    CREATE TABLE moves (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        space_id INTEGER NOT NULL,
        machine TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        client TEXT NOT NULL,
        config_dir TEXT NOT NULL,
        choices TEXT NOT NULL,
        started_at INTEGER NOT NULL,
        paused INTEGER NOT NULL
    );
    CREATE TABLE move_torrents (
        move_id INTEGER NOT NULL,
        position INTEGER NOT NULL,
        source_id TEXT NOT NULL,
        torrent TEXT NOT NULL,
        name TEXT NOT NULL,
        size INTEGER NOT NULL,
        step INTEGER NOT NULL,
        ran INTEGER,
        stopped_at INTEGER,
        reason TEXT,
        PRIMARY KEY (move_id, position)
    ) WITHOUT ROWID;
    ALTER TABLE imported ADD COLUMN machine TEXT;
    ",
    // 31: how long a torrent has seeded since it last uploaded anything.
    "
    ALTER TABLE seeding ADD COLUMN idle_secs INTEGER NOT NULL DEFAULT 0;
    ",
    // 32: saved filters (`filters::TorrentFilters`, as JSON), each one user's in one space.
    // Users live in the auth database; "local" is whoever uses a server without sign-in.
    "
    CREATE TABLE saved_filters (
        id       INTEGER PRIMARY KEY AUTOINCREMENT,
        space_id INTEGER NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
        user_id  TEXT NOT NULL,
        name     TEXT NOT NULL,
        filters  TEXT NOT NULL,
        UNIQUE (space_id, user_id, name)
    );
    ",
    // 33: what each space and the whole server (space 0) transferred, in all and over time.
    // `since` is when counting began, in Unix ms; `width` and `start` are in seconds. The
    // torrents that are here by now start the totals, except those from another client.
    "
    CREATE TABLE transfer_totals (
        space_id         INTEGER PRIMARY KEY,
        since            INTEGER NOT NULL,
        downloaded       INTEGER NOT NULL,
        uploaded         INTEGER NOT NULL,
        start_downloaded INTEGER NOT NULL DEFAULT 0,
        start_uploaded   INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE transfer_history (
        width      INTEGER NOT NULL,
        space_id   INTEGER NOT NULL,
        start      INTEGER NOT NULL,
        downloaded INTEGER NOT NULL,
        uploaded   INTEGER NOT NULL,
        PRIMARY KEY (width, space_id, start)
    ) WITHOUT ROWID;
    INSERT INTO transfer_totals
        SELECT s.id, unixepoch() * 1000, IFNULL(SUM(t.downloaded_total), 0),
               IFNULL(SUM(t.uploaded_total), 0), IFNULL(SUM(t.downloaded_total), 0),
               IFNULL(SUM(t.uploaded_total), 0)
        FROM spaces s LEFT JOIN torrents t ON t.space_id = s.id AND NOT EXISTS (
            SELECT 1 FROM imported i WHERE i.space_id = t.space_id AND i.torrent = t.id)
        GROUP BY s.id;
    INSERT INTO transfer_totals
        SELECT 0, unixepoch() * 1000, IFNULL(SUM(downloaded), 0), IFNULL(SUM(uploaded), 0),
               IFNULL(SUM(downloaded), 0), IFNULL(SUM(uploaded), 0)
        FROM transfer_totals;
    ",
    // 34: the archives in torrents, and how unpacking each went (JSON, see `unpack::Record`).
    "
    CREATE TABLE unpacks (
        space_id INTEGER NOT NULL,
        torrent  TEXT NOT NULL,
        archive  TEXT NOT NULL,
        record   TEXT NOT NULL,
        PRIMARY KEY (space_id, torrent, archive)
    ) WITHOUT ROWID;
    ",
    // 35: what users show the peers of SSL torrents (PEM, see `certificates`). The private key
    // is a secret.
    "
    CREATE TABLE certificates (
        space_id    INTEGER NOT NULL,
        torrent     TEXT NOT NULL,
        certificate TEXT NOT NULL,
        private_key TEXT NOT NULL,
        dh_params   TEXT,
        PRIMARY KEY (space_id, torrent)
    ) WITHOUT ROWID;
    ",
    // 36: searching other indexers for a torrent (see `cross_seed`): when, by indexer; the
    // results compared already, by a hash; and those that match, with what is shown (JSON).
    "
    CREATE TABLE cross_seed_searches (
        space_id INTEGER NOT NULL,
        torrent  TEXT NOT NULL,
        indexer  TEXT NOT NULL,
        at       INTEGER NOT NULL,
        PRIMARY KEY (space_id, torrent, indexer)
    ) WITHOUT ROWID;
    CREATE TABLE cross_seed_compared (
        space_id INTEGER NOT NULL,
        torrent  TEXT NOT NULL,
        result   TEXT NOT NULL,
        at       INTEGER NOT NULL,
        PRIMARY KEY (space_id, torrent, result)
    ) WITHOUT ROWID;
    CREATE TABLE cross_seed_matches (
        space_id INTEGER NOT NULL,
        torrent  TEXT NOT NULL,
        id       TEXT NOT NULL,
        record   TEXT NOT NULL,
        file     BLOB NOT NULL,
        PRIMARY KEY (space_id, torrent, id)
    );
    ",
    // 37: the networks a torrent is on (`i2p::to_byte`). Those from before this stay on the
    // ordinary network, whatever trackers they have.
    "
    ALTER TABLE torrents ADD COLUMN network INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX torrents_by_v1 ON torrents(info_hash_v1);
    CREATE INDEX torrents_by_v2 ON torrents(info_hash_v2);
    ",
    // 38: downloads that aren't torrents, and the credentials saved for servers. `tags`,
    // `login`, `saved`, and `problem` are JSON (see `db::downloads`).
    "
    CREATE TABLE downloads (
        id             TEXT PRIMARY KEY,
        space_id       INTEGER NOT NULL REFERENCES spaces(id),
        url            TEXT NOT NULL,
        name           TEXT NOT NULL,
        save_path      TEXT NOT NULL,
        file           TEXT NOT NULL,
        label          TEXT,
        tags           TEXT NOT NULL DEFAULT '[]',
        added_at       INTEGER NOT NULL,
        completed_at   INTEGER,
        paused         INTEGER NOT NULL DEFAULT 0,
        forced         INTEGER NOT NULL DEFAULT 0,
        queue_position INTEGER NOT NULL DEFAULT 0,
        rate_limit     INTEGER NOT NULL DEFAULT 0,
        web_page       INTEGER NOT NULL DEFAULT 0,
        checksum       TEXT,
        login          TEXT,
        saved          TEXT NOT NULL DEFAULT '{}',
        problem        TEXT
    );
    CREATE TABLE server_logins (
        space_id INTEGER NOT NULL REFERENCES spaces(id),
        server   TEXT NOT NULL,
        login    TEXT NOT NULL,
        saved_at INTEGER NOT NULL,
        PRIMARY KEY (space_id, server)
    ) WITHOUT ROWID;
    ",
    // 39: Usenet. `files` has the names (JSON) of the files in a finished post's folder. An
    // NZB file is kept, gzipped, until its download is done. `config` is JSON, with the
    // password (see `usenet`).
    "
    ALTER TABLE downloads ADD COLUMN kind TEXT NOT NULL DEFAULT '\"link\"';
    ALTER TABLE downloads ADD COLUMN files TEXT;
    CREATE TABLE download_posts (
        download_id TEXT PRIMARY KEY,
        nzb         BLOB NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE news_servers (
        id     TEXT PRIMARY KEY,
        config TEXT NOT NULL
    ) WITHOUT ROWID;
    ",
    // 40: The password of the archives in a Usenet post, until it is unpacked.
    "
    ALTER TABLE downloads ADD COLUMN password TEXT;
    ",
    // 41: clients whose new torrents are imported as they appear (see `following`): which of a
    // client's torrents are dealt with, by its ids and ours, and which that came in are still
    // to be taken over. `choices` is what the import was told, as in `imported`.
    "
    CREATE TABLE followed_clients (
        id          INTEGER PRIMARY KEY,
        space_id    INTEGER NOT NULL,
        client      TEXT NOT NULL,
        config_dir  TEXT NOT NULL,
        choices     TEXT NOT NULL,
        take_over   INTEGER NOT NULL,
        since       INTEGER NOT NULL,
        imported    INTEGER NOT NULL DEFAULT 0,
        last_import INTEGER,
        UNIQUE (space_id, client, config_dir)
    );
    CREATE TABLE followed_torrents (
        follow_id INTEGER NOT NULL,
        torrent   TEXT NOT NULL,
        PRIMARY KEY (follow_id, torrent)
    ) WITHOUT ROWID;
    CREATE TABLE followed_take_overs (
        follow_id INTEGER NOT NULL,
        torrent   TEXT NOT NULL,
        PRIMARY KEY (follow_id, torrent)
    ) WITHOUT ROWID;
    ",
];

/// When a torrent first had every file it wants. Choosing more files later, or a recheck
/// that finds damage, doesn't change it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Completed {
    #[default]
    NotYet,
    /// Nothing recorded whether it had, or when: it was here before completion dates were,
    /// or came from another client without one.
    Unknown,
    /// In ms since the Unix epoch.
    At(i64),
}

impl Completed {
    /// The date, if there is one.
    #[must_use]
    pub fn at(self) -> Option<i64> {
        match self {
            Self::At(ms) => Some(ms),
            Self::NotYet | Self::Unknown => None,
        }
    }
}

impl ToSql for Completed {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        match *self {
            Self::NotYet => a.assign_null(),
            Self::Unknown => a.assign_int(0),
            Self::At(ms) => a.assign_int(ms),
        }
    }
}

impl FromSql for Completed {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(match Option::<i64>::column_result(value)? {
            None => Self::NotYet,
            Some(0) => Self::Unknown,
            Some(ms) => Self::At(ms),
        })
    }
}

/// What the client an imported torrent came from was doing with it, as last known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum There {
    #[default]
    Unknown,
    Stopped,
    /// Running, or waiting in its queue.
    Running,
    /// It was running when apitorrent asked the client to stop it: finding it stopped there
    /// says nothing about what the user wants.
    AskedToStop,
}

impl There {
    #[must_use]
    pub fn running(runs: bool) -> Self {
        if runs { Self::Running } else { Self::Stopped }
    }
}

impl ToSql for There {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        match *self {
            Self::Unknown => a.assign_null(),
            Self::Stopped => a.assign_int(0),
            Self::Running => a.assign_int(1),
            Self::AskedToStop => a.assign_int(2),
        }
    }
}

impl From<Option<i64>> for There {
    fn from(stored: Option<i64>) -> Self {
        match stored {
            Some(0) => Self::Stopped,
            Some(1) => Self::Running,
            Some(2) => Self::AskedToStop,
            _ => Self::Unknown,
        }
    }
}

/// A torrent imported from another client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedRow {
    pub key: Key,
    /// The other client and its config directory.
    pub origin: ImportOrigin,
    pub imported_at: i64,
    /// When apitorrent took it over; `None` while the other client still runs it.
    pub taken_over_at: Option<i64>,
    /// The other client's id for it, when that isn't `key.id`.
    pub source_id: Option<String>,
    /// Only a `.torrent` file left in the other client's state directory: the client
    /// didn't list it, so there was nothing to take over.
    pub leftover: bool,
    /// When the other client was found to have let go of it for good; until then, every
    /// start here first makes sure that client isn't running it.
    pub released_at: Option<i64>,
    /// Whether the other client ran it, for starting here only what ran there.
    pub there: There,
    /// What the import was told, as JSON (see [`Self::choices`]).
    pub choices: Option<String>,
}

impl ImportedRow {
    /// The id to ask the other client about.
    #[must_use]
    pub fn source_id(&self) -> &str {
        self.source_id.as_deref().unwrap_or(&self.key.id)
    }

    /// What the import was told: the defaults where it wasn't recorded.
    #[must_use]
    pub fn choices(&self) -> ImportChoices {
        let Some(json) = &self.choices else {
            return ImportChoices::default();
        };
        serde_json::from_str(json).unwrap_or_else(|e| {
            tracing::warn!(torrent = %self.key, error = %e, "couldn't read what its import was told; taking the defaults");
            ImportChoices::default()
        })
    }
}

/// A stored [`ClientKind`]. One this build doesn't know (written by a newer one) is an
/// error: treating its torrents as another client's could run them twice.
fn client_kind(column: usize, slug: &str) -> rusqlite::Result<ClientKind> {
    ClientKind::from_slug(slug).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            format!("imported from {slug:?}, a client this version doesn't know").into(),
        )
    })
}

/// A torrent as it is when it is taken over from another client (see `catch_up`).
#[derive(Debug)]
pub struct CaughtUp {
    pub key: Key,
    pub save_path: String,
    pub held_path: Option<String>,
    pub file_paths: Option<String>,
    pub file_options: Option<String>,
    pub file_priorities: Vec<u8>,
    /// `None` to check all of it at the next start.
    pub have: Option<Vec<u8>>,
    pub downloaded_total: u64,
    pub uploaded_total: u64,
    pub completed: Completed,
}

/// Everything stored for one torrent as it is imported, or restored from a backup.
#[derive(Debug)]
pub struct NewImport {
    pub row: TorrentRow,
    pub seed: crate::seeding::SeedState,
    pub files: crate::files::FileOptions,
    /// Which client it came from; `None` if it was added here.
    pub imported: Option<ImportedRow>,
    /// What an SSL torrent's peers are shown.
    pub certificate: Option<CertificateFiles>,
}

fn imported_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ImportedRow> {
    Ok(ImportedRow {
        key: Key::new(r.get(0)?, r.get::<_, String>(1)?),
        origin: ImportOrigin {
            client: client_kind(8, &r.get::<_, String>(8)?)?,
            config_dir: r.get(2)?,
            machine: r.get(11)?,
        },
        imported_at: r.get(3)?,
        taken_over_at: r.get(4)?,
        source_id: r.get(5)?,
        leftover: r.get(6)?,
        released_at: r.get(7)?,
        there: r.get::<_, Option<i64>>(9)?.into(),
        choices: r.get(10)?,
    })
}

/// Where the content library supplied one file's bytes from (see `share`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReuseRow {
    pub torrent: String,
    pub file: usize,
    pub source: String,
    pub source_name: String,
    /// 0 hard link, 1 clone, 2 copy, 3 piece sharing.
    pub method: u8,
    pub bytes: u64,
}

/// A torrent as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentRow {
    pub space: SpaceId,
    pub id: String,
    pub info_hash_v1: Option<String>,
    pub info_hash_v2: Option<String>,
    pub name: String,
    pub torrent: Vec<u8>,
    pub save_path: String,
    pub label: Option<String>,
    pub tags: Vec<String>,
    pub added_at: i64,
    pub completed: Completed,
    pub paused: bool,
    /// The resume bitfield in wire format, with the piece count implied by the torrent.
    pub have: Option<Vec<u8>>,
    pub file_priorities: Option<Vec<u8>>,
    pub downloaded_total: u64,
    pub uploaded_total: u64,
    /// One byte per file: 0 save, 1 held, 2 part store.
    pub placements: Option<Vec<u8>>,
    pub held_path: Option<String>,
    /// 0 hold, 1 delete.
    pub unwanted_policy: u8,
    pub queue_position: u32,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub max_connections: Option<u32>,
    pub upload_slots: Option<u32>,
    /// The magnet link it was added from, if any.
    pub magnet: Option<String>,
    /// 0 portable, 1 native case-sensitive, 2 native case-insensitive.
    pub naming: u8,
    /// Indices of files still linked to another torrent's copy, as little-endian u32s.
    pub linked: Option<Vec<u8>>,
    /// Per-file paths overriding the naming policy, as JSON.
    pub file_paths: Option<String>,
    /// The entry's announce tiers as JSON, once edited; `None` uses the `.torrent`'s own.
    pub trackers: Option<String>,
    pub network: TorrentNetwork,
}

const TORRENT_COLUMNS: &str = "id, info_hash_v1, info_hash_v2, name, torrent, save_path, \
     label, added_at, paused, have, file_priorities, downloaded_total, uploaded_total, \
     placements, held_path, unwanted_policy, queue_position, download_rate, upload_rate, \
     max_connections, magnet, naming, linked, file_paths, space_id, trackers, upload_slots, \
     completed_at, tags, network";

fn torrent_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TorrentRow> {
    let id: String = r.get(0)?;
    Ok(TorrentRow {
        space: r.get(24)?,
        tags: tags_from(&id, r.get(28)?),
        id,
        info_hash_v1: r.get(1)?,
        info_hash_v2: r.get(2)?,
        name: r.get(3)?,
        torrent: r.get(4)?,
        save_path: r.get(5)?,
        label: r.get(6)?,
        added_at: r.get(7)?,
        paused: r.get(8)?,
        have: r.get(9)?,
        file_priorities: r.get(10)?,
        downloaded_total: from_i64(r.get(11)?),
        uploaded_total: from_i64(r.get(12)?),
        placements: r.get(13)?,
        held_path: r.get(14)?,
        unwanted_policy: r.get(15)?,
        queue_position: r.get(16)?,
        download_rate: from_i64(r.get(17)?),
        upload_rate: from_i64(r.get(18)?),
        max_connections: r.get(19)?,
        magnet: r.get(20)?,
        naming: r.get(21)?,
        linked: r.get(22)?,
        file_paths: r.get(23)?,
        trackers: r.get(25)?,
        upload_slots: r.get(26)?,
        network: crate::i2p::from_byte(r.get(29)?),
        completed: r.get(27)?,
    })
}

/// Resume state saved periodically for one torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeRow {
    pub key: Key,
    pub have: Vec<u8>,
    pub placements: Vec<u8>,
    pub linked: Vec<u8>,
    pub downloaded_total: u64,
    pub uploaded_total: u64,
}

#[derive(Debug)]
pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Open an existing database without changing it: read-only, and only if its schema is
    /// this build's (`Ok(None)` otherwise, or when there is no file).
    pub fn open_read_only(path: &Path) -> rusqlite::Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let db = Self { conn };
        Ok((db.schema_version()? == MIGRATIONS.len()).then_some(db))
    }

    /// The torrent ids a space has (with metadata or not).
    pub fn torrent_ids(&self, space: SpaceId) -> rusqlite::Result<HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM torrents WHERE space_id = ?1")?;
        stmt.query_map([space], |r| r.get(0))?.collect()
    }

    /// The end of a space's queue.
    pub fn next_queue_position(&self, space: SpaceId) -> rusqlite::Result<u32> {
        let max: Option<i64> = self.conn.query_row(
            "SELECT MAX(queue_position) FROM torrents WHERE space_id = ?1",
            [space],
            |r| r.get(0),
        )?;
        Ok(max.map_or(0, |m| u32::try_from(m + 1).unwrap_or(u32::MAX)))
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // WAL lets readers run alongside the writer. NORMAL sync, SQLite's suggested setting
        // with WAL, flushes at checkpoints rather than on every commit: the database stays
        // consistent after power loss, a crash of the app loses nothing, and an OS crash or
        // power loss can lose only the changes since the last checkpoint. FULL waited for a
        // flush on every API change: adding 1,000 torrents (and setting their limits) took
        // 38.4 s with FULL and 1.7 s with NORMAL on an ext4 SSD.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&mut self) -> rusqlite::Result<()> {
        let current = self.schema_version()?;
        if current > MIGRATIONS.len() {
            return Err(rusqlite::Error::InvalidParameterName(format!(
                "database schema {current} is newer than this build supports ({})",
                MIGRATIONS.len()
            )));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i64::try_from(i + 1).expect("fits"))?;
            tx.commit()?;
            tracing::info!(version = i + 1, "database migrated");
        }
        Ok(())
    }

    pub fn schema_version(&self) -> rusqlite::Result<usize> {
        let v: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        Ok(usize::try_from(v).unwrap_or(0))
    }

    pub fn insert_torrent(&self, row: &TorrentRow) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO torrents (id, info_hash_v1, info_hash_v2, name, torrent, save_path,
                 label, added_at, paused, have, file_priorities, downloaded_total, uploaded_total,
                 placements, held_path, unwanted_policy, queue_position, download_rate,
                 upload_rate, max_connections, magnet, naming, linked, file_paths, space_id,
                 trackers, upload_slots, completed_at, tags, network)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                 ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)",
            params![
                row.id,
                row.info_hash_v1,
                row.info_hash_v2,
                row.name,
                row.torrent,
                row.save_path,
                row.label,
                row.added_at,
                row.paused,
                row.have,
                row.file_priorities,
                to_i64(row.downloaded_total),
                to_i64(row.uploaded_total),
                row.placements,
                row.held_path,
                row.unwanted_policy,
                row.queue_position,
                to_i64(row.download_rate),
                to_i64(row.upload_rate),
                row.max_connections,
                row.magnet,
                row.naming,
                row.linked,
                row.file_paths,
                row.space,
                row.trackers,
                row.upload_slots,
                row.completed,
                tags_json(&row.tags),
                crate::i2p::to_byte(row.network),
            ],
        )?;
        self.mark_seen_on_internet(&row.id)
    }

    pub fn contains(&self, key: &Key) -> rusqlite::Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM torrents WHERE space_id = ?1 AND id = ?2",
                params![key.space, key.id],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
    }

    /// A torrent's `.torrent` file, from any space that has it; `None` for an unknown id or
    /// a magnet link still waiting for its metadata (stored empty).
    pub fn torrent_file(&self, id: &str) -> rusqlite::Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT torrent FROM torrents WHERE id = ?1 AND length(torrent) > 0 LIMIT 1",
                [id],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .filter(|t| !t.is_empty()))
    }

    /// The `.torrent` file of this space's own entry, with its trackers; `None` as above.
    pub fn torrent_file_of(&self, key: &Key) -> rusqlite::Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT torrent FROM torrents WHERE id = ?1 AND space_id = ?2",
                params![key.id, key.space],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .filter(|t| !t.is_empty()))
    }

    /// Every torrent of every space, oldest first within each queue position.
    pub fn torrents(&self) -> rusqlite::Result<Vec<TorrentRow>> {
        self.conn
            .prepare(&format!(
                "SELECT {TORRENT_COLUMNS} FROM torrents
                 ORDER BY queue_position, added_at, space_id"
            ))?
            .query_map([], torrent_row)?
            .collect()
    }

    /// One torrent.
    pub(crate) fn torrent(&self, key: &Key) -> rusqlite::Result<Option<TorrentRow>> {
        self.conn
            .prepare_cached(&format!(
                "SELECT {TORRENT_COLUMNS} FROM torrents WHERE space_id = ?1 AND id = ?2"
            ))?
            .query_row(params![key.space, key.id], torrent_row)
            .optional()
    }

    /// Save resume state for many torrents in one transaction.
    pub fn save_resume(&mut self, rows: &[ResumeRow]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE torrents SET have = NULLIF(?2, x''), placements = NULLIF(?3, x''),
                     downloaded_total = ?4, uploaded_total = ?5, linked = NULLIF(?6, x'')
                 WHERE id = ?1 AND space_id = ?7
                     -- Writing what is there already would write to the disk all the same.
                     AND (have, placements, downloaded_total, uploaded_total, linked)
                         IS NOT (NULLIF(?2, x''), NULLIF(?3, x''), ?4, ?5, NULLIF(?6, x''))",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.key.id,
                    r.have,
                    r.placements,
                    to_i64(r.downloaded_total),
                    to_i64(r.uploaded_total),
                    r.linked,
                    r.key.space
                ])?;
            }
        }
        tx.commit()
    }

    pub fn set_queue_positions(&mut self, positions: &[(Key, u32)]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE torrents SET queue_position = ?3 WHERE space_id = ?1 AND id = ?2",
            )?;
            for (key, pos) in positions {
                stmt.execute(params![key.space, key.id, pos])?;
            }
            let mut stmt = tx.prepare(
                "UPDATE downloads SET queue_position = ?3 WHERE space_id = ?1 AND id = ?2",
            )?;
            for (key, pos) in positions {
                stmt.execute(params![key.space, key.id, pos])?;
            }
        }
        tx.commit()
    }

    pub fn set_limits(
        &self,
        key: &Key,
        download_rate: u64,
        upload_rate: u64,
        max_connections: Option<u32>,
        upload_slots: Option<u32>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET download_rate = ?2, upload_rate = ?3, max_connections = ?4,
                 upload_slots = ?6
             WHERE id = ?1 AND space_id = ?5",
            params![
                key.id,
                to_i64(download_rate),
                to_i64(upload_rate),
                max_connections,
                key.space,
                upload_slots
            ],
        )?;
        Ok(())
    }

    pub fn set_unwanted_policy(&self, key: &Key, policy: u8) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET unwanted_policy = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, policy],
        )?;
        Ok(())
    }

    /// Whether a torrent is stored paused; `None` when it isn't stored.
    pub fn paused(&self, key: &Key) -> rusqlite::Result<Option<bool>> {
        self.conn
            .query_row(
                "SELECT paused FROM torrents WHERE space_id = ?1 AND id = ?2",
                params![key.space, key.id],
                |r| r.get(0),
            )
            .optional()
    }

    /// Pausing also ends a forced start: started again, the torrent takes its turn in the
    /// queue.
    pub fn set_paused(&self, key: &Key, paused: bool) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET paused = ?3, forced = forced AND NOT ?3
             WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, paused],
        )?;
        Ok(())
    }

    /// Whether the torrent runs whatever the queue says.
    pub fn set_forced(&self, key: &Key, forced: bool) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET forced = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, forced],
        )?;
        Ok(())
    }

    /// Every torrent started by force.
    pub fn forced(&self) -> rusqlite::Result<HashSet<Key>> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_id, id FROM torrents WHERE forced")?;
        stmt.query_map([], |r| Ok(Key::new(r.get(0)?, r.get::<_, String>(1)?)))?
            .collect()
    }

    /// Where each of an entry's files is under its save path (JSON); `None` for the names
    /// its naming gives.
    pub fn set_file_paths(&self, key: &Key, json: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET file_paths = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, json],
        )?;
        Ok(())
    }

    /// Write down which of a torrent's files are about to move (JSON, see
    /// `journal::Record`), and flush it: the files mustn't move before it is on disk.
    /// Nothing is written for a torrent that is gone.
    pub fn begin_file_move(&self, key: &Key, json: &str) -> rusqlite::Result<()> {
        self.conn.pragma_update(None, "synchronous", "FULL")?;
        let result = self.conn.execute(
            "INSERT OR REPLACE INTO file_moves (space_id, torrent, record)
             SELECT space_id, id, ?3 FROM torrents WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, json],
        );
        self.conn.pragma_update(None, "synchronous", "NORMAL")?;
        result.map(drop)
    }

    /// Store where a torrent's files are after a move, and forget the record of it. The
    /// held area stays as recorded when `held_path` is `None`.
    pub fn end_file_move(
        &self,
        key: &Key,
        save_path: &str,
        held_path: Option<&str>,
        file_paths: Option<&str>,
        file_options: Option<&str>,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE torrents SET save_path = ?3, held_path = COALESCE(?4, held_path),
                 file_paths = ?5, file_options = ?6
             WHERE space_id = ?1 AND id = ?2",
            params![
                key.space,
                key.id,
                save_path,
                held_path,
                file_paths,
                file_options
            ],
        )?;
        tx.execute(
            "DELETE FROM file_moves WHERE space_id = ?1 AND torrent = ?2",
            params![key.space, key.id],
        )?;
        tx.commit()
    }

    /// Store how a torrent's archives are doing: each one's path in the torrent, and its
    /// record (JSON, see `unpack::Record`). Nothing is stored for a torrent that is gone.
    pub fn save_unpacks(&self, key: &Key, rows: &[(String, String)]) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (archive, record) in rows {
            tx.execute(
                "INSERT OR REPLACE INTO unpacks (space_id, torrent, archive, record)
                 SELECT space_id, id, ?3, ?4 FROM torrents WHERE space_id = ?1 AND id = ?2",
                params![key.space, key.id, archive, record],
            )?;
        }
        tx.commit()
    }

    /// The records of every torrent's archives.
    pub fn unpacks(&self) -> rusqlite::Result<Vec<(Key, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_id, torrent, record FROM unpacks ORDER BY archive")?;
        stmt.query_map([], |r| {
            Ok((Key::new(r.get(0)?, r.get::<_, String>(1)?), r.get(2)?))
        })?
        .collect()
    }

    /// What a torrent's peers are shown, private key and all.
    pub(crate) fn certificate(&self, key: &Key) -> rusqlite::Result<Option<CertificateFiles>> {
        self.conn
            .prepare_cached(
                "SELECT certificate, private_key, dh_params FROM certificates
                 WHERE space_id = ?1 AND torrent = ?2",
            )?
            .query_row(params![key.space, key.id], |r| {
                Ok(CertificateFiles {
                    certificate: r.get(0)?,
                    private_key: Some(r.get(1)?),
                    dh_params: r.get(2)?,
                })
            })
            .optional()
    }

    /// Store it, or remove it. Nothing is stored for a torrent that is gone.
    pub(crate) fn set_certificate(
        &self,
        key: &Key,
        files: Option<&CertificateFiles>,
    ) -> rusqlite::Result<()> {
        let Some(f) = files else {
            self.conn.execute(
                "DELETE FROM certificates WHERE space_id = ?1 AND torrent = ?2",
                params![key.space, key.id],
            )?;
            return Ok(());
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO certificates
                 (space_id, torrent, certificate, private_key, dh_params)
             SELECT space_id, id, ?3, ?4, ?5 FROM torrents WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, f.certificate, f.private_key, f.dh_params],
        )?;
        Ok(())
    }

    /// Every file move that was begun and not ended.
    pub fn file_moves(&self) -> rusqlite::Result<Vec<(Key, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_id, torrent, record FROM file_moves")?;
        stmt.query_map([], |r| {
            Ok((Key::new(r.get(0)?, r.get::<_, String>(1)?), r.get(2)?))
        })?
        .collect()
    }

    /// An entry's file options (JSON, see `files::FileOptions`); `None` clears them.
    pub fn set_file_options(&self, key: &Key, json: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET file_options = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, json],
        )?;
        Ok(())
    }

    /// [`Self::set_file_options`], for several entries at once.
    pub fn set_all_file_options(&mut self, rows: &[(Key, Option<String>)]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx
                .prepare("UPDATE torrents SET file_options = ?3 WHERE space_id = ?1 AND id = ?2")?;
            for (key, json) in rows {
                stmt.execute(params![key.space, key.id, json])?;
            }
        }
        tx.commit()
    }

    /// Every entry's file options that are set (JSON).
    pub fn file_options(&self) -> rusqlite::Result<Vec<(Key, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT space_id, id, file_options FROM torrents WHERE file_options IS NOT NULL",
        )?;
        stmt.query_map([], |r| {
            Ok((Key::new(r.get(0)?, r.get::<_, String>(1)?), r.get(2)?))
        })?
        .collect()
    }

    pub fn set_file_priorities(&self, key: &Key, prios: &[u8]) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET file_priorities = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, prios],
        )?;
        Ok(())
    }

    /// Where a torrent's files and held copies are, after a move.
    pub fn set_location(
        &self,
        key: &Key,
        save_path: &str,
        held_path: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET save_path = ?3, held_path = ?4 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, save_path, held_path],
        )?;
        Ok(())
    }

    /// The held area recorded for a torrent, if one was.
    pub fn held_path(&self, key: &Key) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT held_path FROM torrents WHERE space_id = ?1 AND id = ?2",
                params![key.space, key.id],
                |r| r.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Store the metadata fetched for a magnet link.
    pub fn set_metadata(
        &self,
        key: &Key,
        torrent: &[u8],
        name: &str,
        info_hash_v1: Option<&str>,
        info_hash_v2: Option<&str>,
        file_priorities: &[u8],
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET torrent = ?2, name = ?3, info_hash_v1 = ?4, info_hash_v2 = ?5,
                 file_priorities = ?6
             WHERE id = ?1 AND space_id = ?7",
            params![
                key.id,
                torrent,
                name,
                info_hash_v1,
                info_hash_v2,
                file_priorities,
                key.space
            ],
        )?;
        Ok(())
    }

    /// An entry's own announce tiers (JSON), or `None` for the `.torrent`'s.
    pub fn set_trackers(&self, key: &Key, trackers: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET trackers = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, trackers],
        )?;
        Ok(())
    }

    /// One that has been on the ordinary network stays marked as such (see `i2p::to_byte`).
    pub fn set_network(&self, key: &Key, network: TorrentNetwork) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET network = iif(?3 = 1 AND network <> 1, 3, ?3)
             WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, crate::i2p::to_byte(network)],
        )?;
        self.mark_seen_on_internet(&key.id)
    }

    /// Mark a torrent's entries that are only on I2P, if another one isn't. A hybrid torrent and
    /// a magnet link for it can have different ids, and share one hash.
    fn mark_seen_on_internet(&self, id: &str) -> rusqlite::Result<()> {
        let hashes: Vec<(Option<String>, Option<String>)> = self
            .conn
            .prepare("SELECT DISTINCT info_hash_v1, info_hash_v2 FROM torrents WHERE id = ?1")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (v1, v2) in hashes {
            self.conn.execute(
                "UPDATE torrents SET network = 3
                 WHERE network = 1 AND (info_hash_v1 = ?1 OR info_hash_v2 = ?2)
                 AND EXISTS (SELECT 1 FROM torrents
                             WHERE network <> 1 AND (info_hash_v1 = ?1 OR info_hash_v2 = ?2))",
                params![v1, v2],
            )?;
        }
        Ok(())
    }

    /// The torrents that are, or have been, on the ordinary network.
    pub fn seen_on_internet(&self) -> rusqlite::Result<Vec<InfoHashes>> {
        let hashes = self
            .conn
            .prepare("SELECT info_hash_v1, info_hash_v2 FROM torrents WHERE network <> 1")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(Option<String>, Option<String>)>>>()?;
        let read = |(v1, v2): (Option<String>, Option<String>)| {
            InfoHashes::new(
                v1.and_then(|h| h.parse().ok()),
                v2.and_then(|h| h.parse().ok()),
            )
        };
        Ok(hashes.into_iter().filter_map(read).collect())
    }

    pub fn set_label(&self, key: &Key, label: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET label = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, label],
        )?;
        Ok(())
    }

    pub fn set_tags(&self, key: &Key, tags: &[String]) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET tags = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, tags_json(tags)],
        )?;
        Ok(())
    }

    pub fn remove_torrent(&self, key: &Key) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM torrents WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id],
        )?;
        self.conn.execute(
            "DELETE FROM file_moves WHERE space_id = ?1 AND torrent = ?2",
            params![key.space, key.id],
        )?;
        for table in [
            "unpacks",
            "cross_seed_searches",
            "cross_seed_compared",
            "cross_seed_matches",
        ] {
            self.conn.execute(
                &format!("DELETE FROM {table} WHERE space_id = ?1 AND torrent = ?2"),
                params![key.space, key.id],
            )?;
        }
        self.set_certificate(key, None)?;
        self.conn.execute(
            "DELETE FROM superseded WHERE space_id = ?1 AND (torrent = ?2 OR by_torrent = ?2)",
            params![key.space, key.id],
        )?;
        self.conn.execute(
            "DELETE FROM imported WHERE space_id = ?1 AND torrent = ?2",
            params![key.space, key.id],
        )?;
        Ok(())
    }

    // ----- imported torrents ------------------------------------------------------------

    /// Store imported torrents in one transaction (one commit for many torrents): each
    /// one's row, seeding state and import record. A torrent that fails leaves nothing
    /// behind and doesn't stop the rest; the result says how each went, in order.
    pub fn insert_imported(
        &self,
        rows: &[NewImport],
    ) -> rusqlite::Result<Vec<rusqlite::Result<()>>> {
        // Plain statements rather than rusqlite's transaction types, so the row methods
        // here can run inside it.
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let mut out = Vec::with_capacity(rows.len());
        for new in rows {
            let NewImport {
                row,
                seed,
                files,
                imported,
                certificate,
            } = new;
            let one = || -> rusqlite::Result<()> {
                self.insert_torrent(row)?;
                let limits = seed
                    .limits
                    .map(|l| serde_json::to_string(&l).expect("limits serialize"));
                self.conn.execute(
                    "INSERT INTO seeding (torrent, seed_secs, limits, reached, space_id, idle_secs)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(space_id, torrent) DO UPDATE SET seed_secs = excluded.seed_secs,
                         limits = excluded.limits, reached = excluded.reached,
                         idle_secs = excluded.idle_secs",
                    params![
                        row.id,
                        to_i64(seed.seed_ms / 1000),
                        limits,
                        i64::from(seed.reached),
                        row.space,
                        to_i64(seed.idle_ms / 1000)
                    ],
                )?;
                if *files != crate::files::FileOptions::default() {
                    let json = serde_json::to_string(files).expect("file options serialize");
                    let key = Key::new(row.space, row.id.as_str());
                    self.set_file_options(&key, Some(&json))?;
                }
                if certificate.is_some() {
                    let key = Key::new(row.space, row.id.as_str());
                    self.set_certificate(&key, certificate.as_ref())?;
                }
                match imported {
                    Some(imported) => self.set_imported(imported),
                    None => Ok(()),
                }
            };
            let done = self
                .conn
                .execute_batch("SAVEPOINT imported")
                .and_then(|()| one());
            let ended = match &done {
                Ok(()) => self.conn.execute_batch("RELEASE imported"),
                Err(_) => self
                    .conn
                    .execute_batch("ROLLBACK TO imported; RELEASE imported"),
            };
            if let Err(e) = ended {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(e);
            }
            out.push(done);
        }
        if let Err(e) = self.conn.execute_batch("COMMIT") {
            let _ = self.conn.execute_batch("ROLLBACK");
            return Err(e);
        }
        Ok(out)
    }

    /// Record a torrent as imported from another client (replacing an older record).
    pub fn set_imported(&self, row: &ImportedRow) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO imported
                 (space_id, torrent, source, imported_at, taken_over_at, source_id, leftover,
                  released_at, client, there, choices, machine)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(space_id, torrent) DO UPDATE SET source = excluded.source,
                 imported_at = excluded.imported_at, taken_over_at = excluded.taken_over_at,
                 source_id = excluded.source_id, leftover = excluded.leftover,
                 released_at = excluded.released_at, client = excluded.client,
                 there = excluded.there, choices = excluded.choices,
                 machine = excluded.machine",
            params![
                row.key.space,
                row.key.id,
                row.origin.config_dir,
                row.imported_at,
                row.taken_over_at,
                row.source_id,
                row.leftover,
                row.released_at,
                row.origin.client.slug(),
                row.there,
                row.choices,
                row.origin.machine
            ],
        )?;
        Ok(())
    }

    /// Change when a torrent was added.
    pub fn set_added_at(&self, key: &Key, at: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET added_at = ?3 WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, at],
        )?;
        Ok(())
    }

    /// Change when torrents completed.
    pub fn set_completed(&mut self, rows: &[(Key, Completed)]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx
                .prepare("UPDATE torrents SET completed_at = ?3 WHERE space_id = ?1 AND id = ?2")?;
            for (key, completed) in rows {
                stmt.execute(params![key.space, key.id, completed])?;
            }
        }
        tx.commit()
    }

    /// Fill in when torrents completed (ms) where that is unknown, and say how many were.
    /// A date from before the torrent was added is left out: its import was told to leave
    /// the other client's dates behind.
    pub fn fill_completed(&mut self, rows: &[(Key, i64)]) -> rusqlite::Result<usize> {
        let tx = self.conn.transaction()?;
        let mut filled = 0;
        {
            let mut stmt = tx.prepare(
                "UPDATE torrents SET completed_at = ?3
                 WHERE space_id = ?1 AND id = ?2 AND completed_at = 0 AND added_at <= ?3",
            )?;
            for (key, at) in rows {
                filled += stmt.execute(params![key.space, key.id, at])?;
            }
        }
        tx.commit()?;
        Ok(filled)
    }

    /// Mark an imported torrent as taken over by apitorrent at `at`.
    pub fn set_taken_over(&self, key: &Key, at: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE imported SET taken_over_at = ?3 WHERE space_id = ?1 AND torrent = ?2",
            params![key.space, key.id, at],
        )?;
        Ok(())
    }

    /// Mark an imported torrent as no longer held by the client it came from; `None`
    /// clears that, and its being taken over, so it waits for a take-over again.
    pub fn set_released(&self, key: &Key, at: Option<i64>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE imported SET released_at = ?3 WHERE space_id = ?1 AND torrent = ?2",
            params![key.space, key.id, at],
        )?;
        Ok(())
    }

    /// Put an imported torrent that runs here back to waiting for a take-over: the client it
    /// came from may run it again. It was asked to stop it there when it was taken over.
    pub fn set_not_taken_over(&self, key: &Key) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE imported SET taken_over_at = NULL, there = ?3
             WHERE space_id = ?1 AND torrent = ?2",
            params![key.space, key.id, There::AskedToStop],
        )?;
        Ok(())
    }

    /// Store a torrent as it is when it is taken over.
    pub fn catch_up(&self, row: &CaughtUp) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET save_path = ?3, held_path = ?4, file_paths = ?5,
                 file_options = ?6, file_priorities = ?7, have = ?8, placements = NULL,
                 downloaded_total = ?9, uploaded_total = ?10, completed_at = ?11
             WHERE space_id = ?1 AND id = ?2",
            params![
                row.key.space,
                row.key.id,
                row.save_path,
                row.held_path,
                row.file_paths,
                row.file_options,
                row.file_priorities,
                row.have,
                to_i64(row.downloaded_total),
                to_i64(row.uploaded_total),
                row.completed
            ],
        )?;
        Ok(())
    }

    /// What was counted of a torrent, and when it completed.
    pub fn set_counted(
        &self,
        key: &Key,
        downloaded: u64,
        uploaded: u64,
        completed: Completed,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE torrents SET downloaded_total = ?3, uploaded_total = ?4, completed_at = ?5
             WHERE space_id = ?1 AND id = ?2",
            params![
                key.space,
                key.id,
                to_i64(downloaded),
                to_i64(uploaded),
                completed
            ],
        )?;
        Ok(())
    }

    /// Record what the client these imported torrents came from does with them.
    pub fn set_there(&mut self, keys: &[Key], there: There) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("UPDATE imported SET there = ?3 WHERE space_id = ?1 AND torrent = ?2")?;
            for key in keys {
                stmt.execute(params![key.space, key.id, there])?;
            }
        }
        tx.commit()
    }

    /// Every imported torrent.
    pub fn imported(&self) -> rusqlite::Result<Vec<ImportedRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT space_id, torrent, source, imported_at, taken_over_at, source_id, leftover,
                 released_at, client, there, choices, machine
             FROM imported",
        )?;
        stmt.query_map([], imported_row)?.collect()
    }

    /// One imported torrent's record, if it was imported.
    pub fn imported_one(&self, key: &Key) -> rusqlite::Result<Option<ImportedRow>> {
        self.conn
            .query_row(
                "SELECT space_id, torrent, source, imported_at, taken_over_at, source_id,
                     leftover, released_at, client, there, choices, machine
                 FROM imported WHERE space_id = ?1 AND torrent = ?2",
                params![key.space, key.id],
                imported_row,
            )
            .optional()
    }

    /// Record that `by` (in the same space) holds every file of `torrent`.
    pub fn set_superseded(&self, torrent: &Key, by: &str, update: bool) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO superseded (space_id, torrent, by_torrent, is_update)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(space_id, torrent) DO UPDATE
             SET by_torrent = excluded.by_torrent, is_update = excluded.is_update",
            params![torrent.space, torrent.id, by, update],
        )?;
        Ok(())
    }

    /// Superseded torrents, what superseded each, and whether that is a newer version.
    pub fn superseded(&self) -> rusqlite::Result<Vec<(Key, String, bool)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_id, torrent, by_torrent, is_update FROM superseded")?;
        stmt.query_map([], |r| {
            Ok((
                Key::new(r.get(0)?, r.get::<_, String>(1)?),
                r.get(2)?,
                r.get(3)?,
            ))
        })?
        .collect()
    }

    // ----- saved filters --------------------------------------------------------------

    /// One user's saved filters in a space, by name.
    pub fn saved_filters(&self, space: SpaceId, user: &str) -> rusqlite::Result<Vec<SavedFilter>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, filters FROM saved_filters
             WHERE space_id = ?1 AND user_id = ?2 ORDER BY name COLLATE NOCASE, id",
        )?;
        stmt.query_map(params![space, user], |r| {
            Ok(SavedFilter {
                id: r.get(0)?,
                name: r.get(1)?,
                filters: serde_json::from_str(&r.get::<_, String>(2)?).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        2,
                        rusqlite::types::Type::Text,
                        e.into(),
                    )
                })?,
            })
        })?
        .collect()
    }

    /// Save one; returns its id.
    pub fn insert_saved_filter(
        &self,
        space: SpaceId,
        user: &str,
        name: &str,
        filters: &TorrentFilters,
    ) -> rusqlite::Result<i64> {
        let json = serde_json::to_string(filters).expect("filters serialize");
        self.conn.execute(
            "INSERT INTO saved_filters (space_id, user_id, name, filters)
             VALUES (?1, ?2, ?3, ?4)",
            params![space, user, name, json],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Change one of this user's in this space; `false` when there is no such one.
    pub fn update_saved_filter(
        &self,
        space: SpaceId,
        user: &str,
        saved: &SavedFilter,
    ) -> rusqlite::Result<bool> {
        let json = serde_json::to_string(&saved.filters).expect("filters serialize");
        Ok(self.conn.execute(
            "UPDATE saved_filters SET name = ?4, filters = ?5
             WHERE id = ?1 AND space_id = ?2 AND user_id = ?3",
            params![saved.id, space, user, saved.name, json],
        )? == 1)
    }

    /// Delete one of this user's in this space; `false` when there is no such one.
    pub fn delete_saved_filter(
        &self,
        space: SpaceId,
        user: &str,
        id: i64,
    ) -> rusqlite::Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM saved_filters WHERE id = ?1 AND space_id = ?2 AND user_id = ?3",
            params![id, space, user],
        )? == 1)
    }

    /// Forget a deleted user's, in every space.
    pub fn delete_users_filters(&self, user: &str) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM saved_filters WHERE user_id = ?1", [user])?;
        Ok(())
    }

    // ----- spaces ---------------------------------------------------------------------

    /// Every space, by id. Settings that don't parse read as the defaults.
    /// Settings that don't parse are the defaults, except for the network interfaces: losing
    /// those would send the space's traffic out another way, so not knowing them is an error.
    pub fn spaces(&self) -> rusqlite::Result<Vec<Space>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, slug, name, description, settings FROM spaces ORDER BY id")?;
        stmt.query_map([], |r| {
            let settings: String = r.get(4)?;
            Ok(Space {
                id: r.get(0)?,
                slug: r.get(1)?,
                name: r.get(2)?,
                description: r.get(3)?,
                settings: space_settings(&settings).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        format!(
                            "a space's settings can't be read, so the network interfaces to use \
                             aren't known: {e}"
                        )
                        .into(),
                    )
                })?,
            })
        })?
        .collect()
    }

    /// Create a space; returns its id.
    pub fn insert_space(
        &self,
        slug: &str,
        name: &str,
        description: &str,
        settings: &SpaceSettings,
        now: i64,
    ) -> rusqlite::Result<SpaceId> {
        let json = serde_json::to_string(settings).expect("space settings serialize");
        self.conn.execute(
            "INSERT INTO spaces (slug, name, description, settings, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![slug, name, description, json, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_space(
        &self,
        id: SpaceId,
        name: &str,
        description: &str,
        settings: &SpaceSettings,
    ) -> rusqlite::Result<bool> {
        let json = serde_json::to_string(settings).expect("space settings serialize");
        Ok(self.conn.execute(
            "UPDATE spaces SET name = ?2, description = ?3, settings = ?4 WHERE id = ?1",
            params![id, name, description, json],
        )? == 1)
    }

    /// Delete an empty space. Refused (`Ok(false)`) while it holds torrents.
    pub fn delete_space(&self, id: SpaceId) -> rusqlite::Result<bool> {
        let used: i64 = self.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM torrents WHERE space_id = ?1)
                 + (SELECT COUNT(*) FROM downloads WHERE space_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if used > 0 {
            return Ok(false);
        }
        for table in ["followed_torrents", "followed_take_overs"] {
            self.conn.execute(
                &format!(
                    "DELETE FROM {table} WHERE follow_id IN
                         (SELECT id FROM followed_clients WHERE space_id = ?1)"
                ),
                [id],
            )?;
        }
        // Ids are used again.
        for table in [
            "transfer_totals",
            "transfer_history",
            "server_logins",
            "followed_clients",
        ] {
            self.conn
                .execute(&format!("DELETE FROM {table} WHERE space_id = ?1"), [id])?;
        }
        Ok(self
            .conn
            .execute("DELETE FROM spaces WHERE id = ?1", [id])?
            == 1)
    }

    pub fn set_fingerprint(
        &self,
        path: &str,
        fp: &crate::fingerprint::Fingerprint,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO fingerprints (path, size, mtime_ns, pieces_root, sha256, computed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET size = excluded.size,
                 mtime_ns = excluded.mtime_ns, pieces_root = excluded.pieces_root,
                 sha256 = excluded.sha256, computed_at = excluded.computed_at",
            params![
                path,
                i64::try_from(fp.size).unwrap_or(i64::MAX),
                fp.mtime_ns,
                fp.pieces_root.as_bytes().as_slice(),
                fp.sha256.as_slice(),
                crate::fingerprint::now_secs(),
            ],
        )?;
        Ok(())
    }

    // ----- file reuse -----------------------------------------------------------------

    /// Record reused bytes of a file. A file already recorded keeps its source and method
    /// and adds the bytes (a bookend after a link, say).
    pub fn add_reuse(&mut self, rows: &[ReuseRow]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        for r in rows {
            tx.execute(
                "INSERT INTO file_reuse (torrent, file, source, source_name, method, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(torrent, file) DO UPDATE SET bytes = bytes + excluded.bytes",
                params![
                    r.torrent,
                    i64::try_from(r.file).unwrap_or(i64::MAX),
                    r.source,
                    r.source_name,
                    r.method,
                    i64::try_from(r.bytes).unwrap_or(i64::MAX),
                ],
            )?;
        }
        tx.commit()
    }

    /// Every file reuse record. Malformed rows are skipped.
    pub fn reuse(&self) -> rusqlite::Result<Vec<ReuseRow>> {
        let mut stmt = self
            .conn
            .prepare("SELECT torrent, file, source, source_name, method, bytes FROM file_reuse")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        Ok(rows
            .filter_map(Result::ok)
            .filter_map(|(torrent, file, source, source_name, method, bytes)| {
                Some(ReuseRow {
                    torrent,
                    file: usize::try_from(file).ok()?,
                    source,
                    source_name,
                    method: u8::try_from(method).ok()?,
                    bytes: u64::try_from(bytes).ok()?,
                })
            })
            .collect())
    }

    /// Forget a torrent's reuse records (when its last entry is removed).
    pub fn delete_reuse(&self, torrent: &str) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM file_reuse WHERE torrent = ?1", [torrent])?;
        Ok(())
    }

    /// Every stored fingerprint. Malformed rows are skipped.
    pub fn fingerprints(&self) -> rusqlite::Result<Vec<(String, crate::fingerprint::Fingerprint)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, size, mtime_ns, pieces_root, sha256 FROM fingerprints")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, Vec<u8>>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (path, size, mtime_ns, root, sha) = row?;
            let (Ok(root), Ok(sha256), Ok(size)) = (
                <[u8; 32]>::try_from(root.as_slice()),
                <[u8; 32]>::try_from(sha.as_slice()),
                u64::try_from(size),
            ) else {
                continue;
            };
            out.push((
                path,
                crate::fingerprint::Fingerprint {
                    size,
                    mtime_ns,
                    pieces_root: apitorrent_metainfo::Sha256Hash(root),
                    sha256,
                },
            ));
        }
        Ok(out)
    }

    pub fn delete_fingerprints(&mut self, paths: &[String]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        for p in paths {
            tx.execute("DELETE FROM fingerprints WHERE path = ?1", [p])?;
        }
        tx.commit()
    }

    /// Every torrent's seeding state. Rows whose limits don't parse keep no limits.
    pub fn seed_states(&self) -> rusqlite::Result<Vec<(Key, crate::seeding::SeedState)>> {
        let mut stmt = self.conn.prepare(
            "SELECT torrent, seed_secs, limits, reached, space_id, idle_secs FROM seeding",
        )?;
        stmt.query_map([], |r| {
            let limits: Option<String> = r.get(2)?;
            Ok((
                Key::new(r.get(4)?, r.get::<_, String>(0)?),
                crate::seeding::SeedState {
                    seed_ms: u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0) * 1000,
                    limits: limits.and_then(|l| serde_json::from_str(&l).ok()),
                    reached: r.get::<_, i64>(3)? != 0,
                    idle_ms: u64::try_from(r.get::<_, i64>(5)?).unwrap_or(0) * 1000,
                    uploaded: None,
                },
            ))
        })?
        .collect()
    }

    /// Store seeding states, in one transaction. Torrents no longer here are skipped.
    pub fn save_seed_states(
        &mut self,
        rows: &[(Key, crate::seeding::SeedState)],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO seeding (torrent, seed_secs, limits, reached, space_id, idle_secs)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6
                 WHERE EXISTS (SELECT 1 FROM torrents WHERE id = ?1 AND space_id = ?5)
                 ON CONFLICT(space_id, torrent) DO UPDATE SET seed_secs = excluded.seed_secs,
                     limits = excluded.limits, reached = excluded.reached,
                     idle_secs = excluded.idle_secs",
            )?;
            for (key, s) in rows {
                let limits = s
                    .limits
                    .map(|l| serde_json::to_string(&l).expect("limits serialize"));
                stmt.execute(params![
                    key.id,
                    to_i64(s.seed_ms / 1000),
                    limits,
                    i64::from(s.reached),
                    key.space,
                    to_i64(s.idle_ms / 1000)
                ])?;
            }
        }
        tx.commit()
    }

    pub fn meta(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn remove_meta(&self, key: &str) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM meta WHERE key = ?1", [key])
            .map(|_| ())
    }

    /// The files in a watch folder that were dealt with and stay there (see `watch_folders`).
    pub fn watched_files(&self, folder: &str) -> rusqlite::Result<Vec<(String, Stamp)>> {
        self.conn
            .prepare("SELECT name, size, modified FROM watched_files WHERE folder = ?1")?
            .query_map([folder], |r| {
                let stamp = Stamp {
                    size: r.get::<_, i64>(1)?.unsigned_abs(),
                    modified: r.get(2)?,
                };
                Ok((r.get(0)?, stamp))
            })?
            .collect()
    }

    pub fn remember_watched_file(
        &self,
        folder: &str,
        name: &str,
        stamp: Stamp,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO watched_files (folder, name, size, modified)
             VALUES (?1, ?2, ?3, ?4)",
            params![folder, name, to_i64(stamp.size), stamp.modified],
        )?;
        Ok(())
    }

    pub fn forget_watched_file(&self, folder: &str, name: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM watched_files WHERE folder = ?1 AND name = ?2",
            params![folder, name],
        )?;
        Ok(())
    }

    /// Forget the files of every watch folder but these.
    pub fn keep_watch_folders(&self, folders: &[String]) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM watched_files WHERE folder NOT IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(folders).expect("paths serialize")],
        )?;
        Ok(())
    }
}

/// SQLite integers are signed. Byte totals never get near `i64::MAX`.
/// Tags as stored: a JSON list, or NULL for none.
fn tags_json(tags: &[String]) -> Option<String> {
    (!tags.is_empty()).then(|| serde_json::to_string(tags).expect("tags serialize"))
}

fn tags_from(id: &str, json: Option<String>) -> Vec<String> {
    let Some(json) = json else {
        return Vec::new();
    };
    serde_json::from_str(&json).unwrap_or_else(|e| {
        tracing::error!(torrent = %id, error = %e, "couldn't read a torrent's tags; it comes up without any");
        Vec::new()
    })
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn from_i64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn space_settings(json: &str) -> serde_json::Result<SpaceSettings> {
    #[derive(serde::Deserialize)]
    struct Stored {
        networks: Option<apitorrent_types::network::SpaceNetworks>,
    }
    let stored: Stored = serde_json::from_str(json)?;
    let settings = serde_json::from_str::<SpaceSettings>(json).unwrap_or_else(|error| {
        tracing::warn!(%error, "a space's stored settings don't parse; using defaults");
        SpaceSettings::default()
    });
    Ok(SpaceSettings {
        networks: Some(stored.networks.unwrap_or_default()),
        ..settings
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_spaces_unreadable_settings_keep_its_interfaces() {
        use apitorrent_types::network::{NetworkChoice, NetworkSettings, SpaceNetworks};
        let own = SpaceNetworks {
            own: Some(NetworkSettings {
                interfaces: vec![NetworkChoice {
                    interface: "wg0".into(),
                    ..NetworkChoice::default()
                }],
                private_on_all: false,
            }),
        };
        let networks = r#""networks": {"own": {"interfaces": [{"interface": "wg0"}]}}"#;
        let read = |json: String| super::space_settings(&json);
        // The rest doesn't parse.
        let kept = read(format!(r#"{{"maxActive": "many", {networks}}}"#)).unwrap();
        assert_eq!(kept.networks, Some(own));
        // Stored before there were any.
        let old = read(r#"{"maxActive": 3}"#.into()).unwrap();
        assert_eq!(
            (old.max_active, old.networks),
            (3, Some(SpaceNetworks::default()))
        );
        assert!(read(r#"{"networks": {"own": 7}}"#.into()).is_err());
        assert!(read("{".into()).is_err());
    }

    use super::*;

    fn row(id: &str) -> TorrentRow {
        TorrentRow {
            space: 1,
            id: id.into(),
            info_hash_v1: Some(id.into()),
            info_hash_v2: None,
            name: "name".into(),
            torrent: vec![1, 2, 3],
            save_path: "/downloads".into(),
            label: None,
            tags: Vec::new(),
            added_at: 1,
            completed: Completed::NotYet,
            paused: false,
            have: None,
            file_priorities: None,
            downloaded_total: 0,
            uploaded_total: 0,
            placements: None,
            held_path: Some("/data/held/a".into()),
            unwanted_policy: 0,
            queue_position: 0,
            download_rate: 0,
            upload_rate: 0,
            max_connections: None,
            upload_slots: None,
            network: TorrentNetwork::Internet,
            magnet: None,
            naming: 0,
            linked: None,
            file_paths: None,
            trackers: None,
        }
    }

    #[test]
    fn imported_torrents_are_recorded_taken_over_and_forgotten() {
        let mut db = Database::open_in_memory().unwrap();
        db.insert_torrent(&row("a")).unwrap();
        let a = Key::new(1, "a");
        db.set_imported(&ImportedRow {
            key: a.clone(),
            origin: ImportOrigin::here(ClientKind::Deluge, "/home/u/.config/deluge".into()),
            imported_at: 5,
            taken_over_at: None,
            source_id: None,
            leftover: true,
            released_at: None,
            there: There::Running,
            choices: None,
        })
        .unwrap();
        assert_eq!(db.imported().unwrap()[0].taken_over_at, None);
        assert!(db.imported().unwrap()[0].leftover);
        db.set_taken_over(&a, 9).unwrap();
        assert_eq!(db.imported().unwrap()[0].taken_over_at, Some(9));
        db.set_released(&a, Some(11)).unwrap();
        assert_eq!(db.imported_one(&a).unwrap().unwrap().released_at, Some(11));
        db.set_not_taken_over(&a).unwrap();
        let waiting = db.imported_one(&a).unwrap().unwrap();
        assert_eq!(waiting.taken_over_at, None);
        assert_eq!(waiting.there, There::AskedToStop);
        db.set_there(std::slice::from_ref(&a), There::Stopped)
            .unwrap();
        assert_eq!(db.imported().unwrap()[0].there, There::Stopped);
        db.remove_torrent(&a).unwrap();
        assert!(db.imported().unwrap().is_empty());
    }

    /// Imports from before the client was recorded (migration 22) were all Deluge's. A client
    /// this build doesn't know is an error, not a guess.
    #[test]
    fn older_imports_are_deluges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..20] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 20).unwrap();
            conn.execute(
                "INSERT INTO imported (space_id, torrent, source, imported_at)
                 VALUES (1, 'a', '/srv/deluge', 5)",
                [],
            )
            .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let rows = db.imported().unwrap();
        assert_eq!(
            rows[0].origin,
            ImportOrigin::here(ClientKind::Deluge, "/srv/deluge".into())
        );
        db.conn
            .execute("UPDATE imported SET client = 'another'", [])
            .unwrap();
        assert!(db.imported().is_err());
    }

    #[test]
    fn totals_start_with_the_torrents_that_are_here() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..32] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 32).unwrap();
            conn.execute_batch(
                "INSERT INTO spaces (slug, name, created_at) VALUES ('tv', 'TV', 1);
                 INSERT INTO torrents (space_id, id, name, torrent, save_path, added_at,
                                       downloaded_total, uploaded_total)
                 VALUES (1, 'a', 'A', x'01', '/d', 1, 100, 250),
                        (1, 'b', 'B', x'01', '/d', 1, 10, 20),
                        (1, 'c', 'C', x'01', '/d', 1, 7000, 8000);
                 INSERT INTO imported (space_id, torrent, source, imported_at)
                 VALUES (1, 'c', '/srv/other', 5);",
            )
            .unwrap();
        }
        let totals = Database::open(&path).unwrap().transfer_totals().unwrap();
        let start = |down, up| transfer::Moved {
            downloaded: down,
            uploaded: up,
        };
        // Not what the imported one brought along.
        for (space, moved) in [(0, start(110, 270)), (1, start(110, 270)), (2, start(0, 0))] {
            let row = totals[&space];
            assert_eq!((row.moved, row.start), (moved, moved), "space {space}");
            assert!(row.since > 1_700_000_000_000);
        }
        assert_eq!(totals.len(), 3);
    }

    /// Torrents from before there was a choice (migration 37) stay on the ordinary network, and
    /// the choice is kept.
    #[test]
    fn older_torrents_are_on_the_ordinary_network() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let conn = Connection::open(&path).unwrap();
            let adds = |sql: &&str| sql.contains("ADD COLUMN network");
            let before = MIGRATIONS.iter().position(adds).unwrap();
            for sql in &MIGRATIONS[..before] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", i64::try_from(before).unwrap())
                .unwrap();
            conn.execute(
                "INSERT INTO torrents (space_id, id, name, torrent, save_path, added_at)
                 VALUES (1, 'a', 'A', x'01', '/d', 1)",
                [],
            )
            .unwrap();
        }
        let network = |db: &Database| db.torrents().unwrap()[0].network;
        let db = Database::open(&path).unwrap();
        assert_eq!(network(&db), TorrentNetwork::Internet);
        for choice in [TorrentNetwork::I2p, TorrentNetwork::Both] {
            db.set_network(&Key::new(1, "a"), choice).unwrap();
            assert_eq!(network(&db), choice);
        }
    }

    /// Whoever saw a torrent on the ordinary network could link our I2P address for it to us,
    /// so it is remembered for as long as some space has the torrent.
    #[test]
    fn having_been_on_the_ordinary_network_is_kept() {
        use TorrentNetwork::{Both, I2p, Internet};
        let db = Database::open_in_memory().unwrap();
        db.conn
            .execute_batch("INSERT INTO spaces (slug, name, created_at) VALUES ('tv', 'TV', 1);")
            .unwrap();
        let hash = |id: &str| id.repeat(40);
        let add = |space, id: &str, network| {
            db.insert_torrent(&TorrentRow {
                space,
                network,
                info_hash_v1: Some(hash(id)),
                ..row(id)
            })
            .unwrap();
            Key::new(space, id)
        };
        let seen = || {
            let seen = db.seen_on_internet().unwrap().into_iter();
            let mut ids: Vec<_> = seen
                .map(|h| h.get_v1().unwrap().to_hex()[..1].to_owned())
                .collect();
            ids.sort();
            ids
        };
        let (a, b) = (add(1, "a", I2p), add(1, "b", Both));
        assert_eq!(seen(), ["b"]);
        // Moved, and moved again.
        db.set_network(&a, I2p).unwrap();
        db.set_network(&b, I2p).unwrap();
        db.set_network(&b, I2p).unwrap();
        assert_eq!(seen(), ["b"]);
        assert!(db.torrents().unwrap().iter().all(|t| t.network == I2p));
        // Another space has it too, for a while.
        let other = add(2, "a", Internet);
        db.remove_torrent(&other).unwrap();
        assert_eq!(seen(), ["a", "b"]);
        // A hybrid torrent, and a link that names one of its hashes.
        db.insert_torrent(&TorrentRow {
            network: I2p,
            info_hash_v1: Some(hash("c")),
            info_hash_v2: Some("d".repeat(64)),
            ..row("d")
        })
        .unwrap();
        assert_eq!(seen(), ["a", "b"]);
        add(2, "c", Internet);
        assert_eq!(seen(), ["a", "b", "c", "c"]);
    }

    #[test]
    fn an_entrys_own_trackers_are_kept() {
        let db = Database::open_in_memory().unwrap();
        db.insert_torrent(&row("a")).unwrap();
        let a = Key::new(1, "a");
        db.set_trackers(&a, Some(r#"[["udp://t:1"]]"#)).unwrap();
        assert_eq!(
            db.torrents().unwrap()[0].trackers.as_deref(),
            Some(r#"[["udp://t:1"]]"#)
        );
        db.set_trackers(&a, None).unwrap();
        assert_eq!(db.torrents().unwrap()[0].trackers, None);
    }

    #[test]
    fn crud_and_resume() {
        let mut db = Database::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len());
        db.insert_torrent(&row("a")).unwrap();
        db.insert_torrent(&row("b")).unwrap();
        assert!(db.insert_torrent(&row("a")).is_err(), "ids are unique");
        let (a, b) = (Key::new(1, "a"), Key::new(1, "b"));
        assert!(db.contains(&a).unwrap());

        db.save_resume(&[ResumeRow {
            key: a.clone(),
            have: vec![0xff],
            placements: vec![0, 2],
            linked: Vec::new(),
            downloaded_total: 10,
            uploaded_total: 20,
        }])
        .unwrap();
        db.set_unwanted_policy(&b, 1).unwrap();
        db.set_queue_positions(&[(a.clone(), 5), (b.clone(), 2)])
            .unwrap();
        db.set_limits(&a, 1000, 2000, Some(30), Some(4)).unwrap();
        db.set_paused(&b, true).unwrap();
        db.set_label(&b, Some("linux")).unwrap();
        db.set_tags(&b, &["hd".into(), "old".into()]).unwrap();
        let rows = db.torrents().unwrap();
        assert_eq!(rows[1].have.as_deref(), Some(&[0xff][..]));
        assert_eq!((rows[1].downloaded_total, rows[1].uploaded_total), (10, 20));
        // Rows come back in queue order: b (2) before a (5).
        assert_eq!(rows[0].id, "b");
        assert_eq!(rows[1].placements.as_deref(), Some(&[0, 2][..]));
        assert_eq!(rows[1].held_path.as_deref(), Some("/data/held/a"));
        assert_eq!(rows[0].unwanted_policy, 1);
        assert_eq!(
            (
                rows[1].download_rate,
                rows[1].upload_rate,
                rows[1].max_connections,
                rows[1].upload_slots
            ),
            (1000, 2000, Some(30), Some(4))
        );
        assert!(rows[0].paused);
        assert_eq!(rows[0].label.as_deref(), Some("linux"));
        assert_eq!(rows[0].tags, ["hd", "old"]);
        assert!(rows[1].tags.is_empty());
        db.set_tags(&b, &[]).unwrap();
        assert!(db.torrents().unwrap()[0].tags.is_empty());

        db.remove_torrent(&a).unwrap();
        assert_eq!(db.torrents().unwrap().len(), 1);

        db.set_meta("k", "v1").unwrap();
        db.set_meta("k", "v2").unwrap();
        assert_eq!(db.meta("k").unwrap().as_deref(), Some("v2"));
    }

    /// Saving again what is there already writes no row, whichever column could differ.
    #[test]
    fn resume_state_that_is_the_same_is_not_written() {
        let mut db = Database::open_in_memory().unwrap();
        db.insert_torrent(&row("a")).unwrap();
        let written = |db: &mut Database, row: &ResumeRow| {
            let count = |db: &Database| -> i64 {
                db.conn
                    .query_row("SELECT total_changes()", [], |r| r.get(0))
                    .unwrap()
            };
            let before = count(db);
            db.save_resume(std::slice::from_ref(row)).unwrap();
            count(db) - before
        };
        let mut row = ResumeRow {
            key: Key::new(1, "a"),
            have: vec![0xf0],
            placements: Vec::new(),
            linked: Vec::new(),
            downloaded_total: 10,
            uploaded_total: 20,
        };
        assert_eq!(written(&mut db, &row), 1);
        assert_eq!(written(&mut db, &row), 0, "empty columns are the same too");
        row.have = vec![0xff];
        assert_eq!(written(&mut db, &row), 1);
        row.placements = vec![0, 2];
        assert_eq!(written(&mut db, &row), 1);
        row.linked = vec![1];
        assert_eq!(written(&mut db, &row), 1);
        row.downloaded_total = 11;
        assert_eq!(written(&mut db, &row), 1);
        row.uploaded_total = 21;
        assert_eq!(written(&mut db, &row), 1);
        assert_eq!(written(&mut db, &row), 0);
        row.placements = Vec::new();
        assert_eq!(written(&mut db, &row), 1, "a column can become empty again");
        let saved = db.torrents().unwrap().remove(0);
        assert_eq!(saved.have.as_deref(), Some(&[0xff][..]));
        assert_eq!(saved.placements, None);
        assert_eq!((saved.downloaded_total, saved.uploaded_total), (11, 21));
    }

    #[test]
    fn one_torrent_in_two_spaces() {
        let mut db = Database::open_in_memory().unwrap();
        let spaces = db.spaces().unwrap();
        assert_eq!(spaces.len(), 1);
        assert_eq!((spaces[0].id, spaces[0].slug.as_str()), (1, "default"));
        let tv = db
            .insert_space("tv", "TV", "", &SpaceSettings::default(), 5)
            .unwrap();
        assert!(
            db.insert_space("tv", "Again", "", &SpaceSettings::default(), 5)
                .is_err(),
            "slugs are unique"
        );
        db.insert_torrent(&row("a")).unwrap();
        db.insert_torrent(&TorrentRow {
            space: tv,
            save_path: "/tv".into(),
            ..row("a")
        })
        .unwrap();
        db.save_seed_states(&[(Key::new(tv, "a"), crate::seeding::SeedState::default())])
            .unwrap();
        assert!(!db.delete_space(tv).unwrap(), "a space with torrents stays");
        db.set_label(&Key::new(tv, "a"), Some("shows")).unwrap();
        let rows = db.torrents().unwrap();
        assert_eq!(rows.len(), 2);
        let theirs = rows.iter().find(|r| r.space == tv).unwrap();
        assert_eq!(theirs.label.as_deref(), Some("shows"));
        assert!(rows.iter().find(|r| r.space == 1).unwrap().label.is_none());
        db.remove_torrent(&Key::new(tv, "a")).unwrap();
        assert!(db.seed_states().unwrap().is_empty(), "seeding rows cascade");
        assert!(db.contains(&Key::new(1, "a")).unwrap());
        assert!(db.delete_space(tv).unwrap());
    }

    /// Reuse records add up per file, keep their first source and method, and go with
    /// their torrent.
    #[test]
    fn reuse_records_add_up() {
        let mut db = Database::open_in_memory().unwrap();
        let row = |torrent: &str, file, method, bytes| ReuseRow {
            torrent: torrent.into(),
            file,
            source: "src".into(),
            source_name: "Source".into(),
            method,
            bytes,
        };
        db.add_reuse(&[row("a", 0, 0, 100), row("a", 1, 3, 5), row("b", 0, 1, 7)])
            .unwrap();
        db.add_reuse(&[row("a", 0, 3, 20)]).unwrap();
        let mut rows = db.reuse().unwrap();
        rows.sort_by(|x, y| (&x.torrent, x.file).cmp(&(&y.torrent, y.file)));
        assert_eq!(rows[0], row("a", 0, 0, 120), "a bookend after a hard link");
        assert_eq!(rows.len(), 3);
        db.delete_reuse("a").unwrap();
        assert_eq!(db.reuse().unwrap(), [row("b", 0, 1, 7)]);
    }

    #[test]
    fn completion_dates_are_kept_and_only_unknown_ones_filled() {
        let mut db = Database::open_in_memory().unwrap();
        for (id, completed) in [
            ("not", Completed::NotYet),
            ("old", Completed::Unknown),
            ("redated", Completed::Unknown),
            ("known", Completed::At(50)),
        ] {
            db.insert_torrent(&TorrentRow {
                completed,
                added_at: if id == "redated" { 90 } else { 10 },
                ..row(id)
            })
            .unwrap();
        }
        let key = |id: &str| Key::new(1, id);
        let all = ["not", "old", "redated", "known"].map(|id| (key(id), 40));
        assert_eq!(db.fill_completed(&all).unwrap(), 1);
        let get = |db: &Database, id: &str| {
            let rows = db.torrents().unwrap();
            rows.iter().find(|r| r.id == id).unwrap().completed
        };
        assert_eq!(get(&db, "not"), Completed::NotYet);
        assert_eq!(get(&db, "old"), Completed::At(40));
        assert_eq!(get(&db, "redated"), Completed::Unknown);
        assert_eq!(get(&db, "known"), Completed::At(50));

        db.set_completed(&[
            (key("not"), Completed::At(60)),
            (key("redated"), Completed::NotYet),
        ])
        .unwrap();
        assert_eq!(get(&db, "not"), Completed::At(60));
        assert_eq!(get(&db, "redated"), Completed::NotYet);
    }

    /// A database from before spaces: everything lands in `default`, seeding rows and all.
    #[test]
    fn upgrading_puts_everything_in_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            for sql in &MIGRATIONS[..9] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 9).unwrap();
            conn.execute(
                "INSERT INTO torrents (id, name, torrent, save_path, added_at, label)
                 VALUES ('a', 'A', x'01', '/d', 1, 'linux')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO seeding (torrent, seed_secs, reached) VALUES ('a', 60, 1)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO superseded (torrent, by_torrent) VALUES ('a', 'b')",
                [],
            )
            .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let rows = db.torrents().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].space, rows[0].id.as_str()), (1, "a"));
        assert_eq!(rows[0].label.as_deref(), Some("linux"));
        assert!(rows[0].tags.is_empty(), "a label stays a label");
        assert_eq!(rows[0].completed, Completed::Unknown);
        let seeding = db.seed_states().unwrap();
        assert_eq!(seeding.len(), 1);
        assert_eq!(seeding[0].0, Key::new(1, "a"));
        assert_eq!(seeding[0].1.seed_ms, 60_000);
        assert_eq!(
            db.superseded().unwrap(),
            [(Key::new(1, "a"), "b".to_owned(), false)]
        );
        assert_eq!(db.spaces().unwrap()[0].slug, "default");
    }

    #[test]
    fn reopening_keeps_data_and_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        Database::open(&path)
            .unwrap()
            .insert_torrent(&row("a"))
            .unwrap();
        let db = Database::open(&path).unwrap();
        assert_eq!(db.torrents().unwrap().len(), 1);
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len());
    }
}
