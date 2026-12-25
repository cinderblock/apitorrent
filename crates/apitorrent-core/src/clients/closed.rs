//! Taking torrents over from a client that isn't asked to stop them (µTorrent and
//! BitTorrent): only once it is closed.
//!
//! Its files don't say soon enough that a torrent was stopped or started there, so while it
//! runs, every torrent on its list counts as running. One that isn't on the list any more was
//! removed there.

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};

use apitorrent_import::system::{Places, Running};
use apitorrent_import::utorrent::{self, Install, discover};
use apitorrent_types::{ClientKind, ClientReach};

use super::{Host, TakeOver};

/// Whether `ids` can be started here.
///
/// # Errors
///
/// A message for the user: the client runs, and has some of them.
pub async fn pause(
    host: &Host,
    kind: ClientKind,
    dir: &Path,
    ids: &[String],
) -> Result<TakeOver, Text> {
    if ids.is_empty() {
        return Ok(TakeOver::Paused);
    }
    match held(host, kind, dir, ids).await? {
        Held::NotRunning => Ok(TakeOver::NotRunning),
        Held::None => Ok(TakeOver::Paused),
    }
}

/// Whether the client is out of the way.
pub async fn probe(host: &Host, kind: ClientKind, dir: &Path) -> ClientReach {
    let dir = dir.to_path_buf();
    let reach = host.read(move |places| {
        let places = places(kind);
        if is_running(&places, kind, &dir) {
            ClientReach::Unreachable {
                message: close_it(&places, kind, &dir),
            }
        } else {
            ClientReach::NotRunning
        }
    });
    reach
        .await
        .unwrap_or_else(|message| ClientReach::Unreachable { message })
}

/// Before torrents taken over earlier start here again: make sure the client doesn't run any
/// of `ids`.
///
/// Returns the ids it has let go of for good: those it no longer has, or all of them when its
/// folder is gone. One that isn't running releases nothing: it may start again.
///
/// # Errors
///
/// As [`pause`]: the caller must then leave its copies stopped.
pub async fn recheck(
    host: &Host,
    kind: ClientKind,
    dir: &Path,
    ids: &[String],
) -> Result<Vec<String>, Text> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    match held(host, kind, dir, ids).await? {
        Held::None => Ok(ids.to_vec()),
        Held::NotRunning => {
            let gone = host.is_here()
                && matches!(
                    std::fs::metadata(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound
                );
            Ok(if gone { ids.to_vec() } else { Vec::new() })
        }
    }
}

enum Held {
    NotRunning,
    /// It runs, and has none of them.
    None,
}

async fn held(host: &Host, kind: ClientKind, dir: &Path, ids: &[String]) -> Result<Held, Text> {
    let (dir, ids) = (dir.to_path_buf(), ids.to_vec());
    host.read(move |places| held_on(&places(kind), kind, &dir, &ids))
        .await?
}

fn held_on(places: &Places, kind: ClientKind, dir: &Path, ids: &[String]) -> Result<Held, Text> {
    if !is_running(places, kind, dir) {
        tracing::info!(
            client = %kind,
            dir = %dir.display(),
            "it isn't running with this folder"
        );
        return Ok(Held::NotRunning);
    }
    // Without its list, not finding one says nothing.
    let has_some = Install::locate(&places.files, dir)
        .filter(|i| i.files.is_file(&i.dir.join("resume.dat")))
        .map_or(Ok(true), |install| {
            utorrent::listed(&install, ids).map(|listed| !listed.is_empty())
        })
        .map_err(|e| text!("couldn't read what {kind} has", kind; e))?;
    if has_some {
        Err(close_it(places, kind, dir))
    } else {
        Ok(Held::None)
    }
}

fn is_running(places: &Places, kind: ClientKind, dir: &Path) -> bool {
    !matches!(discover::running(kind, places, dir), Running::No)
}

fn close_it(places: &Places, kind: ClientKind, dir: &Path) -> Text {
    let dir: PathBuf =
        Install::locate(&places.files, dir).map_or_else(|| dir.to_path_buf(), |i| i.dir);
    text!(
        "{kind} runs with {dir}. Close it, so that only one of the two runs these torrents",
        kind,
        dir = dir.display()
    )
}

#[cfg(test)]
mod tests {
    use apitorrent_bencode::OwnedValue;

    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const KIND: ClientKind = ClientKind::Utorrent;

    /// A µTorrent Server's folder with torrent [`A`], and a `/proc` to run it in.
    struct Machine {
        root: tempfile::TempDir,
        places: Places,
    }

    impl Machine {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let at = |name: &str| root.path().join(name);
            for d in ["proc", "settings"] {
                std::fs::create_dir(at(d)).unwrap();
            }
            let list = OwnedValue::dict().insert(
                "a.torrent",
                OwnedValue::dict()
                    .insert("info", vec![0xAAu8; 20])
                    .insert("started", 0i64),
            );
            std::fs::write(at("settings/resume.dat"), list.to_bytes()).unwrap();
            let places = Places {
                proc: Some(at("proc")),
                ..Places::default()
            };
            Self { root, places }
        }

        fn host(&self) -> Host {
            Host::here().looking_in(self.places.clone())
        }

        fn dir(&self) -> PathBuf {
            self.root.path().join("settings")
        }

        fn start(&self) {
            let process = self.root.path().join("proc/42");
            std::fs::create_dir(&process).unwrap();
            let command = format!(
                "/opt/utorrent/utserver\0-settingspath\0{}\0",
                self.dir().display()
            );
            std::fs::write(process.join("cmdline"), command).unwrap();
        }

        async fn pause(&self, id: &str) -> Result<TakeOver, Text> {
            pause(&self.host(), KIND, &self.dir(), &[id.to_owned()]).await
        }

        async fn recheck(&self, id: &str) -> Result<Vec<String>, Text> {
            recheck(&self.host(), KIND, &self.dir(), &[id.to_owned()]).await
        }
    }

    #[tokio::test]
    async fn a_closed_client_gives_its_torrents() {
        let m = Machine::new();
        assert_eq!(m.pause(A).await, Ok(TakeOver::NotRunning));
        assert_eq!(
            probe(&m.host(), KIND, &m.dir()).await,
            ClientReach::NotRunning
        );
        // It may start again, so it keeps its claim until its folder is gone.
        assert_eq!(m.recheck(A).await, Ok(Vec::new()));
        std::fs::remove_file(m.dir().join("resume.dat")).unwrap();
        std::fs::remove_dir(m.dir()).unwrap();
        assert_eq!(m.recheck(A).await, Ok(vec![A.to_owned()]));
    }

    /// Stopped by its list or not: the list may be old.
    #[tokio::test]
    async fn a_running_client_keeps_what_it_has() {
        let m = Machine::new();
        m.start();
        let e = m.pause(A).await.unwrap_err();
        assert!(e.to_string().starts_with("µTorrent runs with "), "{e}");
        assert!(e.to_string().contains(". Close it, "), "{e}");
        assert_eq!(m.recheck(A).await, Err(e.clone()));
        assert_eq!(
            probe(&m.host(), KIND, &m.dir()).await,
            ClientReach::Unreachable { message: e }
        );
        // The other client has nothing to do with it.
        assert!(!is_running(&m.places, ClientKind::Bittorrent, &m.dir()));
    }

    #[tokio::test]
    async fn one_removed_there_is_free() {
        let m = Machine::new();
        m.start();
        assert_eq!(m.pause(B).await, Ok(TakeOver::Paused));
        assert_eq!(m.recheck(B).await, Ok(vec![B.to_owned()]));
        // Without its list, there is no telling.
        std::fs::remove_file(m.dir().join("resume.dat")).unwrap();
        assert!(m.pause(B).await.is_err());
    }
}
