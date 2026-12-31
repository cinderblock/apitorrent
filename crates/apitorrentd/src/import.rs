//! `apitorrentd import <client>`: bring another client's torrents into a space, without the
//! daemon running. The torrents are written to the database and start on the daemon's next
//! start; `--dry-run` only prints what would happen. The report is plain text, made to be
//! copied out of a terminal.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};

use crate::move_here::{FromArgs, What};

#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    /// Import a Deluge 2 installation's torrents (see `docs/architecture.md`).
    Deluge(ImportArgs),
    /// Import a qBittorrent installation's torrents.
    Qbittorrent(ImportArgs),
    /// Import a Transmission installation's torrents.
    Transmission(ImportArgs),
    /// Import an rTorrent installation's torrents, with ruTorrent's labels.
    Rtorrent(ImportArgs),
    /// Import a µTorrent installation's torrents.
    Utorrent(ImportArgs),
    /// Import a BitTorrent installation's torrents.
    Bittorrent(ImportArgs),
    /// Import a BiglyBT installation's torrents.
    Biglybt(ImportArgs),
    /// Import a Vuze (Azureus) installation's torrents.
    Vuze(ImportArgs),
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The client's config directory (for Deluge, the one holding `state/`:
    /// `~/.config/deluge`; for qBittorrent, the one holding `qBittorrent.conf`, or its
    /// `--profile` folder; for Transmission, the one holding `settings.json` and
    /// `torrents/`; for rTorrent, its session folder or the one holding `.rtorrent.rc`;
    /// for µTorrent and BitTorrent, the one holding `resume.dat`; for BiglyBT and Vuze, the
    /// one holding `downloads.config`).
    #[arg(long)]
    config: PathBuf,
    /// The space to import into; it is created if it doesn't exist.
    #[arg(long, default_value = "default")]
    space: String,
    /// Print what would be imported, and change nothing.
    #[arg(long)]
    dry_run: bool,
    /// Rewrite save paths starting with FROM to start with TO instead (the client ran with its
    /// downloads mounted elsewhere). Repeatable: `--map /downloads=/srv/torrents`.
    #[arg(long = "map", value_name = "FROM=TO")]
    map: Vec<String>,
    /// Also take all of the client's speed, connection, queue and seed limits
    /// (into the space's settings, or the instance's for `default`), and its proxy (for
    /// `default`).
    #[arg(long)]
    settings: bool,
    /// Take one of the client's settings. Repeatable.
    #[arg(long = "setting", value_enum, value_name = "NAME")]
    setting: Vec<SettingName>,
    /// Add everything paused, whatever its state there.
    #[arg(long)]
    paused: bool,
    #[command(flatten)]
    filter: FilterArgs,
    #[command(flatten)]
    options: OptionArgs,
    #[command(flatten)]
    login: LoginArgs,
    #[command(flatten)]
    from: FromArgs,
}

/// The login of the client's web interface, for one that asks for it before it stops the
/// torrents that start here.
#[derive(Debug, Args)]
struct LoginArgs {
    /// Where the client's web interface is, if not where its settings say.
    #[arg(long, value_name = "URL")]
    web_url: Option<String>,
    /// The username of the client's web interface.
    #[arg(long, value_name = "NAME", requires = "password_file")]
    username: Option<String>,
    /// A file with the password of the client's web interface on its first line. It isn't
    /// kept.
    #[arg(long, value_name = "FILE", requires = "username")]
    password_file: Option<PathBuf>,
}

impl LoginArgs {
    fn login(&self) -> Result<Option<apitorrent_types::ClientLogin>, String> {
        let password = match &self.password_file {
            Some(f) => std::fs::read_to_string(f)
                .map_err(|e| format!("reading {}: {e}", f.display()))?
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
            None => String::new(),
        };
        Ok(
            (self.web_url.is_some() || self.username.is_some()).then(|| {
                apitorrent_types::ClientLogin {
                    url: self.web_url.clone(),
                    username: self.username.clone().unwrap_or_default(),
                    password,
                }
            }),
        )
    }
}

/// One of the client's settings, for `--setting`.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum SettingName {
    DownloadRate,
    UploadRate,
    Connections,
    /// Active downloads, seeds and torrents in all.
    Slots,
    /// Don't count slow torrents against the slots (the default space only).
    SlowTorrents,
    /// When to stop seeding.
    SeedLimits,
    /// Encryption for peer connections (the default space only).
    Encryption,
    /// DHT, local peer discovery, UPnP and NAT-PMP (the default space only).
    Discovery,
    /// The proxy (the default space only).
    Proxy,
    /// Where completed torrents move to, as the space's setting for new ones.
    MoveCompleted,
}

/// What of each torrent comes over. Everything does unless a flag leaves it out.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
struct OptionArgs {
    /// Leave the labels behind.
    #[arg(long)]
    no_labels: bool,
    /// Leave the tags behind.
    #[arg(long)]
    no_tags: bool,
    /// Give torrents labelled FROM there the label TO instead (no label when TO is
    /// empty). Repeatable: `--rename-label tv=TV --rename-label junk=`.
    #[arg(long = "rename-label", value_name = "FROM=TO")]
    rename_label: Vec<String>,
    /// Queue them in the order they were added, not the client's queue order.
    #[arg(long)]
    no_queue_order: bool,
    /// Date them now, not when they were added there, and leave out when they completed.
    #[arg(long)]
    no_added_dates: bool,
    /// Start downloaded and uploaded totals and seeding time at zero.
    #[arg(long)]
    no_totals: bool,
    /// Download the files skipped there.
    #[arg(long)]
    download_skipped: bool,
    /// Use each .torrent file's own trackers, not the client's (possibly edited) lists.
    #[arg(long)]
    original_trackers: bool,
    /// Leave each torrent's own speed and connection limits behind.
    #[arg(long)]
    no_limits: bool,
    /// Leave each torrent's own seed limits behind.
    #[arg(long)]
    no_seed_limits: bool,
    /// Leave "move when complete" behind: files stay where they download.
    #[arg(long)]
    no_move_completed: bool,
    /// Leave sequential download behind: rarest pieces first, as usual.
    #[arg(long)]
    no_sequential: bool,
    /// Leave "first and last pieces first" behind.
    #[arg(long)]
    no_first_last: bool,
    /// Leave super-seeding behind.
    #[arg(long)]
    no_super_seed: bool,
}

impl ImportArgs {
    fn options(&self) -> Result<apitorrent_types::ImportOptions, String> {
        use apitorrent_types::{ImportSettingsPick, LabelRename};
        let o = &self.options;
        let mut settings = if self.settings {
            ImportSettingsPick::all()
        } else {
            ImportSettingsPick::default()
        };
        for s in &self.setting {
            match s {
                SettingName::DownloadRate => settings.download_rate = true,
                SettingName::UploadRate => settings.upload_rate = true,
                SettingName::Connections => settings.max_connections = true,
                SettingName::Slots => settings.queue_slots = true,
                SettingName::SlowTorrents => settings.ignore_slow = true,
                SettingName::SeedLimits => settings.seed_limits = true,
                SettingName::Encryption => settings.encryption = true,
                SettingName::Discovery => settings.discovery = true,
                SettingName::Proxy => settings.proxy = true,
                SettingName::MoveCompleted => settings.move_completed = true,
            }
        }
        let label_renames = o
            .rename_label
            .iter()
            .map(|r| {
                r.split_once('=')
                    .map(|(from, to)| LabelRename {
                        from: from.to_owned(),
                        to: Some(to.to_owned()).filter(|t| !t.trim().is_empty()),
                    })
                    .ok_or_else(|| format!("--rename-label takes FROM=TO, not {r:?}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(apitorrent_types::ImportOptions {
            labels: !o.no_labels,
            tags: !o.no_tags,
            label_renames,
            queue_order: !o.no_queue_order,
            added_dates: !o.no_added_dates,
            totals: !o.no_totals,
            skipped_files: !o.download_skipped,
            trackers: !o.original_trackers,
            torrent_limits: !o.no_limits,
            seed_limits: !o.no_seed_limits,
            move_completed: !o.no_move_completed,
            sequential: !o.no_sequential,
            first_last: !o.no_first_last,
            super_seed: !o.no_super_seed,
            settings,
        })
    }
}

/// Which torrents to take. Each kind of filter given must match; a repeated flag matches
/// any of its values. With none, everything is imported.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
struct FilterArgs {
    /// Only torrents with this label ("" for none). Repeatable.
    #[arg(long = "label", value_name = "LABEL")]
    labels: Vec<String>,
    /// Leave out torrents with this label. Repeatable.
    #[arg(long = "exclude-label", value_name = "LABEL")]
    exclude_labels: Vec<String>,
    /// Only torrents announcing to this tracker host or its subdomains. Repeatable.
    #[arg(long = "tracker", value_name = "HOST")]
    trackers: Vec<String>,
    /// Only torrents saved in this folder or below it (after --map). Repeatable.
    #[arg(long = "save-path", value_name = "PATH")]
    save_paths: Vec<String>,
    /// Only complete torrents.
    #[arg(long, conflicts_with = "only_incomplete")]
    only_complete: bool,
    /// Only incomplete torrents.
    #[arg(long)]
    only_incomplete: bool,
    /// Only torrents paused there.
    #[arg(long, conflicts_with = "only_active")]
    only_paused: bool,
    /// Only torrents running there.
    #[arg(long)]
    only_active: bool,
    /// Only torrents whose name contains all of these words (ignoring case).
    #[arg(long, value_name = "WORDS")]
    name: Option<String>,
    /// Exactly this torrent, by info-hash. Repeatable.
    #[arg(long = "hash", value_name = "HASH")]
    ids: Vec<String>,
}

impl FilterArgs {
    fn filter(&self) -> apitorrent_types::ImportFilter {
        let pick = |yes: bool, no: bool| match (yes, no) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        };
        apitorrent_types::ImportFilter {
            labels: self.labels.clone(),
            exclude_labels: self.exclude_labels.clone(),
            trackers: self.trackers.clone(),
            save_paths: self.save_paths.clone(),
            complete: pick(self.only_complete, self.only_incomplete),
            paused: pick(self.only_paused, self.only_active),
            name: self.name.clone(),
            ids: self.ids.clone(),
        }
    }
}

fn parts(cmd: &ImportCommand) -> (apitorrent_types::ClientKind, &ImportArgs) {
    match cmd {
        ImportCommand::Deluge(a) => (apitorrent_types::ClientKind::Deluge, a),
        ImportCommand::Qbittorrent(a) => (apitorrent_types::ClientKind::Qbittorrent, a),
        ImportCommand::Transmission(a) => (apitorrent_types::ClientKind::Transmission, a),
        ImportCommand::Rtorrent(a) => (apitorrent_types::ClientKind::Rtorrent, a),
        ImportCommand::Utorrent(a) => (apitorrent_types::ClientKind::Utorrent, a),
        ImportCommand::Bittorrent(a) => (apitorrent_types::ClientKind::Bittorrent, a),
        ImportCommand::Biglybt(a) => (apitorrent_types::ClientKind::Biglybt, a),
        ImportCommand::Vuze(a) => (apitorrent_types::ClientKind::Vuze, a),
    }
}

/// Whether the client is on another machine: [`run_from`] is for those.
pub fn is_elsewhere(cmd: &ImportCommand) -> bool {
    parts(cmd).1.from.is_set()
}

/// Move torrents here from another machine; returns what to print at the end.
pub async fn run_from(cmd: &ImportCommand, core: &apitorrent_core::Core) -> Result<String, String> {
    let (client, a) = parts(cmd);
    let what = What {
        client,
        config_dir: a.config.to_string_lossy().into_owned(),
        space: a.space.clone(),
        filter: a.filter.filter(),
        options: a.options()?,
        login: a.login.login()?,
    };
    a.from.run(core, what).await
}

/// Run an import command; returns the report to print.
pub fn run(cmd: &ImportCommand, data_dir: &Path, download_dir: &Path) -> Result<String, String> {
    let (client, a) = parts(cmd);
    let map = a
        .map
        .iter()
        .map(|m| {
            m.split_once('=')
                .map(|(f, t)| (f.to_owned(), t.to_owned()))
                .ok_or_else(|| format!("--map takes FROM=TO, not {m:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    apitorrent_core::client_import::run_offline(
        data_dir,
        download_dir,
        &apitorrent_core::client_import::OfflineImport {
            client,
            config_dir: a.config.clone(),
            space: a.space.clone(),
            dry_run: a.dry_run,
            map,
            paused: a.paused,
            filter: a.filter.filter(),
            options: a.options()?,
            login: a.login.login()?,
        },
    )
    .map_err(|e| e.to_string())
}
