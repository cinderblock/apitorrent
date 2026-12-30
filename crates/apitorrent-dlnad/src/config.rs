//! The settings: options and environment variables, then the config file, then what is usual.

use std::path::{Path, PathBuf};

use apitorrent_media::cache::{LEFT_FREE, Limits};
use apitorrent_types::media::TvSettings;
use clap::{Parser, ValueEnum};
use serde::Deserialize;

use crate::home::AUTO;
use crate::size::Size;

pub const EXAMPLE: &str = include_str!("example.toml");
const FILE: &str = "apitorrent-dlnad.toml";
const DATA_DIR: &str = "apitorrent-dlnad-data";
/// The token isn't an option: other users of this machine can read a program's options.
pub const TOKEN: &str = "APITORRENT_DLNA_TOKEN";

/// Besides its own.
const MAX_OTHER_URLS: usize = 4;
/// A film of an hour takes about this much.
const LEAST: u64 = 1 << 30;

const AFTER_HELP: &str = "\
Set the API token with the environment variable APITORRENT_DLNA_TOKEN or with --token-file (not \
both), or in the config file.

Options and environment variables override the config file. Without --config, it reads \
apitorrent-dlnad.toml next to the program, if there is one.";

/// Shows films, music, and pictures from an apitorrent server elsewhere to the TVs on this network
/// (DLNA). It has no torrents, web UI, or accounts of its own.
#[derive(Debug, Default, Parser)]
#[command(version, about, after_help = AFTER_HELP)]
pub struct Args {
    /// The config file.
    #[arg(long, env = "APITORRENT_DLNA_CONFIG", value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Print a config file with every setting explained, and exit.
    #[arg(long)]
    pub example: bool,

    /// The address of the apitorrent server to show on TVs, such as `https://torrents.example.com`.
    #[arg(long, env = "APITORRENT_DLNA_UPSTREAM", value_name = "URL")]
    upstream: Option<String>,

    /// A file with that server's API token, and nothing else in it.
    #[arg(long, env = "APITORRENT_DLNA_TOKEN_FILE", value_name = "FILE")]
    token_file: Option<PathBuf>,

    /// The pairing code from Settings → HTTPS on that server, if its certificate is self-signed.
    #[arg(long, env = "APITORRENT_DLNA_PAIRING_CODE", value_name = "CODE")]
    pairing_code: Option<String>,

    /// More addresses of the same server, separated by commas. The fastest one is used for copies.
    /// Each gets the token, so add only those you trust.
    #[arg(
        long = "other-url",
        env = "APITORRENT_DLNA_OTHER_URLS",
        value_name = "URL",
        value_delimiter = ','
    )]
    other_urls: Option<Vec<String>>,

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
    upstream: UpstreamPart,
    tv: TvPart,
    cache: CachePart,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
struct UpstreamPart {
    url: Option<String>,
    token: Option<String>,
    token_file: Option<PathBuf>,
    pairing_code: Option<String>,
    other_urls: Option<Vec<String>>,
}

impl std::fmt::Debug for UpstreamPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamPart")
            .field("url", &self.url)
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
    subtitles: Option<bool>,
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
    pub mp4: apitorrent_tv::Mp4,
    /// `None`: no copies are kept.
    pub copies: Option<Copies>,
}

pub struct Upstream {
    pub url: String,
    pub token: String,
    pub pairing_code: Option<String>,
    pub other_urls: Vec<String>,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream")
            .field("url", &self.url)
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
            None => home.join(FILE),
        };
        let file = match std::fs::read_to_string(&at) {
            Ok(text) => Some(parse(&at, &text)?),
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

        let url = args.upstream.or_else(|| f.upstream.url.clone());
        let url = url.ok_or_else(|| {
            missing(
                "No apitorrent server is set",
                "`url` under [upstream]",
                "--upstream",
            )
        })?;
        let url = address(&url)?;
        let token = one_token(token, args.token_file, &f.upstream, near)?;
        let token = token.ok_or_else(|| {
            missing(
                "No API token is set for the server",
                "`token` or `token-file` under [upstream]",
                &format!("{TOKEN} or --token-file"),
            )
        })?;
        let other_urls = args.other_urls.or_else(|| f.upstream.other_urls.clone());
        let other_urls: Vec<String> = other_urls
            .unwrap_or_default()
            .iter()
            .map(|u| address(u))
            .collect::<Result<_, _>>()?;
        if other_urls.len() > MAX_OTHER_URLS {
            return Err(format!(
                "`other-urls` (--other-url) can have at most {MAX_OTHER_URLS} addresses"
            ));
        }
        for (i, u) in other_urls.iter().enumerate() {
            if *u == url {
                return Err(format!(
                    "{u} is the server's `url` already. Remove it from `other-urls` (--other-url)"
                ));
            }
            if other_urls[..i].contains(u) {
                return Err(format!("{u} is in `other-urls` (--other-url) twice"));
            }
        }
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
            return Err(missing(&what, "`interfaces` under [tv]", "--interface"));
        }
        if tvs.interfaces().len() > 1 && tvs.interfaces().contains(&AUTO) {
            return Err(
                "`auto` finds one interface, so it can't be in a list with others".to_owned(),
            );
        }
        apitorrent_media::validate_tvs(&tvs).map_err(|e| e.to_string())?;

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
            return Err("`folder` under [cache] (--cache-folder) needs `max-size` or `min-free-space` too, or no copies are kept".to_owned());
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
                url,
                token,
                pairing_code: code.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty()),
                other_urls,
            },
            tvs,
            mp4: args.mp4.or(f.tv.mp4).unwrap_or(Mp4::Also).into(),
            copies,
        })
    }
}

fn parse(at: &Path, text: &str) -> Result<File, String> {
    toml::from_str(text).map_err(|e| {
        // Not the line itself, which the error would show too: it may be the token's.
        let line = e
            .span()
            .map_or(1, |s| text[..s.start].matches('\n').count() + 1);
        format!("{}, line {line}: {}", at.display(), e.message())
    })
}

fn address(url: &str) -> Result<String, String> {
    apitorrent_client::remote::parse_base_url(url)
        .map(|u| u.to_string())
        .map_err(|e| format!("{url}: {e}"))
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
            return Err("set only one of `token` and `token-file` under [upstream]".to_owned());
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
    use super::*;

    const LEAST_FILE: &str = "[upstream]\nurl = \"https://a.example\"\ntoken = \"secret\"\n[tv]\ninterfaces = [\"eth0\", \"eth1\"]\n";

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

    #[test]
    fn a_file_is_enough_and_so_are_options() {
        let c = with(Some(LEAST_FILE), &[], None).unwrap();
        assert_eq!(c.upstream.url, "https://a.example/");
        assert_eq!(c.upstream.token, "secret");
        assert_eq!(c.tvs.interfaces(), ["eth0", "eth1"]);
        assert_eq!(c.tvs.port, 8743);
        assert_eq!(c.mp4, apitorrent_tv::Mp4::Also);
        assert!(c.copies.is_none());
        assert!(c.data_dir.ends_with(DATA_DIR) && c.data_dir.is_absolute());
        assert!(!format!("{c:?}").contains("secret"));

        let options = ["--upstream", "https://b.example/x", "--interface", "wlan0"];
        let c = with(None, &options, Some("t")).unwrap();
        assert_eq!(c.upstream.url, "https://b.example/x/");
        assert_eq!(c.tvs.interfaces(), ["wlan0"]);

        // Together, the options win.
        let c = with(Some(LEAST_FILE), &options, Some("t")).unwrap();
        assert_eq!(
            (&*c.upstream.url, &*c.upstream.token),
            ("https://b.example/x/", "t")
        );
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

        let text = format!("{LEAST_FILE}[cache]\nmax-size = \"2 GiB\"\nfolder = \"films\"\n");
        let copies = with(Some(&text), &[], None).unwrap().copies.unwrap();
        assert!(copies.within.is_absolute() && copies.within.ends_with("films"));
        assert_eq!(copies.limits.most, 2 << 30);
    }

    #[test]
    fn films_as_mp4() {
        let text = format!("{LEAST_FILE}mp4 = \"first\"\n");
        let mp4 = |args: &[&str]| with(Some(&text), args, None).unwrap().mp4;
        assert_eq!(mp4(&[]), apitorrent_tv::Mp4::First);
        assert_eq!(mp4(&["--mp4", "off"]), apitorrent_tv::Mp4::Off);
        assert_eq!(mp4(&["--mp4", "also"]), apitorrent_tv::Mp4::Also);
    }

    #[test]
    fn subtitles() {
        let text = format!("{LEAST_FILE}subtitles = false\n");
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
            ("url", "ulr", "line 2: unknown field `ulr`"),
            ("https", "http", "use https://"),
            ("token = \"secret\"\n", "", "No API token"),
            ("\"eth0\", \"eth1\"", "", "this machine has"),
            ("eth1", "auto", "in a list with others"),
            ("[tv]\n", "[tv]\nport = 0\n", "needs a port"),
            ("[tv]\n", "[tv]\nmp4 = \"yes\"\n", "`also`, `first`"),
            (
                "token = \"secret\"",
                "token = \"secret\"\ntoken-file = \"token.txt\"",
                "only one",
            ),
            (
                "[tv]",
                "[cache]\nmax-size = \"5 MB\"\n[tv]",
                "at least 1 GiB",
            ),
            ("[tv]", "[cache]\nmax-size = 5\n[tv]", "a size in quotes"),
            (
                "[tv]",
                "[cache]\nfolder = \"films\"\n[tv]",
                "no copies are kept",
            ),
            (
                "[tv]",
                "other-urls = [\"https://a.example/\"]\n[tv]",
                "already",
            ),
            ("\"secret\"", "\"paste it here\"", "has spaces"),
        ] {
            let e = wrong(Some(&LEAST_FILE.replace(from, to)), &[]);
            assert!(e.contains(says), "{e}");
        }
        // The line with the token isn't shown.
        let e = wrong(Some(&LEAST_FILE.replace("\"secret\"", "\"secret")), &[]);
        assert!(e.contains("line 3") && !e.contains("secret"), "{e}");
        let e = wrong(None, &["--config", "no-such-file.toml"]);
        assert!(e.contains("no-such-file.toml"), "{e}");
    }

    #[test]
    fn a_token_from_a_file() {
        let text = LEAST_FILE.replace("token = \"secret\"", "token-file = \"token.txt\"");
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
        let text = include_str!("../tests/from-the-web-ui.toml");
        let c = with(Some(text), &[], None).unwrap();
        assert_eq!(c.upstream.url, "https://seedbox.example.org/");
        assert_eq!(c.upstream.token, "apt_secret");
        let code = c.upstream.pairing_code.as_deref();
        assert_eq!(code, Some("ABCD-EFGH-IJKL-MNOP-QRST"));
        let others = ["https://relay.example.org/torrents/"];
        assert_eq!(c.upstream.other_urls, others);
        assert_eq!(c.tvs.interfaces(), ["eth0", "Wi-Fi 2"]);
        assert_eq!((&*c.tvs.name, c.tvs.port), ("The \"Den\"", 8800));
        let limits = c.copies.unwrap().limits;
        assert_eq!((limits.most, limits.floor), (100 << 30, 20 << 30));
    }

    /// Every setting in the example is one, also those that are commented out.
    #[test]
    fn the_example_works() {
        parse(Path::new(FILE), EXAMPLE).unwrap();
        let all: String = EXAMPLE
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(setting) if setting.contains(" = ") => format!("{setting}\n"),
                _ => format!("{l}\n"),
            })
            .collect();
        let f = parse(Path::new(FILE), &all).unwrap();
        assert!(f.data_dir.is_some() && f.upstream.token_file.is_some());
        assert!(f.upstream.other_urls.is_some() && f.upstream.pairing_code.is_some());
        assert!(f.tv.name.is_some() && f.tv.port == Some(8743));
        assert!(matches!(f.tv.mp4, Some(Mp4::Also)) && f.tv.subtitles == Some(true));
        assert!(f.cache.max_size.is_some() && f.cache.min_free_space.is_some());
        assert!(f.cache.folder.is_some());
    }
}
