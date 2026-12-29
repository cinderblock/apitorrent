//! Films, music, and pictures of apitorrent servers, for the TVs at another one.
//!
//! [`servers`] asks another server for what it shares, and passes its files on. [`cache`] keeps
//! copies of what plays, so that a film goes on when the connection doesn't. [`Everything`] is
//! what TVs see of all of it, together with the media a server shares itself ([`Own`]).
//!
//! The daemon uses this, and so does `apitorrent-dlnad`, which has no media of its own. The
//! TVs' side is in `apitorrent-tv`.

pub mod cache;
pub mod covers;
mod everything;
pub mod in_use;
pub mod natural;
pub mod servers;

use apitorrent_text::{Text, text};
use std::time::{SystemTime, UNIX_EPOCH};

use apitorrent_types::media::TvSettings;
use serde::{Deserialize, Serialize};

pub use everything::{Everything, Nothing, Own};

/// The id of the top folder.
pub const ROOT: &str = "0";
/// The most entries in one answer.
pub const MOST_ENTRIES: usize = 1000;
/// How many network interfaces the media server for TVs is for at most.
const MAX_INTERFACES: usize = 16;
const MAX_NAME: usize = 64;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum MediaError {
    NotFound,
    BadSearch,
    /// It is on another server, which can't be asked now.
    Unreachable(Text),
}

impl MediaError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotFound => text!("no such folder or file in the shared media"),
            Self::BadSearch => text!("the search isn't one a player would send"),
            Self::Unreachable(why) => why.clone(),
        }
    }
}

apitorrent_text::told!(MediaError);

impl MediaError {
    /// What the API calls it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::BadSearch => "bad_search",
            Self::Unreachable(_) => "server_unreachable",
        }
    }
}

/// Whether these settings can be used.
pub fn validate_tvs(s: &TvSettings) -> Result<(), Text> {
    if s.name.chars().count() > MAX_NAME || s.name.chars().any(char::is_control) {
        return Err(text!(
            "the name TVs see can have at most {most} characters, all of them printable",
            most = MAX_NAME
        ));
    }
    if s.port == 0 {
        return Err(text!("the media server for TVs needs a port"));
    }
    let interfaces = s.interfaces().len();
    if s.enabled && interfaces == 0 {
        return Err(text!("the media server for TVs needs a network interface"));
    }
    if interfaces > MAX_INTERFACES {
        return Err(text!(
            "the media server for TVs can use at most {most} networks",
            most = MAX_INTERFACES
        ));
    }
    Ok(())
}

/// What stays the same about this server for the TVs that know it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Identity {
    /// Its UUID.
    pub device: String,
    secret: String,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// Whether this is a stored [`Identity`] that can be read.
pub fn is_identity(stored: &str) -> bool {
    serde_json::from_str::<Identity>(stored).is_ok()
}

impl Identity {
    #[expect(clippy::new_without_default, reason = "each is another one")]
    pub fn new() -> Self {
        // A random UUID (version 4).
        let n = rand::random::<u128>() & !(0xf << 76) & !(0x3 << 62) | (4 << 76) | (0x2 << 62);
        let h = format!("{n:032x}");
        Self {
            device: format!(
                "{}-{}-{}-{}-{}",
                &h[..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..]
            ),
            secret: hex::encode(rand::random::<[u8; 32]>()),
        }
    }

    /// The secret behind the ids of what this server shares.
    pub fn secret(&self) -> &str {
        &self.secret
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings() {
        let ok = |s: TvSettings| validate_tvs(&s).is_ok();
        let on = TvSettings {
            enabled: true,
            interface: "eth0".into(),
            ..TvSettings::default()
        };
        assert!(ok(TvSettings::default()) && ok(on.clone()));
        assert!(ok(TvSettings {
            interface: String::new(),
            more_interfaces: vec!["eth1".into()],
            ..on.clone()
        }));
        for bad in [
            TvSettings {
                interface: " ".into(),
                ..on.clone()
            },
            TvSettings {
                more_interfaces: (0..MAX_INTERFACES).map(|i| format!("vlan{i}")).collect(),
                ..on.clone()
            },
            TvSettings {
                port: 0,
                ..on.clone()
            },
            TvSettings {
                name: "a\nb".into(),
                ..on.clone()
            },
            TvSettings {
                name: "x".repeat(65),
                ..on
            },
        ] {
            assert!(!ok(bad.clone()), "{bad:?}");
        }
    }

    #[test]
    fn a_uuid() {
        let i = Identity::new();
        assert_eq!(i.device.len(), 36);
        assert_eq!(i.device.as_bytes()[14], b'4');
        assert!(b"89ab".contains(&i.device.as_bytes()[19]));
        assert!(!format!("{i:?}").contains(&i.secret));
    }
}
