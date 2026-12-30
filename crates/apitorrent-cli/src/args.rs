//! The commands and their options.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::output::parse_speed;

// Its paragraphs, and those of the `///` comments below, are in the catalogs like any `say!`.
const AFTER_HELP: &str = "\
Name a torrent or a file by its id (the first 4 characters or more), a torrent's info-hash, or its \
whole name. \
`-` reads ids from standard input, one per line:

  apitorrent list --label iso --ids | apitorrent stop -

Exit codes: 0 done, 1 something failed, 2 wrong usage, 3 no match or several matches, \
4 not signed in or not allowed, 5 the server can't be reached or its certificate isn't trusted.";

/// Control an apitorrent server, on this computer or another.
#[derive(Debug, Parser)]
#[command(name = "apitorrent", version, after_help = AFTER_HELP)]
pub struct Cli {
    #[command(flatten)]
    pub(crate) global: Global,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Args)]
pub(crate) struct Global {
    /// The server: one you signed in to, by its name or address. Default: the one you signed
    /// in to first, or chose with `apitorrent servers --default`.
    #[arg(long, env = "APITORRENT_SERVER", global = true, value_name = "NAME")]
    pub(crate) server: Option<String>,

    /// The space to work in, by its short name. Default: the API token's, or the one you last
    /// used in the web UI.
    #[arg(long, env = "APITORRENT_SPACE", global = true)]
    pub(crate) space: Option<String>,

    /// Sign in with the API token in this file, for scripts and containers that never ran
    /// `apitorrent login`. `--server` is then the server's address, and its certificate must be
    /// one this computer trusts already.
    #[arg(
        long,
        env = "APITORRENT_TOKEN_FILE",
        global = true,
        value_name = "FILE"
    )]
    pub(crate) token_file: Option<PathBuf>,

    /// Answer in JSON, in the form the API uses.
    #[arg(long, global = true)]
    pub(crate) json: bool,

    /// Where the sign-ins are kept.
    #[arg(long, env = "APITORRENT_SERVERS_FILE", global = true, hide = true)]
    pub(crate) servers_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// List downloads: torrents, files from links, and Usenet posts.
    #[command(visible_alias = "ls")]
    List(List),
    /// Show one download. For a torrent: its files, trackers, and, with `--peers`, its peers.
    Show(Show),
    /// Add torrents from `.torrent` files, magnet links, or URLs, or download a file from its URL
    /// or a post from its `.nzb` file.
    Add(Add),
    /// Start paused downloads.
    #[command(visible_alias = "resume")]
    Start(Start),
    /// Pause downloads.
    #[command(visible_alias = "pause")]
    Stop(Torrents),
    /// Check torrents' files on disk again.
    Recheck(Torrents),
    /// Announce torrents to their trackers now, or as soon as each tracker allows.
    Announce(Torrents),
    /// Remove downloads. Their files stay, unless you say otherwise.
    #[command(visible_alias = "rm")]
    Remove(Remove),
    /// Move torrents' files to another folder on the server.
    Move(Move),
    /// Set or clear downloads' label.
    Label(Label),
    /// Add tags to downloads, or take them off.
    Tag(Tag),
    /// Make a link to one file, for a player or another browser: `mpv "$(apitorrent link 3f2a)"`.
    Link(Link),
    /// Show or set speed and connection limits: torrents', or the whole server's. A file from a
    /// link can only be given a download limit.
    Limits(Limits),
    /// Show speeds, connections, and totals.
    Stats,
    /// List, create, roll, or revoke API tokens: for scripts, AI assistants, and computers that play
    /// this server's media.
    ///
    /// This computer must be allowed to manage your account: choose that in the browser when you
    /// approve `apitorrent login`.
    #[command(subcommand)]
    Tokens(Tokens),
    /// Connect an AI assistant that starts a program and talks to it (MCP over standard input
    /// and output). The server's MCP server must be on.
    Mcp,
    /// Sign in to a server. Give its address, or the name of one you have.
    Login(Login),
    /// Sign out of a server, and forget it.
    Logout(Logout),
    /// List the servers you signed in to.
    Servers(Servers),
    /// Print a script that completes commands and options as you type them.
    ///
    /// For bash: `apitorrent completions bash > ~/.local/share/bash-completion/completions/apitorrent`.
    /// For zsh, save it as `_apitorrent` in a folder of your `fpath`. For fish:
    /// `apitorrent completions fish > ~/.config/fish/completions/apitorrent.fish`. For elvish,
    /// add `eval (apitorrent completions elvish | slurp)` to `~/.config/elvish/rc.elv`. For
    /// PowerShell, add `apitorrent completions powershell | Out-String | Invoke-Expression`
    /// to your profile.
    Completions { shell: Shell },
}

#[derive(Debug, Subcommand)]
pub(crate) enum Tokens {
    /// List your API tokens.
    #[command(visible_alias = "ls")]
    List,
    /// Create a token, and print it. It is shown only this once.
    Create(CreateToken),
    /// Replace a token's secret, and print the new one. The old one stops working at once, and the
    /// token keeps its name and what it may do.
    Roll(OneToken),
    /// Revoke a token. It stops working at once.
    #[command(visible_alias = "rm")]
    Revoke(OneToken),
}

#[derive(Debug, Args)]
pub(crate) struct CreateToken {
    /// What to call it in lists of tokens, such as the computer it is for.
    pub(crate) name: String,

    /// What it is for.
    #[arg(
        long = "for",
        value_enum,
        default_value = "scripts",
        value_name = "USE"
    )]
    pub(crate) purpose: TokenFor,

    /// Let it make changes too. Default: it can only read.
    #[arg(long)]
    pub(crate) full: bool,

    /// Days until it expires, up to 3650. Default: it lasts until you revoke it.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=3650))]
    pub(crate) days: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TokenFor {
    /// The whole API, for scripts and other apps.
    Scripts,
    /// Only the MCP server, for an AI assistant.
    Assistant,
    /// Only the shared media, for `apitorrent-dlnad` or another server.
    Media,
}

#[derive(Debug, Args)]
pub(crate) struct OneToken {
    /// Its name, its id, or how it starts: `apt_` and 6 characters.
    pub(crate) token: String,
}

// The downloads a command is for.
#[derive(Debug, Args)]
pub(crate) struct Torrents {
    /// Ids, or whole names; `-` reads ids from standard input.
    #[arg(required = true, value_name = "TORRENT")]
    pub(crate) torrents: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct List {
    /// Only those with this in their name.
    pub(crate) text: Option<String>,

    /// Only those in these states, separated by commas.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub(crate) state: Vec<State>,

    /// Only those with this label. `--label ""` finds those without a label.
    #[arg(long)]
    pub(crate) label: Option<String>,

    /// Only those with this tag. Repeat it for several, which must all be there.
    #[arg(long)]
    pub(crate) tag: Vec<String>,

    /// Only torrents with a tracker on this host.
    #[arg(long, value_name = "HOST")]
    pub(crate) tracker: Option<String>,

    /// What to sort by.
    #[arg(long, value_enum, default_value = "added")]
    pub(crate) sort: Sort,

    /// Sort the other way around.
    #[arg(long, short)]
    pub(crate) reverse: bool,

    /// Print only the ids, one per line, for other commands to read.
    #[arg(long, conflicts_with = "json")]
    pub(crate) ids: bool,
}

// A download's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum State {
    Downloading,
    Seeding,
    #[value(alias = "stopped")]
    Paused,
    Queued,
    Checking,
    Moving,
    /// Fetching a magnet link's metadata.
    Metadata,
    /// A file from a link that is all here. A torrent then seeds.
    Complete,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Sort {
    /// Newest first.
    Added,
    /// From A to Z.
    Name,
    /// Largest first.
    Size,
    /// Least done first.
    Progress,
    /// Fastest download first.
    Down,
    /// Fastest upload first.
    Up,
    /// Highest first.
    Ratio,
}

#[derive(Debug, Args)]
pub(crate) struct Show {
    /// Its id, or its whole name.
    pub(crate) torrent: String,
    /// List its peers too.
    #[arg(long)]
    pub(crate) peers: bool,
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools, reason = "independent flags")]
pub(crate) struct Add {
    /// `.torrent` or `.nzb` files on this computer, magnet links, or web addresses. The server
    /// opens an address: a torrent there is added, what an `.nzb` file there lists is downloaded
    /// from Usenet, and any other file is downloaded. `-` reads from standard input: a
    /// `.torrent` or `.nzb` file, or links, one per line. Use it for a link with a
    /// passkey or a password in it, so it stays out of your shell's history.
    #[arg(required = true, value_name = "FILE|LINK")]
    pub(crate) sources: Vec<String>,

    /// Save them in this folder on the server. Default: the server's download folder.
    #[arg(long, value_name = "FOLDER")]
    pub(crate) to: Option<String>,

    /// Add them without starting them.
    #[arg(long, alias = "stopped")]
    pub(crate) paused: bool,

    /// Give them this label.
    #[arg(long)]
    pub(crate) label: Option<String>,

    /// Give them this tag. Repeat it for several.
    #[arg(long)]
    pub(crate) tag: Vec<String>,

    /// Download a link to a web page, too. Without this it is refused: a page is often there in
    /// place of a file, to sign in.
    #[arg(long)]
    pub(crate) web_page: bool,

    /// Limit their download speed, such as 500K or 2M (KiB or MiB a second).
    #[arg(long, value_parser = parse_speed, value_name = "SPEED")]
    pub(crate) down: Option<u64>,

    /// Limit their upload speed. This and the options below are for torrents.
    #[arg(long, value_parser = parse_speed, value_name = "SPEED")]
    pub(crate) up: Option<u64>,

    /// Download their files from start to end.
    #[arg(long)]
    pub(crate) sequential: bool,

    /// Put them at the front of the queue.
    #[arg(long)]
    pub(crate) first: bool,

    /// For SSL torrents: the certificate their publisher gave you, a PEM file on this computer.
    #[arg(long, value_name = "FILE", requires = "key")]
    pub(crate) certificate: Option<PathBuf>,

    /// The certificate's private key, a PEM file without a passphrase.
    #[arg(long, value_name = "FILE", requires = "certificate")]
    pub(crate) key: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct Start {
    #[command(flatten)]
    pub(crate) torrents: Torrents,
    /// Run them whatever the queue says.
    #[arg(long)]
    pub(crate) force: bool,
}

#[derive(Debug, Args)]
pub(crate) struct Remove {
    #[command(flatten)]
    pub(crate) torrents: Torrents,

    /// Move their files to the server's trash.
    #[arg(long, conflicts_with = "delete_files")]
    pub(crate) trash: bool,

    /// Delete their files for good.
    #[arg(long)]
    pub(crate) delete_files: bool,

    /// Don't ask before deleting files.
    #[arg(long, short)]
    pub(crate) yes: bool,
}

#[derive(Debug, Args)]
pub(crate) struct Move {
    #[command(flatten)]
    pub(crate) torrents: Torrents,
    /// The folder: a full path on the server, inside the space's storage folders.
    #[arg(long, value_name = "FOLDER")]
    pub(crate) to: String,
}

#[derive(Debug, Args)]
pub(crate) struct Label {
    #[command(flatten)]
    pub(crate) torrents: Torrents,
    #[command(flatten)]
    pub(crate) to: LabelTo,
}

#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub(crate) struct LabelTo {
    /// The label.
    #[arg(long, value_name = "LABEL")]
    pub(crate) set: Option<String>,
    /// Take the label off.
    #[arg(long)]
    pub(crate) clear: bool,
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("edit").args(["add", "remove"]).required(true).multiple(true)))]
pub(crate) struct Tag {
    #[command(flatten)]
    pub(crate) torrents: Torrents,
    /// Tags to add, separated by commas.
    #[arg(long, value_delimiter = ',', value_name = "TAGS")]
    pub(crate) add: Vec<String>,
    /// Tags to take off, separated by commas.
    #[arg(long, value_delimiter = ',', value_name = "TAGS")]
    pub(crate) remove: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct Link {
    /// Its id, or its whole name.
    pub(crate) torrent: String,

    /// Which file, by its name or a part of the name. Not needed when the torrent has only one.
    #[arg(long, value_name = "NAME")]
    pub(crate) file: Option<String>,

    /// How many hours the link works, up to 720.
    #[arg(long, default_value_t = 24, value_parser = clap::value_parser!(u32).range(1..=720), value_name = "HOURS")]
    pub(crate) hours: u32,
}

// With no options, show the limits.
#[derive(Debug, Args)]
pub(crate) struct Limits {
    /// Ids, or whole names; `-` reads ids from standard input. Without any: the whole server's
    /// limits.
    #[arg(value_name = "TORRENT")]
    pub(crate) torrents: Vec<String>,

    /// Download speed, such as 500K or 2M (KiB or MiB a second), or `none`.
    #[arg(long, value_parser = parse_speed, value_name = "SPEED")]
    pub(crate) down: Option<u64>,

    /// Upload speed, or `none`.
    #[arg(long, value_parser = parse_speed, value_name = "SPEED")]
    pub(crate) up: Option<u64>,

    /// The most peers at once. For a torrent, 0 goes back to the server's default.
    #[arg(long, value_name = "NUMBER")]
    pub(crate) connections: Option<u32>,

    /// The most peers a torrent uploads to at once; 0 goes back to the server's default.
    #[arg(long, value_name = "NUMBER", requires = "torrents")]
    pub(crate) slots: Option<u32>,

    /// Switch the server's alternative speed limits on or off.
    #[arg(long, value_enum, conflicts_with = "torrents")]
    pub(crate) alternative: Option<OnOff>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum OnOff {
    On,
    Off,
}

// By default you approve this computer in your browser, where you are signed in. It can be
// removed again under Account → Paired devices.
#[derive(Debug, Args)]
pub(crate) struct Login {
    /// The server's address, such as `https://torrents.example.com`, or the name of a server you
    /// signed in to before.
    #[arg(default_value = "http://localhost:8742", value_name = "ADDRESS")]
    pub(crate) server: String,

    /// What to call the server here. Default: its host name.
    #[arg(long)]
    pub(crate) name: Option<String>,

    /// Sign in without a browser, with a token you type or pipe in: an API token (Account → API
    /// tokens in the web UI), or a one-use token from `apitorrentd register-device`.
    #[arg(long)]
    pub(crate) token: bool,

    /// With the setup token of a new server: the user name of its first admin.
    #[arg(long, requires = "token", value_name = "NAME")]
    pub(crate) first_admin: Option<String>,

    /// Trust the server by its key: the code it prints when it starts with its own
    /// certificate (`ABCD-EFGH-…`).
    #[arg(long, value_name = "CODE", conflicts_with = "ca")]
    pub(crate) key: Option<String>,

    /// Trust the certificate authority in this PEM file, for this server only.
    #[arg(long, value_name = "FILE")]
    pub(crate) ca: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct Logout {
    /// The server's name. Default: the one other commands use.
    pub(crate) name: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct Servers {
    /// Use this server when none is named.
    #[arg(long, value_name = "NAME")]
    pub(crate) default: Option<String>,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn the_commands_are_well_formed() {
        Cli::command().debug_assert();
    }

    fn parse(line: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(line.split(' '))
    }

    #[test]
    fn options_that_need_or_exclude_each_other() {
        for good in [
            "apitorrent label a --set tv",
            "apitorrent label a --clear",
            "apitorrent tag a b --add x,y --remove z",
            "apitorrent limits",
            "apitorrent limits --down 5M --alternative off",
            "apitorrent limits a --down none --slots 4",
            "apitorrent remove a --trash",
            "apitorrent list --state seeding,stopped --json",
            "apitorrent add - --down 1.5M --json",
            "apitorrent tokens list",
            "apitorrent tokens create den --for media --days 30",
            "apitorrent tokens roll den",
        ] {
            parse(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        for bad in [
            "apitorrent label a",
            "apitorrent label a --set tv --clear",
            "apitorrent tag a",
            "apitorrent stop",
            "apitorrent limits --slots 4",
            "apitorrent limits a --alternative on",
            "apitorrent limits a --down 5",
            "apitorrent remove a --trash --delete-files",
            "apitorrent list --ids --json",
            "apitorrent login --first-admin sam",
            "apitorrent tokens create",
            "apitorrent tokens create den --days 0",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// A secret on the command line shows in the shell's history and in the process list.
    #[test]
    fn no_option_takes_a_secret() {
        let login = parse("apitorrent login --token apt_x");
        // `apt_x` is the address then, not the token.
        assert!(matches!(login.unwrap().command, Command::Login(l) if l.token));
    }
}
