//! `apitorrentd`: the headless apitorrent daemon. Under the name `apitorrent` it is the command
//! that controls one (`apitorrent-cli`).

mod bundled;
mod health;
mod import;
mod move_here;
mod plugins;
mod ready;
mod register;
mod removed;
mod tls;
mod update;

use apitorrent_text::Text;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use tracing_subscriber::EnvFilter;
use url::Url;

use apitorrent_auth::{Auth, AuthConfig, Clock, PasswordMode, SetupToken, SystemClock};
use apitorrent_core::programs::{Program, Programs};
use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_server::{AuthMode, Leaving, Listen, Server, ServerConfig, TrustedProxies, WebUi};

/// Counts Rust's live allocations, for the status bar's memory breakdown.
#[global_allocator]
static ALLOC: apitorrent_memory::Counting = apitorrent_memory::Counting;

/// The default API port. Chosen to avoid the ports of Deluge (8112), Transmission (9091),
/// qBittorrent (8080) and the *arr apps.
const DEFAULT_API: &str = "127.0.0.1:8742";

/// Message stream encryption for peer connections.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum EncryptionArg {
    /// Plain BitTorrent only.
    Disabled,
    /// Try encryption first and fall back to plain BitTorrent; accept both.
    Enabled,
    /// Like `enabled`, but when the peer offers both, only obfuscate the handshake and
    /// leave the payload unencrypted (saves CPU).
    PreferPlaintext,
    /// Encrypted connections only. Many peers can't connect.
    Required,
}

impl From<EncryptionArg> for apitorrent_mse::Policy {
    fn from(e: EncryptionArg) -> Self {
        use apitorrent_mse::{Policy, Preference};
        match e {
            EncryptionArg::Disabled => Policy::Disabled,
            EncryptionArg::Enabled => Policy::Enabled(Preference::Rc4),
            EncryptionArg::PreferPlaintext => Policy::Enabled(Preference::Plaintext),
            EncryptionArg::Required => Policy::Required,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PasswordArg {
    /// Passkeys only.
    Off,
    /// A password alone may sign in (for browsers or hosts without passkeys).
    Fallback,
    /// Users who set a password must enter it after their passkey.
    SecondFactor,
}

impl From<PasswordArg> for PasswordMode {
    fn from(p: PasswordArg) -> Self {
        match p {
            PasswordArg::Off => Self::Off,
            PasswordArg::Fallback => Self::Fallback,
            PasswordArg::SecondFactor => Self::SecondFactor,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Install the latest published release, if it is newer and signed with apitorrent's
    /// update key. The running daemon keeps the old version until it restarts.
    Update(update::UpdateArgs),
    /// Bring torrents in from another client, with the daemon stopped. They start on its
    /// next start.
    #[command(subcommand)]
    Import(Box<import::ImportCommand>),
    /// Print a one-use token, valid ten minutes, that registers the desktop app as a
    /// user's device without a browser. Run it on the server as the daemon's user.
    RegisterDevice(register::RegisterArgs),
    /// Exit 0 if the running daemon answers `GET /health` on its API address (the same
    /// settings as the daemon), else 1. For container health checks.
    Healthcheck,
    /// Say whether nobody is watching or downloading a file from the running daemon, so that a
    /// script can replace and restart it: exit 0 if nobody has for ten minutes, 3 if not yet,
    /// and 1 if it can't tell. Run it with the daemon's settings, as a user who can read its
    /// data directory. `BitTorrent` peers don't count.
    ReadyToRestart(ready::ReadyArgs),
}

#[derive(Debug, Parser)]
#[command(version, about = "The apitorrent daemon")]
#[allow(clippy::struct_excessive_bools)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    /// Where the database and state live. Defaults to the platform's app data directory.
    #[arg(long, env = "APITORRENT_DATA_DIR", global = true)]
    data_dir: Option<PathBuf>,

    /// The default directory for downloads. Defaults to `<Downloads>/apitorrent`.
    #[arg(long, env = "APITORRENT_DOWNLOAD_DIR", global = true)]
    download_dir: Option<PathBuf>,

    /// Where the HTTP API and web UI listen: addresses (`127.0.0.1:8742`) or network
    /// interfaces (`wg0:8742`, on each address it has, also when it comes up later), separated
    /// by commas. Beyond this machine it needs built-in TLS (see --tls-cert,
    /// --tls-self-signed, --acme-domain), --trusted-proxy (a TLS reverse proxy in front) or
    /// --allow-insecure-lan. Network interfaces chosen in the settings replace these; this
    /// machine can then still reach it at 127.0.0.1, with the port of the first one here.
    #[arg(
        long,
        env = "APITORRENT_API",
        value_delimiter = ',',
        default_value = DEFAULT_API
    )]
    api: Vec<Listen>,

    /// Addresses for incoming BitTorrent connections (TCP, and UDP for uTP), separated by
    /// commas; all with the same port. The default takes IPv4 and IPv6 on every interface.
    /// Port 0 uses the port in the settings, which is picked at random from a high range on
    /// the first start and then kept, so it can't clash with another client's usual 6881.
    #[arg(
        long,
        env = "APITORRENT_PEER_LISTEN",
        value_delimiter = ',',
        default_value = "0.0.0.0:0,[::]:0"
    )]
    peer_listen: Vec<SocketAddr>,

    /// An IP blocklist to load at start (P2P, DAT or CIDR lines; plain, gzipped or zipped).
    /// It stays in force beside the one in the settings, which can also be a URL and is
    /// refreshed while running.
    #[arg(long, env = "APITORRENT_BLOCKLIST")]
    blocklist: Option<PathBuf>,

    /// A program to run when a download is added: its full path, or a
    /// JSON list of the path and arguments, such as `["/usr/bin/python3", "/opt/added.py"]`.
    /// It is started directly, not through a shell, and reads about the download from
    /// environment variables: `APITORRENT_EVENT` (`added` or `finished`), `APITORRENT_KIND`
    /// (`torrent`, `file` for one from a link, or `usenet`), `APITORRENT_SPACE`, and for every kind `APITORRENT_TORRENT_ID`, `_NAME`, `_SAVE_PATH`, `_LABEL`, `_SIZE`, `_INFO_HASH_V1`
    /// and `_INFO_HASH_V2`. The name is whatever its maker chose: quote it in scripts. The web
    /// UI and the API show this, but can't set it.
    #[arg(long, env = "APITORRENT_ON_ADDED", value_name = "PROGRAM")]
    on_added: Option<String>,

    /// A program to run when a torrent or a file from a link is complete; like `--on-added`.
    #[arg(long, env = "APITORRENT_ON_FINISHED", value_name = "PROGRAM")]
    on_finished: Option<String>,

    /// Turn off local service discovery (finding peers on the LAN by multicast).
    #[arg(long, env = "APITORRENT_NO_LSD")]
    no_lsd: bool,

    /// Turn off the DHT (finding peers without trackers).
    #[arg(long, env = "APITORRENT_NO_DHT")]
    no_dht: bool,

    /// The UDP port for the DHT. It is separate from the peer port, whose UDP side is for
    /// uTP; peers learn it from our PORT messages. 0 (the default) picks one and keeps it,
    /// like the peer port.
    #[arg(long, env = "APITORRENT_DHT_PORT", default_value_t = 0)]
    dht_port: u16,

    /// Turn off uTP (BitTorrent over UDP on the peer port). Peers then connect over TCP only.
    #[arg(long, env = "APITORRENT_NO_UTP")]
    no_utp: bool,

    /// Try TCP before uTP for outgoing connections (uTP is tried first by default, since it
    /// yields to other traffic on the network).
    #[arg(long, env = "APITORRENT_PREFER_TCP")]
    prefer_tcp: bool,

    /// Switch a peer's download from uTP to TCP when uTP appears to limit it. This can be faster
    /// on an otherwise idle fast connection, but takes more bandwidth from other traffic.
    #[arg(long, env = "APITORRENT_UTP_TO_TCP")]
    utp_to_tcp: bool,

    /// Acknowledge every this many uTP data packets. Hidden: it is only here to be measured
    /// (plans/adaptive-transport.md).
    #[arg(long, hide = true, default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=4))]
    utp_ack_every: u32,

    /// Encryption for peer connections, until it is changed in the settings (which then
    /// take precedence).
    #[arg(
        long,
        env = "APITORRENT_ENCRYPTION",
        value_enum,
        default_value = "enabled"
    )]
    encryption: EncryptionArg,

    /// Most piece data held in memory at once, in MiB, across all torrents.
    #[arg(long, env = "APITORRENT_MEMORY_LIMIT_MIB", default_value_t = 256)]
    memory_limit_mib: u64,

    /// A built web UI to serve (the `web/dist` directory), in place of the one embedded in
    /// release builds.
    #[arg(long, env = "APITORRENT_WEB_ROOT")]
    web_root: Option<PathBuf>,

    /// Extra host names the API answers to (for a reverse proxy). Repeatable.
    #[arg(
        long = "public-host",
        env = "APITORRENT_PUBLIC_HOSTS",
        value_delimiter = ','
    )]
    public_hosts: Vec<String>,

    /// The https:// URL browsers use to reach the UI, such as
    /// `https://torrents.example.com`. Its host becomes a passkey relying party and an
    /// accepted host name. On a host shared with other things, give the path too, such as
    /// `https://example.com/torrents`. Repeatable.
    #[arg(
        long = "public-url",
        env = "APITORRENT_PUBLIC_URLS",
        value_delimiter = ','
    )]
    public_urls: Vec<Url>,

    /// Reverse proxies (addresses or networks) whose X-Forwarded-For and X-Forwarded-Proto
    /// headers are believed. Repeatable.
    #[arg(
        long = "trusted-proxy",
        env = "APITORRENT_TRUSTED_PROXIES",
        value_delimiter = ','
    )]
    trusted_proxies: Vec<String>,

    /// Serve plain HTTP on a non-loopback address without a trusted proxy. Session cookies,
    /// tokens and passwords then cross the network unencrypted, and browsers won't offer
    /// passkeys on a plain-HTTP LAN address.
    #[arg(long, env = "APITORRENT_ALLOW_INSECURE_LAN")]
    allow_insecure_lan: bool,

    /// Whether passwords may be used, and how.
    #[arg(long, env = "APITORRENT_PASSWORDS", value_enum, default_value = "off")]
    passwords: PasswordArg,

    /// Sign-in sessions end after this many hours without activity.
    #[arg(long, env = "APITORRENT_SESSION_IDLE_HOURS", default_value_t = 7 * 24)]
    session_idle_hours: u64,

    /// Sign-in sessions end this many days after signing in, however active.
    #[arg(long, env = "APITORRENT_SESSION_LIFETIME_DAYS", default_value_t = 30)]
    session_lifetime_days: u64,

    /// While no user exists, also write the setup token to `<data dir>/setup-token`
    /// (readable only by the daemon's user on Unix). The file is deleted once used.
    #[arg(long, env = "APITORRENT_WRITE_SETUP_TOKEN")]
    write_setup_token: bool,

    /// Put requests for a host name in a space: `torrents-tv.example.com=tv`. Repeatable.
    /// The host must also be one the API answers to (--public-host or --public-url).
    #[arg(
        long = "space-host",
        env = "APITORRENT_SPACE_HOSTS",
        value_delimiter = ','
    )]
    space_hosts: Vec<String>,

    /// For installs a package manager keeps up to date: no daily check for new releases,
    /// no update endpoints and no update UI. `apitorrentd update --check` still reports;
    /// `apitorrentd update` refuses to install.
    #[arg(long, env = "APITORRENT_NO_UPDATE_CHECK", global = true)]
    no_update_check: bool,

    /// Don't run plugins. Installed plugins stay installed, and the plugin endpoints answer
    /// that plugins are turned off.
    #[arg(long, env = "APITORRENT_NO_PLUGINS")]
    no_plugins: bool,

    /// DEVELOPMENT ONLY: no sign-in for requests from this machine. Refused with a
    /// non-loopback --api or with --trusted-proxy. Every local program and user gets full
    /// control.
    #[arg(long)]
    insecure_no_auth_loopback: bool,

    #[command(flatten)]
    tls: tls::TlsArgs,

    #[command(flatten)]
    plugin: plugins::PluginArgs,
}

fn default_dirs() -> Option<(PathBuf, PathBuf)> {
    let project = directories::ProjectDirs::from("", "", "apitorrent")?;
    let downloads = directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| project.data_dir().join("downloads"))
        .join("apitorrent");
    Some((project.data_dir().to_path_buf(), downloads))
}

/// Ctrl-C, SIGTERM, or a restart into an installed update.
async fn shutdown_signal(updater: Option<apitorrent_update::Updater>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
        () = update::restarting(updater) => {},
    }
    tracing::info!("shutting down");
}

/// Print the setup token where only someone at the console (or reading its log) sees it.
/// The token goes in the URL fragment, which browsers never send to the server, so it
/// can't end up in an access log.
fn print_setup_token(token: &SetupToken, urls: &[String], now_ms: i64) {
    use std::fmt::Write as _;
    let minutes = ((token.expires_at - now_ms).max(0) + 59_999) / 60_000;
    let line = "=".repeat(72);
    let mut msg =
        format!("\n{line}\n apitorrent has no users yet. To create the first admin, open\n\n");
    for url in urls {
        let _ = writeln!(msg, "   {url}/setup#token={}", token.token);
    }
    let _ = write!(
        msg,
        "\n or enter this setup token on the setup page. Or, without a browser: in the \
         desktop app,\n add this server and register with it (the app makes the first \
         admin):\n\n   {}\n\n It works once and expires in {minutes} minutes; a new one is \
         printed then.\n{line}\n",
        token.token
    );
    eprintln!("{msg}");
}

/// How the engine reaches peers.
fn session(args: &Args, data_dir: &Path) -> Result<SessionConfig, String> {
    let mut session = SessionConfig {
        listen: args.peer_listen.clone(),
        memory_limit: args.memory_limit_mib.saturating_mul(1024 * 1024),
        lsd: (!args.no_lsd).then(apitorrent_engine::lsd::LsdConfig::default),
        dht: (!args.no_dht).then(|| apitorrent_dht::DhtConfig {
            bind_v4: Some(SocketAddr::from(([0, 0, 0, 0], args.dht_port))),
            bind_v6: Some(SocketAddr::from((
                std::net::Ipv6Addr::UNSPECIFIED,
                args.dht_port,
            ))),
            ..apitorrent_dht::DhtConfig::default()
        }),
        utp: !args.no_utp,
        prefer_utp: !args.prefer_tcp,
        utp_to_tcp: args.utp_to_tcp,
        utp_ack_every: args.utp_ack_every,
        encryption: args.encryption.into(),
        ..SessionConfig::default()
    };
    apitorrent_core::ports::apply_discovery(data_dir, &mut session)
        .map_err(|e| format!("could not read the discovery settings: {e}"))?;
    apitorrent_core::ports::resolve(data_dir, &mut session)
        .map_err(|e| format!("could not choose the peer and DHT ports: {e}"))?;
    Ok(session)
}

/// `import --from`: torrents start here as they move, so this runs them as the daemon would,
/// with its settings.
async fn move_here(
    cmd: &import::ImportCommand,
    args: &Args,
    data_dir: PathBuf,
    download_dir: PathBuf,
) -> Result<String, String> {
    let session = session(args, &data_dir)?;
    let config = CoreConfig {
        data_dir,
        download_dir,
        session,
    };
    let core = Core::start(config).await.map_err(|e| e.to_string())?;
    let done = import::run_from(cmd, &core).await;
    core.shutdown().await.map_err(|e| e.to_string())?;
    done
}

/// Whether this was started under the name `apitorrent`: through the link that the installer
/// and the container image make, so a server has the command that fits it.
fn is_the_command() -> bool {
    let name = std::env::args_os().next().map(PathBuf::from);
    name.is_some_and(|n| n.file_stem().is_some_and(|n| n == "apitorrent"))
}

fn main() -> ExitCode {
    // Before the runtime starts its threads.
    apitorrent_memory::limit_pools();
    apitorrent_server::handover::take_over();
    run()
}

#[tokio::main]
async fn run() -> ExitCode {
    if is_the_command() {
        return apitorrent_cli::main().await;
    }
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(e) => {
            if let Some(text) = removed::option(&e) {
                eprintln!("error: {text}");
                return ExitCode::from(2);
            }
            e.exit()
        }
    };
    // An import prints a report meant for copying: logs go to stderr, and only warnings.
    let importing = args.command.is_some();
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(if importing { "warn" } else { "info" }));
    if importing {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .init();
    } else {
        apitorrent_log::init(filter);
    }
    let defaults = default_dirs();
    let (Some(data_dir), Some(download_dir)) = (
        args.data_dir
            .clone()
            .or_else(|| defaults.as_ref().map(|d| d.0.clone())),
        args.download_dir
            .clone()
            .or_else(|| defaults.as_ref().map(|d| d.1.clone())),
    ) else {
        eprintln!("could not determine default directories; pass --data-dir and --download-dir");
        return ExitCode::FAILURE;
    };
    if let Some(Command::Import(cmd)) = &args.command {
        let done = if import::is_elsewhere(cmd) {
            move_here(cmd, &args, data_dir, download_dir).await
        } else {
            import::run(cmd, &data_dir, &download_dir)
        };
        return match done {
            Ok(report) => {
                print!("{report}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(Command::RegisterDevice(r)) = &args.command {
        return register::run(r, &data_dir);
    }
    if let Some(Command::Healthcheck) = &args.command {
        return health::run(&args.api, &args.tls, &data_dir).await;
    }
    if let Some(Command::ReadyToRestart(r)) = &args.command {
        return ready::run(r, &args.api, &args.tls, &data_dir).await;
    }
    if let Some(Command::Update(u)) = &args.command {
        return update::run_cli(u, data_dir, args.no_update_check || update::packaged()).await;
    }
    tracing::info!(data_dir = %data_dir.display(), download_dir = %download_dir.display(), "starting");
    if let Some(text) = removed::variables(|name| std::env::var_os(name)) {
        tracing::warn!("{text}");
    }
    let session = match session(&args, &data_dir) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let updater = if args.no_update_check {
        tracing::info!("update checks are off (--no-update-check)");
        None
    } else if update::packaged() {
        tracing::info!("updates come from the package manager");
        None
    } else {
        update::updater(data_dir.clone())
    };
    let _daily_update_check = updater
        .as_ref()
        .map(apitorrent_update::Updater::spawn_daily);
    let shutdown_signal = || shutdown_signal(updater.clone());

    let space_hosts = match apitorrent_server::SpaceHosts::parse(&args.space_hosts) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("--space-host: {e}");
            return ExitCode::FAILURE;
        }
    };
    let trusted_proxies = match TrustedProxies::parse(&args.trusted_proxies) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("--trusted-proxy: {e}");
            return ExitCode::FAILURE;
        }
    };
    let programs = match programs(args.on_added.as_deref(), args.on_finished.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let base_paths = match apitorrent_server::BasePaths::new(&args.public_urls) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("--public-url: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut public_hosts = args.public_hosts;
    public_hosts.extend(
        args.public_urls
            .iter()
            .filter_map(|u| u.host_str().map(str::to_owned)),
    );
    let mut public_urls = args.public_urls;
    // Built-in TLS: its names become hosts we answer to and passkey relying parties.
    let tls = match tls::setup(
        &args.tls,
        &args.api,
        &data_dir,
        &public_hosts,
        &public_urls,
        !args.no_plugins,
    ) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(t) = &tls {
        public_hosts.extend(t.public_hosts.iter().cloned());
        public_urls.extend(t.public_urls.iter().cloned());
    }

    let auth = if args.insecure_no_auth_loopback {
        AuthMode::DisabledOnLoopback
    } else {
        let mut urls: Vec<String> = public_urls
            .iter()
            .map(|u| u.as_str().trim_end_matches('/').to_owned())
            .collect();
        let scheme = if tls.is_some() { "https" } else { "http" };
        urls.push(format!("{scheme}://localhost:{}", args.api[0].port()));
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let hook_clock = clock.clone();
        let mut config = AuthConfig::new(data_dir.join("auth.db"));
        config.public_urls = public_urls;
        config.password_mode = args.passwords.into();
        config.session_idle = Duration::from_secs(args.session_idle_hours.max(1) * 3600);
        config.session_lifetime =
            Duration::from_secs(args.session_lifetime_days.max(1) * 24 * 3600);
        config.setup_token_file = args.write_setup_token.then(|| data_dir.join("setup-token"));
        config.on_setup_token = Some(Arc::new(move |t: &SetupToken| {
            print_setup_token(t, &urls, hook_clock.now_ms());
        }));
        config.clock = clock;
        match Auth::open(config) {
            Ok(a) => AuthMode::Enabled(a),
            Err(e) => {
                tracing::error!(error = %e, "could not open the auth database");
                return ExitCode::FAILURE;
            }
        }
    };
    if let AuthMode::Enabled(a) = &auth {
        let a = a.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(30));
            loop {
                every.tick().await;
                if let Err(e) = a.tick() {
                    tracing::warn!(error = %e, "auth housekeeping failed");
                }
            }
        });
    }

    // Torrents keep files open; systemd's default soft limit (1,024) runs out first.
    match apitorrent_engine::filepool::raise_open_file_limit() {
        Ok(Some((before, after))) if after > before => {
            tracing::info!(before, after, "raised the open-file limit");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "could not raise the open-file limit"),
    }
    let core = match Core::start(CoreConfig {
        data_dir: data_dir.clone(),
        download_dir,
        session,
    })
    .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "could not start");
            return ExitCode::FAILURE;
        }
    };

    if let Some(path) = &args.blocklist
        && let Err(e) = core.load_fixed_blocklist(path).await
    {
        tracing::error!(path = %path.display(), error = %e, "could not read the blocklist");
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "linux")]
    let folder = apitorrent_mount::Keeper::start(core.clone());
    // Without it, `ready-to-restart` can't ask; nothing else needs it.
    if let Err(e) = core.make_local_key() {
        tracing::error!(error = %e, "could not write the key for `apitorrentd ready-to-restart`");
    }
    if let Some(u) = &updater {
        update::restart_when_quiet(u, core.sending());
    }
    core.run_programs(programs);
    core.look_up_countries();
    apitorrent_memory::keep_trimmed();

    let web_ui = match args.web_root {
        Some(dir) => WebUi::Dir(dir),
        None => WebUi::embedded().unwrap_or_else(|| {
            tracing::info!(
                "this build has no embedded web UI (the `embedded-ui` feature); serving the API \
                 only. Pass --web-root to serve a built one"
            );
            WebUi::None
        }),
    };

    let plugins = if args.no_plugins {
        tracing::info!("plugins are turned off (--no-plugins)");
        core.keep_plugin_blocklists(&[]);
        None
    } else {
        plugins::start(
            &data_dir,
            &core,
            &auth,
            tls.as_ref().and_then(|t| t.dns_provider.as_ref()),
        )
        .await
    };

    let server = ServerConfig {
        listen: args.api,
        interfaces_in_settings: true,
        public_hosts,
        base_paths,
        web_ui,
        auth,
        trusted_proxies,
        allow_insecure_lan: args.allow_insecure_lan,
        plugins: plugins.clone(),
        updates: updater.as_ref().map(|u| update::service(u, core.sending())),
        space_hosts,
    };
    match plugins::bind_listeners(&args.plugin, &core, &server, tls.as_ref().map(|t| &t.serve))
        .await
    {
        Ok(listeners) => {
            for l in listeners {
                tokio::spawn(l.run(shutdown_signal()));
            }
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }
    // Off until the settings turn it on.
    let tvs = tokio::spawn(apitorrent_server::serve_tvs(core.clone(), {
        let (signal, updater, core) = (shutdown_signal(), updater.clone(), core.clone());
        async move {
            signal.await;
            let updated = updater.is_some_and(|u| u.to_start().is_some());
            if updated || core.sending().restarts_now() {
                Leaving::BackSoon
            } else {
                Leaving::ForGood
            }
        }
    }));
    // Whatever listens has opened by then, or its network isn't there.
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_mins(1)).await;
        apitorrent_server::handover::let_go_of_the_rest();
    });
    let (tls, acme) = tls.map_or((None, None), |t| (Some(t.serve), t.acme));
    let result = match Server::bind(core.clone(), server, tls).await {
        Ok(listening) => {
            // Only now can the challenge listeners answer the CA.
            let _acme = acme.map(apitorrent_tls::acme::AcmeManager::start);
            listening.run(shutdown_signal()).await
        }
        Err(e) => Err(e),
    };
    if let Some(p) = &plugins {
        p.shutdown().await;
    }
    // It says goodbye to the TVs, unless the server ended by itself.
    if result.is_err() {
        tvs.abort();
    }
    let _ = tvs.await;
    #[cfg(target_os = "linux")]
    folder.stop().await;
    if let Err(e) = core.shutdown().await {
        tracing::error!(error = %e, "shutdown failed");
    }
    if result.is_ok()
        && let Some(code) = update::restart_if_installed(updater.as_ref())
    {
        return code;
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "API server failed");
            ExitCode::FAILURE
        }
    }
}

/// The programs to run, from their options. A wrong one stops the daemon here, rather than
/// when the first torrent finishes.
fn programs(on_added: Option<&str>, on_finished: Option<&str>) -> Result<Programs, String> {
    let program = |flag: &str, value: Option<&str>| {
        value
            .map(|v| {
                let program: Program = v.parse()?;
                program.check().map(|()| program)
            })
            .transpose()
            .map_err(|e: Text| format!("{flag}: {e}"))
    };
    Ok(Programs {
        on_added: program("--on-added", on_added)?,
        on_finished: program("--on-finished", on_finished)?,
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{Args, Command};

    #[test]
    fn the_api_takes_several_addresses_and_interfaces() {
        let api = |args: &[&str]| {
            let args = ["apitorrentd"].iter().chain(args);
            Args::try_parse_from(args).map(|a| {
                let on = a.api.iter().map(ToString::to_string);
                on.collect::<Vec<_>>()
            })
        };
        assert_eq!(api(&[]).unwrap(), [super::DEFAULT_API]);
        assert_eq!(
            api(&["--api", "127.0.0.1:8742,wg0:8742", "--api", "[::1]:8742"]).unwrap(),
            ["127.0.0.1:8742", "wg0:8742", "[::1]:8742"]
        );
        assert!(api(&["--api", "localhost:8742"]).is_err());
        assert!(api(&["--api", ""]).is_err());
    }

    #[test]
    fn every_4th_utp_packet_is_acknowledged_and_the_flag_is_hidden() {
        use clap::CommandFactory;

        let every = |args: &[&str]| {
            Args::try_parse_from([&["apitorrentd"], args].concat()).map(|a| a.utp_ack_every)
        };
        assert_eq!(every(&[]).unwrap(), 4);
        assert_eq!(every(&["--utp-ack-every", "1"]).unwrap(), 1);
        assert!(every(&["--utp-ack-every", "0"]).is_err());
        assert!(every(&["--utp-ack-every", "5"]).is_err());
        let help = Args::command().render_long_help().to_string();
        assert!(!help.contains("--utp-ack-every"));
    }

    #[test]
    fn moving_to_tcp_is_off_by_default_and_documented() {
        use clap::CommandFactory;

        let a = Args::try_parse_from(["apitorrentd"]).unwrap();
        assert!(!a.utp_to_tcp);
        let a = Args::try_parse_from(["apitorrentd", "--utp-to-tcp"]).unwrap();
        assert!(a.utp_to_tcp);
        let help = Args::command().render_long_help().to_string();
        assert!(help.contains("--prefer-tcp") && help.contains("--utp-to-tcp"));
    }

    #[test]
    fn no_update_check_is_a_flag_for_the_daemon_and_the_update_command() {
        let a = Args::try_parse_from(["apitorrentd", "--no-update-check"]).unwrap();
        assert!(a.no_update_check);
        let a = Args::try_parse_from(["apitorrentd", "update", "--no-update-check"]).unwrap();
        assert!(a.no_update_check);
        assert!(matches!(a.command, Some(Command::Update(_))));
        let a = Args::try_parse_from(["apitorrentd"]).unwrap();
        assert!(!a.no_update_check);
    }
}
