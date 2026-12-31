//! The settings: options and environment variables, then the config file, then what is usual.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use apitorrent_media::cache::{LEFT_FREE, Limits};
use apitorrent_media::servers;
use apitorrent_tv::Offers;
use apitorrent_types::media::{MediaAddress, TvSettings};
use clap::{Parser, ValueEnum};
use serde::{Deserialize, Deserializer};

use crate::address::Address;
use crate::home::AUTO;
use crate::size::Size;

pub const EXAMPLE: &str = include_str!("example.yml");
const FILE: &str = "apitorrent-dlnad.yml";
/// What it was before 0.6.8. Such files still work for a while.
const OLD_FILE: &str = "apitorrent-dlnad.toml";
const DATA_DIR: &str = "apitorrent-dlnad-data";
/// The token isn't an option: other users of this machine can read a program's options.
pub const TOKEN: &str = "APITORRENT_DLNA_TOKEN";

/// A film of an hour takes about this much.
const LEAST: u64 = 1 << 30;

const AFTER_HELP: &str = "\
Set the API token with the environment variable APITORRENT_DLNA_TOKEN or with --token-file (not \
both), or in the config file.

Options and environment variables override the config file. Settings for specific players (`players` \
under `tv`) can only be in the file, and --mp4 doesn't change them. Without --config, it reads \
apitorrent-dlnad.yml next to the program, if there is one, or else apitorrent-dlnad.toml, as \
versions before 0.6.8 did.";

/// Shows films, music, and pictures from an apitorrent server elsewhere to the TVs on this network
/// (DLNA). It has no torrents, web UI, or accounts of its own.
#[derive(Debug, Default, Parser)]
#[command(version, about, after_help = AFTER_HELP)]
pub struct Args {
    /// The config file, in YAML. One that ends in `.toml` is read as TOML.
    #[arg(long, env = "APITORRENT_DLNA_CONFIG", value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Print a config file with every setting explained, and exit.
    #[arg(long)]
    pub example: bool,

    /// The addresses of the apitorrent server to show on TVs, such as
    /// `https://torrents.example.com`, separated by commas. Each gets the token, so add only those
    /// you trust. Say more about one after a space: `priority=1` (the lowest is used while it
    /// works), `transport=udp` or `transport=tcp` (what copies come over), and
    /// `proxy=socks5h://127.0.0.1:1080` or `proxy=system` (reach it through a proxy, over TCP only;
    /// `system` uses this machine's proxy, or connects directly if none is set). Put a proxy's
    /// password in the config file instead: other users of this machine can read command-line
    /// options.
    #[arg(
        long,
        env = "APITORRENT_DLNA_UPSTREAM",
        value_name = "URL",
        value_delimiter = ','
    )]
    upstream: Option<Vec<Address>>,

    /// What more addresses were before `--upstream` took several.
    #[arg(
        long = "other-url",
        env = "APITORRENT_DLNA_OTHER_URLS",
        value_name = "URL",
        value_delimiter = ',',
        hide = true
    )]
    other_urls: Option<Vec<Address>>,

    /// A file with that server's API token, and nothing else in it.
    #[arg(long, env = "APITORRENT_DLNA_TOKEN_FILE", value_name = "FILE")]
    token_file: Option<PathBuf>,

    /// The pairing code from Settings → HTTPS on that server, if its certificate is self-signed.
    #[arg(long, env = "APITORRENT_DLNA_PAIRING_CODE", value_name = "CODE")]
    pairing_code: Option<String>,

    /// The network interfaces that the TVs are on, such as `eth0`, separated by commas. `auto` is the
    /// one that this machine reaches its router by, if its address there is private.
    #[arg(
        long = "interface",
        env = "APITORRENT_DLNA_INTERFACES",
        value_name = "NAME",
        value_delimiter = ','
    )]
    interfaces: Option<Vec<String>>,

    /// The name that TVs show for it [default: apitorrent].
    #[arg(long, env = "APITORRENT_DLNA_NAME")]
    name: Option<String>,

    /// The TCP port that TVs get the media from [default: 8743].
    #[arg(long, env = "APITORRENT_DLNA_PORT")]
    port: Option<u16>,

    /// Offer MKV films as MP4 too, for players that can't play MKV, with the same video and sound
    /// [default: also].
    #[arg(long, env = "APITORRENT_DLNA_MP4", value_name = "MODE")]
    mp4: Option<Mp4>,

    /// Include subtitle files that come with a film. Players that look for `Film.srt` to match
    /// `Film.mkv` find them too [default: true].
    #[arg(long, env = "APITORRENT_DLNA_SUBTITLES", value_name = "true|false")]
    subtitles: Option<bool>,

    /// Keep copies of what plays, up to this much in total, such as `100 GB` (at least 1 GiB).
    #[arg(long, env = "APITORRENT_DLNA_MAX_SIZE", value_name = "SIZE")]
    max_size: Option<Size>,

    /// Keep copies of what plays, and leave this much free on the disk, such as `50 GB`
    /// [default when a maximum size is set: 5 GiB].
    #[arg(long, env = "APITORRENT_DLNA_MIN_FREE_SPACE", value_name = "SIZE")]
    min_free_space: Option<Size>,

    /// An existing folder for the copies, which get a folder of their own in it [default: the data
    /// directory].
    #[arg(long, env = "APITORRENT_DLNA_CACHE_FOLDER", value_name = "FOLDER")]
    cache_folder: Option<PathBuf>,

    /// Where it keeps copies, covers, the server's key, and the ID that TVs know it by [default:
    /// apitorrent-dlnad-data next to the config file, or next to the program without one].
    #[arg(long, env = "APITORRENT_DLNA_DATA_DIR", value_name = "FOLDER")]
    data_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
enum Mp4 {
    /// List the MP4 after the MKV
    Also,
    /// List the MP4 before the MKV, for players that only try the first format
    First,
    /// List only the MKV
    Off,
}

impl From<Mp4> for apitorrent_tv::Mp4 {
    fn from(m: Mp4) -> Self {
        match m {
            Mp4::Also => Self::Also,
            Mp4::First => Self::First,
            Mp4::Off => Self::Off,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
struct File {
    data_dir: Option<PathBuf>,
    #[serde(deserialize_with = "maybe_empty")]
    upstream: UpstreamPart,
    #[serde(deserialize_with = "maybe_empty")]
    tv: TvPart,
    #[serde(deserialize_with = "maybe_empty")]
    cache: CachePart,
}

/// In YAML, a part whose settings are all commented out is there, but nothing.
fn maybe_empty<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::deserialize(d).map(Option::unwrap_or_default)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
struct UpstreamPart {
    urls: Option<Vec<Address>>,
    token: Option<String>,
    token_file: Option<PathBuf>,
    pairing_code: Option<String>,
    /// These two were for the addresses in TOML.
    url: Option<Address>,
    other_urls: Option<Vec<Address>>,
}

impl std::fmt::Debug for UpstreamPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamPart")
            .field("urls", &self.urls)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
struct TvPart {
    interfaces: Option<Vec<String>>,
    name: Option<String>,
    port: Option<u16>,
    mp4: Option<Mp4>,
    players: Option<Vec<Player>>,
    subtitles: Option<bool>,
}

/// A player that gets films another way than the rest.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Player {
    name: Option<String>,
    address: Option<Ipv4Addr>,
    mp4: Mp4,
}

impl Player {
    /// `None` if it doesn't say which player it is for.
    fn checked(&self) -> Option<apitorrent_tv::Player> {
        let name = self.name.as_ref().map(|n| n.trim().to_owned());
        // An empty name would be all players.
        let says = name
            .as_ref()
            .map_or(self.address.is_some(), |n| !n.is_empty());
        says.then(|| apitorrent_tv::Player {
            address: self.address.map(Into::into),
            name,
            mp4: self.mp4.into(),
        })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
struct CachePart {
    max_size: Option<Size>,
    min_free_space: Option<Size>,
    folder: Option<PathBuf>,
}

/// What it runs with.
#[derive(Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub upstream: Upstream,
    pub tvs: TvSettings,
    pub mp4: Offers,
    /// `None`: no copies are kept.
    pub copies: Option<Copies>,
}

pub struct Upstream {
    /// One at least.
    pub addresses: Vec<MediaAddress>,
    pub token: String,
    pub pairing_code: Option<String>,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream")
            .field("addresses", &self.addresses)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct Copies {
    /// Their own folder is made in this one.
    pub within: PathBuf,
    pub limits: Limits,
}

impl Config {
    /// Read the settings. `token` is what [`TOKEN`] has, and `home` the program's own folder.
    pub fn read(args: Args, token: Option<String>, home: &Path) -> Result<Self, String> {
        let at = match &args.config {
            Some(f) => std::path::absolute(f).map_err(|e| format!("{}: {e}", f.display()))?,
            None => beside_the_program(home),
        };
        let file = match std::fs::read_to_string(&at) {
            Ok(text) => {
                if is_toml(&at) {
                    tracing::warn!(file = %at.display(), "the config file is TOML, which a later version won't read. Use YAML instead: `apitorrent-dlnad --example` prints an example");
                }
                Some(parse(&at, &text)?)
            }
            // Options and variables may say everything.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && args.config.is_none() => None,
            Err(e) => return Err(format!("{}: {e}", at.display())),
        };
        let missing = |what: &str, setting: &str, option: &str| {
            let at = at.display();
            if file.is_some() {
                format!("{what}. Set {setting} in {at}, or {option}")
            } else {
                format!(
                    "{what}. Set {option}, or {setting} in a config file. There is no {at}; `apitorrent-dlnad --example` prints one to start from"
                )
            }
        };
        // Of options they are relative to where the program was started.
        let beside = at.parent().unwrap_or(home);
        let near = |p: &PathBuf| beside.join(p);
        let none = File::default();
        let f = file.as_ref().unwrap_or(&none);

        let written = f.upstream.urls.clone().or_else(|| {
            let first = f.upstream.url.clone()?;
            let others = f.upstream.other_urls.iter().flatten().cloned();
            Some(std::iter::once(first).chain(others).collect())
        });
        let mut addresses = args.upstream.or(written).unwrap_or_default();
        addresses.extend(args.other_urls.unwrap_or_default());
        if addresses.is_empty() {
            return Err(missing(
                "No apitorrent server is set",
                "`urls` under `upstream`",
                "--upstream",
            ));
        }
        let addresses = servers::checked(addresses.into_iter().map(|a| a.0).collect())
            .map_err(|e| e.to_string())?;
        let token = one_token(token, args.token_file, &f.upstream, near)?;
        let token = token.ok_or_else(|| {
            missing(
                "No API token is set for the server",
                "`token` or `token-file` under `upstream`",
                &format!("{TOKEN} or --token-file"),
            )
        })?;
        let code = args
            .pairing_code
            .or_else(|| f.upstream.pairing_code.clone());

        let interfaces = args.interfaces.or_else(|| f.tv.interfaces.clone());
        let mut interfaces = interfaces.unwrap_or_default().into_iter();
        let tvs = TvSettings {
            enabled: true,
            interface: interfaces.next().unwrap_or_default(),
            more_interfaces: interfaces.collect(),
            port: args
                .port
                .or(f.tv.port)
                .unwrap_or_else(|| TvSettings::default().port),
            name: args.name.or_else(|| f.tv.name.clone()).unwrap_or_default(),
            subtitles: args.subtitles.or(f.tv.subtitles).unwrap_or(true),
        };
        if tvs.interfaces().is_empty() {
            let what = format!(
                "No network interface is set for the TVs. `auto` finds the home network's; this machine has {}",
                networks()
            );
            return Err(missing(&what, "`interfaces` under `tv`", "--interface"));
        }
        if tvs.interfaces().len() > 1 && tvs.interfaces().contains(&AUTO) {
            return Err(
                "`auto` finds one interface, so it can't be in a list with others".to_owned(),
            );
        }
        apitorrent_media::validate_tvs(&tvs).map_err(|e| e.to_string())?;
        let players = (1..).zip(f.tv.players.iter().flatten()).map(|(n, p)| {
            p.checked().ok_or_else(|| {
                format!("entry {n} in `players` under `tv` needs a `name`, an `address`, or both")
            })
        });
        let mp4 = Offers {
            usual: args.mp4.or(f.tv.mp4).unwrap_or(Mp4::Also).into(),
            players: players.collect::<Result<_, _>>()?,
        };

        let data_dir = match args.data_dir {
            Some(d) => std::path::absolute(&d).map_err(|e| format!("{}: {e}", d.display()))?,
            None => near(&f.data_dir.clone().unwrap_or_else(|| DATA_DIR.into())),
        };
        let folder = match args.cache_folder {
            Some(d) => Some(std::path::absolute(&d).map_err(|e| format!("{}: {e}", d.display()))?),
            None => f.cache.folder.as_ref().map(near),
        };
        let most = args.max_size.or(f.cache.max_size);
        let free = args.min_free_space.or(f.cache.min_free_space);
        if most.is_some_and(|m| m.0 < LEAST) {
            return Err("`max-size` (--max-size) must be at least 1 GiB".to_owned());
        }
        if most.is_none() && free.is_none() && folder.is_some() {
            return Err("`folder` under `cache` (--cache-folder) needs `max-size` or `min-free-space` too, or no copies are kept".to_owned());
        }
        let copies = (most.is_some() || free.is_some()).then(|| Copies {
            within: folder.unwrap_or_else(|| data_dir.clone()),
            limits: Limits {
                most: most.map_or(u64::MAX, |s| s.0),
                floor: free.map_or(LEFT_FREE, |s| s.0),
            },
        });
        Ok(Self {
            data_dir,
            upstream: Upstream {
                addresses,
                token,
                pairing_code: code.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty()),
            },
            tvs,
            mp4,
            copies,
        })
    }
}

/// The config file in the program's own folder.
fn beside_the_program(home: &Path) -> PathBuf {
    let (new, old) = (home.join(FILE), home.join(OLD_FILE));
    match (new.exists(), old.exists()) {
        (false, true) => return old,
        (true, true) => {
            tracing::warn!(read = %new.display(), ignored = %old.display(), "found two config files, and uses the YAML one");
        }
        _ => {}
    }
    new
}

fn is_toml(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
}

fn parse(at: &Path, text: &str) -> Result<File, String> {
    // Not the line itself, which the errors would show too: it may be the token's.
    let wrong = |line: u64, what: &str| format!("{}, line {line}: {what}", at.display());
    if is_toml(at) {
        return toml::from_str(text).map_err(|e| {
            let before = e.span().map_or("", |s| &text[..s.start]);
            wrong(before.matches('\n').count() as u64 + 1, e.message())
        });
    }
    let options = serde_saphyr::options! { with_snippet: false };
    let file: Result<Option<File>, _> = serde_saphyr::from_str_with_options(text, options);
    let file = file
        .map(Option::unwrap_or_default)
        .map_err(|e| wrong(e.location().map_or(1, |l| l.line()), &e.to_string()))?;
    if file.upstream.url.is_some() || file.upstream.other_urls.is_some() {
        return Err(format!(
            "{}: list the server's addresses in `urls` under `upstream`, instead of `url` and `other-urls`",
            at.display()
        ));
    }
    Ok(file)
}

/// The token, from the variable, the option, or the file: the first that has one.
fn one_token(
    variable: Option<String>,
    option: Option<PathBuf>,
    file: &UpstreamPart,
    near: impl Fn(&PathBuf) -> PathBuf,
) -> Result<Option<String>, String> {
    let read = |path: PathBuf| {
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let token = match (variable, option, &file.token, &file.token_file) {
        (Some(_), Some(_), _, _) => {
            return Err(format!("set only one of {TOKEN} and --token-file"));
        }
        (Some(t), ..) => t,
        (None, Some(path), ..) => read(path)?,
        (None, None, Some(_), Some(_)) => {
            return Err("set only one of `token` and `token-file` under `upstream`".to_owned());
        }
        (None, None, Some(t), None) => t.clone(),
        (None, None, None, Some(path)) => read(near(path))?,
        (None, None, None, None) => return Ok(None),
    };
    let token = token.trim();
    let is_one = !token.is_empty() && token.len() <= 500 && !token.contains(char::is_whitespace);
    if !is_one {
        return Err("the API token is empty, too long, or has spaces in it. Use only the token itself, from the server's Account page".to_owned());
    }
    Ok(Some(token.to_owned()))
}

/// The networks this machine is on, for people.
pub fn networks() -> String {
    let all = apitorrent_netif::interfaces();
    let named: Vec<String> = all
        .iter()
        .filter(|i| i.up && !i.loopback)
        .filter_map(|i| Some(format!("{} ({})", i.name, i.pick_v4(None)?)))
        .collect();
    if named.is_empty() {
        "none with an IPv4 address now".to_owned()
    } else {
        named.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use apitorrent_types::media::MediaTransport;

    use super::*;

    const LEAST_FILE: &str = "\
upstream:
  urls: [https://a.example]
  token: secret
tv:
  interfaces: [eth0, eth1]
";

    fn with(file: Option<&str>, args: &[&str], token: Option<&str>) -> Result<Config, String> {
        let home = tempfile::tempdir().unwrap();
        if let Some(text) = file {
            std::fs::write(home.path().join(FILE), text).unwrap();
        }
        std::fs::write(home.path().join("token.txt"), "from-a-file\n").unwrap();
        let args = std::iter::once(&"apitorrent-dlnad").chain(args);
        let args = Args::try_parse_from(args).map_err(|e| e.to_string())?;
        Config::read(args, token.map(str::to_owned), home.path())
    }

    fn urls(c: &Config) -> Vec<&str> {
        c.upstream.addresses.iter().map(|a| &*a.url).collect()
    }

    #[test]
    fn a_file_is_enough_and_so_are_options() {
        let c = with(Some(LEAST_FILE), &[], None).unwrap();
        assert_eq!(urls(&c), ["https://a.example/"]);
        assert_eq!(c.upstream.token, "secret");
        assert_eq!(c.tvs.interfaces(), ["eth0", "eth1"]);
        assert_eq!(c.tvs.port, 8743);
        assert_eq!(c.mp4.usual, apitorrent_tv::Mp4::Also);
        assert!(c.copies.is_none());
        assert!(c.data_dir.ends_with(DATA_DIR) && c.data_dir.is_absolute());
        assert!(!format!("{c:?}").contains("secret"));

        let options = ["--upstream", "https://b.example/x", "--interface", "wlan0"];
        let c = with(None, &options, Some("t")).unwrap();
        assert_eq!(urls(&c), ["https://b.example/x/"]);
        assert_eq!(c.tvs.interfaces(), ["wlan0"]);

        // Together, the options win.
        let c = with(Some(LEAST_FILE), &options, Some("t")).unwrap();
        assert_eq!(urls(&c), ["https://b.example/x/"]);
        assert_eq!(c.upstream.token, "t");
        assert_eq!(c.tvs.interfaces(), ["wlan0"]);
    }

    #[test]
    fn either_limit_keeps_copies() {
        let limits = |args: &[&str]| {
            let copies = with(Some(LEAST_FILE), args, None).unwrap().copies;
            copies.map(|c| (c.limits.most, c.limits.floor))
        };
        assert_eq!(limits(&[]), None);
        assert_eq!(
            limits(&["--max-size", "9 GB"]),
            Some((9_000_000_000, LEFT_FREE))
        );
        assert_eq!(
            limits(&["--min-free-space", "1 GB"]),
            Some((u64::MAX, 1_000_000_000))
        );
        let both = ["--max-size=9 GB", "--min-free-space=0 B"];
        assert_eq!(limits(&both), Some((9_000_000_000, 0)));

        let text = format!("{LEAST_FILE}cache:\n  max-size: 2 GiB\n  folder: films\n");
        let copies = with(Some(&text), &[], None).unwrap().copies.unwrap();
        assert!(copies.within.is_absolute() && copies.within.ends_with("films"));
        assert_eq!(copies.limits.most, 2 << 30);
    }

    #[test]
    fn films_as_mp4() {
        let text = format!("{LEAST_FILE}  mp4: first\n");
        let mp4 = |args: &[&str]| with(Some(&text), args, None).unwrap().mp4.usual;
        assert_eq!(mp4(&[]), apitorrent_tv::Mp4::First);
        assert_eq!(mp4(&["--mp4", "off"]), apitorrent_tv::Mp4::Off);
        assert_eq!(mp4(&["--mp4", "also"]), apitorrent_tv::Mp4::Also);
    }

    #[test]
    fn players_with_a_setting_of_their_own() {
        let list = "  players:
    - {name: ' Some Box ', mp4: first}
    - {address: 192.0.2.40, mp4: off}
";
        let text = format!("{LEAST_FILE}{list}");
        let player = |name: Option<&str>, address: Option<[u8; 4]>, mp4| apitorrent_tv::Player {
            name: name.map(str::to_owned),
            address: address.map(Into::into),
            mp4,
        };
        // The option is for all the others.
        let c = with(Some(&text), &["--mp4", "off"], None).unwrap();
        assert_eq!(c.mp4.usual, apitorrent_tv::Mp4::Off);
        assert_eq!(
            c.mp4.players,
            [
                player(Some("Some Box"), None, apitorrent_tv::Mp4::First),
                player(None, Some([192, 0, 2, 40]), apitorrent_tv::Mp4::Off),
            ]
        );
        for (from, to, says) in [
            ("name: ' Some Box ', ", "", "entry 1 in `players`"),
            ("' Some Box '", "''", "entry 1 in `players`"),
            ("address: 192.0.2.40, ", "", "entry 2 in `players`"),
            ("192.0.2.40", "my-tv", "line 8"),
            (", mp4: off", "", "missing field `mp4`"),
            ("address", "ip", "unknown field `ip`"),
        ] {
            let e = with(Some(&text.replace(from, to)), &[], None).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }

    #[test]
    fn subtitles() {
        let text = format!("{LEAST_FILE}  subtitles: false\n");
        let on = |file: &str, args: &[&str]| with(Some(file), args, None).unwrap().tvs.subtitles;
        assert!(on(LEAST_FILE, &[]) && !on(&text, &[]));
        assert!(on(&text, &["--subtitles", "true"]));
        assert!(!on(LEAST_FILE, &["--subtitles", "false"]));
    }

    #[test]
    fn says_what_is_wrong() {
        let wrong = |file: Option<&str>, args: &[&str]| with(file, args, None).unwrap_err();
        let nothing = wrong(None, &[]);
        assert!(
            nothing.contains("--example") && nothing.contains(FILE),
            "{nothing}"
        );
        for (from, to, says) in [
            ("urls", "ulrs", "line 2: unknown field `ulrs`"),
            ("[https://a.example]", "[]", "No apitorrent server"),
            (
                "urls: [https://a.example]",
                "url: https://a.example",
                "in `urls`",
            ),
            ("https", "http", "use https://"),
            ("https://a.example", "{priority: 1}", "missing field `url`"),
            (
                "https://a.example",
                "{url: https://a.example, first: true}",
                "`first`",
            ),
            (
                "https://a.example",
                "{url: https://a.example, transport: quic}",
                "`quic`",
            ),
            (
                "https://a.example",
                "{url: https://a.example, priority: high}",
                "line 2",
            ),
            (
                "https://a.example",
                "{url: https://a.example, proxy: 'ssh://me@a.example'}",
                "socks5h://",
            ),
            (
                "https://a.example",
                "{url: https://a.example, proxy: system, transport: udp}",
                "over TCP",
            ),
            ("  token: secret\n", "", "No API token"),
            ("secret", "", "No API token"),
            ("eth0, eth1", "", "this machine has"),
            ("eth1", "auto", "in a list with others"),
            ("tv:\n", "tv:\n  port: 0\n", "needs a port"),
            ("tv:\n", "tv:\n  mp4: maybe\n", "also"),
            ("secret", "secret\n  token-file: token.txt", "only one"),
            ("tv:", "cache:\n  max-size: 5 MB\ntv:", "at least 1 GiB"),
            ("tv:", "cache:\n  max-size: 5\ntv:", "`5` isn't a size"),
            ("tv:", "cache:\n  folder: films\ntv:", "no copies are kept"),
            (
                "https://a.example",
                "https://a.example, https://a.example/",
                "twice",
            ),
            ("secret", "paste it here", "has spaces"),
            // Also when the whole file is from before.
            ("upstream:", "[upstream]", "line "),
        ] {
            let e = wrong(Some(&LEAST_FILE.replace(from, to)), &[]);
            assert!(e.contains(says), "{e}");
        }
        // The token isn't shown, wherever something is wrong with it.
        for bad in [
            "token: \"secret",
            "token: [secret]",
            "token: {secret: 1}",
            "token: secret: secret",
            "token: !!int secret",
            "token: *secret",
            "token: secret\n  token: secret",
            "token secret",
            "tokens: secret",
            "token:secret",
        ] {
            let e = wrong(Some(&LEAST_FILE.replace("token: secret", bad)), &[]);
            assert!(e.contains("line ") && !e.contains("secret"), "{bad}: {e}");
        }
        let e = wrong(None, &["--config", "no-such-file.yml"]);
        assert!(e.contains("no-such-file.yml"), "{e}");
    }

    #[test]
    fn a_proxy_for_an_address() {
        let list = "
    - {url: https://a.example, priority: 1, proxy: 'socks5h://me:secret@127.0.0.1'}
    - {url: https://a.example, proxy: system}
    - https://a.example";
        let text = LEAST_FILE.replace("[https://a.example]", list);
        let proxies = |c: &Config| {
            let all = c.upstream.addresses.iter();
            all.map(|a| a.proxy.clone()).collect::<Vec<_>>()
        };
        let c = with(Some(&text), &[], None).unwrap();
        let own = "socks5h://me:secret@127.0.0.1:1080".to_owned();
        assert_eq!(proxies(&c), [Some(own), Some("system".to_owned()), None]);
        assert!(!format!("{c:?}").contains("secret"));
        let options = [
            "--upstream",
            "https://a.example proxy=http://127.0.0.1:3128,https://a.example",
        ];
        let c = with(Some(LEAST_FILE), &options, None).unwrap();
        let http = "http://127.0.0.1:3128/".to_owned();
        assert_eq!(proxies(&c), [Some(http), None]);
    }

    #[test]
    fn several_addresses() {
        let list = "
    - url: https://relay.example/torrents
      priority: 1
      transport: udp
    - {url: https://relay.example/torrents, priority: 2, transport: tcp}
    - https://a.example";
        let text = LEAST_FILE.replace("[https://a.example]", list);
        let all = with(Some(&text), &[], None).unwrap().upstream.addresses;
        let relay = |priority, transport| MediaAddress {
            url: "https://relay.example/torrents/".into(),
            priority: Some(priority),
            transport: Some(transport),
            proxy: None,
        };
        let own = servers::address("https://a.example/".into());
        let right = [
            relay(1, MediaTransport::Udp),
            relay(2, MediaTransport::Tcp),
            own,
        ];
        assert_eq!(all, right);

        // The same as an option, in place of those in the file.
        let options = [
            "--upstream",
            "https://relay.example/torrents priority=1 transport=udp",
            "--upstream",
            "https://relay.example/torrents transport=tcp priority=2,https://a.example",
        ];
        let all = with(Some(LEAST_FILE), &options, None).unwrap();
        assert_eq!(all.upstream.addresses, right);
        for bad in ["https://a.example first", "https://a.example priority=x"] {
            assert!(with(Some(LEAST_FILE), &["--upstream", bad], None).is_err());
        }
        // One is a list too.
        let text = LEAST_FILE.replace("[https://a.example]", "https://a.example");
        assert!(with(Some(&text), &[], None).is_err());
    }

    /// Files from before 0.6.8.
    #[test]
    fn toml_works_too() {
        let home = tempfile::tempdir().unwrap();
        let read = |args: &[&str]| {
            let args = std::iter::once(&"apitorrent-dlnad").chain(args);
            Config::read(Args::parse_from(args), None, home.path())
        };
        let old = "[upstream]\nurl = \"https://old.example\"\ntoken = \"secret\"\n[tv]\ninterfaces = [\"eth0\"]\n";
        let at = home.path().join(OLD_FILE);
        std::fs::write(&at, old).unwrap();
        assert_eq!(urls(&read(&[]).unwrap()), ["https://old.example/"]);
        // A new one next to it is the one that counts.
        std::fs::write(home.path().join(FILE), LEAST_FILE).unwrap();
        assert_eq!(urls(&read(&[]).unwrap()), ["https://a.example/"]);
        let named = ["--config", at.to_str().unwrap()];
        assert_eq!(urls(&read(&named).unwrap()), ["https://old.example/"]);

        for (from, to, line) in [("url", "ulr", "line 2"), ("secret\"", "secret", "line 3")] {
            std::fs::write(&at, old.replace(from, to)).unwrap();
            let e = read(&named).unwrap_err();
            assert!(e.contains(line) && !e.contains("secret"), "{e}");
        }
    }

    #[test]
    fn a_token_from_a_file() {
        let text = LEAST_FILE.replace("token: secret", "token-file: token.txt");
        assert_eq!(
            with(Some(&text), &[], None).unwrap().upstream.token,
            "from-a-file"
        );
        let both = with(Some(LEAST_FILE), &["--token-file", "x"], Some("t"));
        assert!(both.unwrap_err().contains(TOKEN));
    }

    /// A test of the web UI (`tvBox.test.tsx`) writes the same file.
    #[test]
    fn a_file_that_the_web_ui_made() {
        let mut c = with(
            Some(include_str!("../tests/from-the-web-ui.yml")),
            &[],
            None,
        )
        .unwrap();
        // The first one again, by a proxy.
        let by_proxy = c.upstream.addresses.pop().unwrap();
        assert_eq!(by_proxy.url, c.upstream.addresses[0].url);
        let proxy = by_proxy.proxy.as_deref();
        assert_eq!(proxy, Some("socks5h://me:p%40ss@127.0.0.1:1080"));
        let more: Vec<_> = c
            .upstream
            .addresses
            .iter()
            .map(|a| (a.priority, a.transport))
            .collect();
        assert_eq!(more, [(None, None), (Some(1), Some(MediaTransport::Udp))]);
        is_all_set(c);
        // The one it made until 0.6.7.
        let home = tempfile::tempdir().unwrap();
        let old = include_str!("../tests/from-the-web-ui.toml");
        std::fs::write(home.path().join(OLD_FILE), old).unwrap();
        is_all_set(Config::read(Args::default(), None, home.path()).unwrap());
    }

    fn is_all_set(c: Config) {
        let both = [
            "https://seedbox.example.org/",
            "https://relay.example.org/torrents/",
        ];
        assert_eq!(urls(&c), both);
        assert_eq!(c.upstream.token, "apt_secret");
        let code = c.upstream.pairing_code.as_deref();
        assert_eq!(code, Some("ABCD-EFGH-IJKL-MNOP-QRST"));
        assert_eq!(c.tvs.interfaces(), ["eth0", "Wi-Fi 2"]);
        assert_eq!((&*c.tvs.name, c.tvs.port), ("The \"Den\"", 8800));
        let limits = c.copies.unwrap().limits;
        assert_eq!((limits.most, limits.floor), (100 << 30, 20 << 30));
    }

    /// Every setting in the example is one, also those that are commented out.
    #[test]
    fn the_example_works() {
        parse(Path::new(FILE), EXAMPLE).unwrap();
        let all: Vec<String> = EXAMPLE
            .lines()
            .map(|l| {
                let (indent, rest) = l.split_at(l.len() - l.trim_start().len());
                let setting = rest.strip_prefix("# ").filter(|s| {
                    // A list's name has nothing behind it.
                    let name = s.split_once(": ").map(|(name, _)| name);
                    let name = name.or(s.strip_suffix(':')).unwrap_or_default();
                    // In a list, too.
                    let name = name.trim_start_matches(['-', ' ']);
                    let fits = |c: char| c.is_ascii_lowercase() || matches!(c, '-' | '4');
                    let explained = ["also", "first", "off"].contains(&name);
                    !name.is_empty() && name.chars().all(fits) && !explained
                });
                format!("{indent}{}", setting.unwrap_or(rest))
            })
            .collect();
        let f = parse(Path::new(FILE), &all.join("\n")).unwrap();
        assert!(f.data_dir.is_some() && f.upstream.token_file.is_some());
        assert!(f.upstream.pairing_code.is_some());
        let urls: Vec<_> = f.upstream.urls.iter().flatten().map(|a| &a.0).collect();
        assert_eq!(urls.len(), 3);
        assert!(urls[2].proxy.is_some());
        assert!(urls[1].priority.is_some() && urls[1].transport.is_some());
        assert!(f.tv.name.is_some() && f.tv.port == Some(8743));
        assert!(matches!(f.tv.mp4, Some(Mp4::Also)) && f.tv.subtitles == Some(true));
        let players: Vec<_> = f.tv.players.into_iter().flatten().collect();
        assert!(matches!(&players[..], [a, b] if a.name.is_some() && b.address.is_some()));
        assert!(f.cache.max_size.is_some() && f.cache.min_free_space.is_some());
        assert!(f.cache.folder.is_some());
    }
}
