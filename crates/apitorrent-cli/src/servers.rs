//! The servers someone signed in to, and the secrets that sign them in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use apitorrent_client::{Remote, Token, Trust};
use apitorrent_text::{Text, text};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::api::Api;
use crate::args::Global;
use crate::output::{self, labeled};
use crate::private_file;
use crate::problem::{Problem, Result};

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Servers {
    /// The one to use when none is named.
    #[serde(default)]
    pub(crate) default: Option<String>,
    #[serde(default)]
    pub(crate) servers: BTreeMap<String, Server>,
}

/// Not `Debug`: it holds the token.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Server {
    pub(crate) url: String,
    pub(crate) trust: Trust,
    /// An API token, or the credential of the device this computer is.
    pub(crate) token: String,
    /// The device's id on the server, for signing out.
    #[serde(default)]
    pub(crate) device: Option<String>,
}

/// The file the sign-ins are in.
pub(crate) fn file(global: &Global) -> Result<PathBuf> {
    if let Some(f) = &global.servers_file {
        return Ok(f.clone());
    }
    directories::ProjectDirs::from("", "", "apitorrent")
        .map(|d| d.config_dir().join("servers.json"))
        .ok_or_else(|| Problem::Failed(say!("this user has no home folder to keep sign-ins in")))
}

/// What went wrong with the file at `path`.
pub(crate) fn at(path: &Path, e: &(dyn std::error::Error + 'static)) -> Problem {
    let why = output::text(&Text::of(e));
    Problem::Failed(format!("{} {why}", labeled(path.display())))
}

fn not_signed_in() -> Problem {
    let command = "apitorrent login ADDRESS";
    Problem::SignIn(say!(
        "not signed in to any server. Sign in with: {command}",
        command
    ))
}

impl Servers {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        match private_file::read(path).map_err(|e| at(path, &e))? {
            Some(data) => serde_json::from_slice(&data).map_err(|e| at(path, &e)),
            None => Ok(Self::default()),
        }
    }

    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        let mut data = serde_json::to_vec_pretty(self).map_err(|e| at(path, &e))?;
        data.push(b'\n');
        private_file::write(path, &data).map_err(|e| at(path, &e))
    }

    /// The server called `wanted`, or at that address; without `wanted`, the default one.
    pub(crate) fn find(&self, wanted: Option<&str>) -> Result<(&str, &Server)> {
        let Some(wanted) = wanted.or(self.default.as_deref()) else {
            return Err(not_signed_in());
        };
        let address = address(wanted);
        self.servers
            .iter()
            .find(|(name, s)| {
                *name == wanted || address.is_some() && crate::servers::address(&s.url) == address
            })
            .map(|(name, s)| (name.as_str(), s))
            .ok_or_else(|| {
                Problem::SignIn(say!(
                    "not signed in to {server}. Sign in with: {command}",
                    server = wanted,
                    command = "apitorrent login ADDRESS"
                ))
            })
    }
}

/// `text` as a server's address: `https://host/torrents` and `https://host/torrents/` are the
/// same one. A name isn't one.
pub(crate) fn address(text: &str) -> Option<Url> {
    if !text.contains("://") {
        return None;
    }
    let mut url = Url::parse(text).ok()?;
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Some(url)
}

/// The server a command is for, ready to be asked.
pub(crate) fn connect(global: &Global) -> Result<Api> {
    let space = global.space.as_deref();
    let servers = Servers::load(&file(global)?)?;
    let wanted = global.server.as_deref();
    let Some(token_file) = &global.token_file else {
        let (_, server) = servers.find(wanted)?;
        let token = Token::new(server.token.as_str());
        let remote = Remote::new(&server.url, &server.trust, Some(token))?;
        return Api::new(remote, space);
    };
    // Whoever made this file chose who can read it: a container's secrets are often readable to
    // all in it.
    let text = std::fs::read_to_string(token_file).map_err(|e| at(token_file, &e))?;
    let token = text.trim();
    if token.is_empty() {
        return Err(at(token_file, &text!("the file is empty")));
    }
    // A server known here keeps how it is trusted; any other needs a certificate that this
    // computer trusts.
    let (url, trust) = match (servers.find(wanted), wanted) {
        (Ok((_, s)), _) => (s.url.clone(), s.trust.clone()),
        (Err(_), Some(new)) if address(new).is_some() => (new.to_owned(), Trust::Os),
        (Err(e), Some(_)) => return Err(e),
        (Err(_), None) => {
            return Err(Problem::Usage(say!(
                "say which server the token is for: --server https://…, or APITORRENT_SERVER"
            )));
        }
    };
    Api::new(Remote::new(&url, &trust, Some(Token::new(token)))?, space)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(url: &str) -> Server {
        Server {
            url: url.into(),
            trust: Trust::Os,
            token: "apt_x".into(),
            device: None,
        }
    }

    #[test]
    fn a_server_is_found_by_name_or_address() {
        let mut s = Servers::default();
        assert!(matches!(s.find(None), Err(Problem::SignIn(_))));
        s.servers
            .insert("home".into(), server("https://a.example/t/"));
        s.servers.insert("box".into(), server("https://b.example/"));
        s.default = Some("box".into());
        let name = |wanted| s.find(wanted).map(|(n, _)| n.to_owned());
        assert_eq!(name(None), Ok("box".into()));
        assert_eq!(name(Some("home")), Ok("home".into()));
        assert_eq!(name(Some("https://a.example/t")), Ok("home".into()));
        assert_eq!(name(Some("https://b.example")), Ok("box".into()));
        assert!(matches!(
            name(Some("https://c.example")),
            Err(Problem::SignIn(_))
        ));
    }

    #[test]
    fn the_file_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.json");
        assert!(Servers::load(&path).unwrap().servers.is_empty());
        let mut s = Servers::default();
        s.servers
            .insert("home".into(), server("https://a.example/"));
        s.save(&path).unwrap();
        let back = Servers::load(&path).unwrap();
        assert_eq!(back.servers["home"].token, "apt_x");
        private_file::write(&path, b"{").unwrap();
        assert!(matches!(Servers::load(&path), Err(Problem::Failed(_))));
    }
}
