//! What is kept between starts, besides the covers and the copies.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use apitorrent_media::Identity;
use serde::{Deserialize, Serialize};

const FILE: &str = "state.json";

#[derive(Debug, Serialize, Deserialize)]
pub struct State {
    /// The UUID that TVs know this server by.
    pub device: String,
    /// The upstream, as it was last set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<Known>,
    /// The upstream's key, which its pairing code named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Pinned>,
    /// The copies' own folder, to delete them when they are to be somewhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copies: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Known {
    /// Starts the ids of all it has, on TVs and among the copies.
    pub id: String,
    pub urls: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Pinned {
    pub pairing_code: String,
    pub key: String,
}

impl State {
    /// What the last start left in `dir`, or a new one.
    pub fn read(dir: &Path) -> Result<Self, String> {
        let file = dir.join(FILE);
        match std::fs::read(&file) {
            // A new identity makes it another server to every TV, so nobody gets one unasked.
            Ok(json) => serde_json::from_slice(&json).map_err(|e| {
                format!(
                    "{} can't be read: {e}. If you delete it, TVs take this for a new server",
                    file.display()
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let new = Self {
                    device: Identity::new().device,
                    server: None,
                    pinned: None,
                    copies: None,
                };
                new.write(dir)?;
                Ok(new)
            }
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub fn write(&self, dir: &Path) -> Result<(), String> {
        let file = dir.join(FILE);
        let json = serde_json::to_vec_pretty(self).expect("the state serializes");
        let written = tempfile::NamedTempFile::new_in(dir).and_then(|mut new| {
            new.write_all(&json)?;
            new.as_file().sync_all()?;
            new.persist(&file)?;
            Ok(())
        });
        written.map_err(|e| format!("{}: {e}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_the_same_server() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = State::read(dir.path()).unwrap();
        assert_eq!(first.device.len(), 36);
        first.copies = Some("copies".into());
        first.write(dir.path()).unwrap();
        let again = State::read(dir.path()).unwrap();
        assert_eq!((again.device, again.copies), (first.device, first.copies));

        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert!(State::read(dir.path()).unwrap_err().contains(FILE));
    }
}
