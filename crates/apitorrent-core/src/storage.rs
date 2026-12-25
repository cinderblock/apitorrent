//! Which filesystems a space's storage is on, and how full they are (see
//! [`apitorrent_types::storage`]).
//!
//! Each folder is looked up on its own (statvfs, or `GetDiskFreeSpaceExW` on Windows)
//! rather than by listing every mount on the machine: that covers network shares and mapped
//! drives, and a mount the space doesn't use (a hard NFS mount that stopped answering) is
//! never touched. Folders on one filesystem are grouped by device id on Unix, and by drive
//! or share on Windows.

use apitorrent_text::{Text, text};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use apitorrent_types::spaces::SpaceId;
use apitorrent_types::storage::StorageVolume;

use crate::{Core, CoreError};

/// One torrent's bytes, for adding up per filesystem.
#[derive(Debug, Clone)]
pub(crate) struct TorrentBytes {
    pub save_path: PathBuf,
    pub size: u64,
    pub have: u64,
    pub left: u64,
}

impl Core {
    /// The filesystems holding space `space`'s storage folders and its torrents, sorted by
    /// where they're mounted. Reads the disks, on a blocking thread.
    pub async fn storage_volumes(&self, space: SpaceId) -> Result<Vec<StorageVolume>, CoreError> {
        let s = self.space(space)?;
        let base = self.download_dir(space);
        let mut locations: Vec<PathBuf> =
            s.settings.storage_roots.iter().map(PathBuf::from).collect();
        locations.extend(s.settings.folder_rules.iter().map(|r| base.join(&r.folder)));
        locations.push(base);
        let torrents = self.torrent_bytes(space);
        Ok(
            tokio::task::spawn_blocking(move || volumes(&locations, &torrents))
                .await
                .expect("reading the storage volumes panicked"),
        )
    }

    /// The bytes of each of the space's torrents, by save path. A magnet still fetching
    /// its metadata counts with no bytes.
    fn torrent_bytes(&self, space: SpaceId) -> Vec<TorrentBytes> {
        let mut out: Vec<TorrentBytes> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(k, _)| k.space == space)
            .map(|(_, e)| {
                let stats = e.handle.stats();
                let size = e.torrent.info.content_length();
                let part = |pieces: u32| {
                    if stats.pieces_total == 0 {
                        0
                    } else {
                        let bytes =
                            u128::from(size) * u128::from(pieces) / u128::from(stats.pieces_total);
                        u64::try_from(bytes).unwrap_or(u64::MAX)
                    }
                };
                TorrentBytes {
                    save_path: e.save_path.clone(),
                    size,
                    have: part(stats.pieces_have),
                    left: part(stats.wanted_total.saturating_sub(stats.wanted_have)),
                }
            })
            .collect();
        out.extend(
            self.inner
                .pending
                .read()
                .expect("pending lock poisoned")
                .iter()
                .filter(|(k, _)| k.space == space)
                .map(|(_, p)| TorrentBytes {
                    save_path: p.save_path.clone(),
                    size: 0,
                    have: 0,
                    left: 0,
                }),
        );
        out
    }
}

/// The filesystem a folder is on.
#[derive(Debug, Clone)]
struct Probe {
    /// Same for every folder on the filesystem.
    key: String,
    mount_point: PathBuf,
}

/// Group `locations` and `torrents` by filesystem and read each one's size and free space.
pub(crate) fn volumes(locations: &[PathBuf], torrents: &[TorrentBytes]) -> Vec<StorageVolume> {
    let mut probes: HashMap<PathBuf, Result<Probe, Text>> = HashMap::new();
    let mut by_key: HashMap<String, StorageVolume> = HashMap::new();
    let mut lookup = |dir: &Path| -> (String, Result<PathBuf, Text>) {
        let found = probes
            .entry(dir.to_path_buf())
            .or_insert_with(|| probe(dir))
            .clone();
        match found {
            Ok(p) => (p.key, Ok(p.mount_point)),
            // A folder that can't be read is its own entry, so its error shows.
            Err(e) => (format!("error:{}", dir.display()), Err(e)),
        }
    };
    let mut volume = |key: String, found: Result<PathBuf, Text>, dir: &Path| -> String {
        by_key.entry(key.clone()).or_insert_with(|| match found {
            Ok(mount) => read_volume(&mount),
            Err(e) => empty_volume(dir.display().to_string(), Some(e)),
        });
        key
    };
    let mut where_is: Vec<(String, Option<&Path>, Option<&TorrentBytes>)> = Vec::new();
    for dir in locations {
        let (key, found) = lookup(dir);
        where_is.push((volume(key, found, dir), Some(dir), None));
    }
    for t in torrents {
        let (key, found) = lookup(&t.save_path);
        where_is.push((volume(key, found, &t.save_path), None, Some(t)));
    }
    let mut locations_by_key: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (key, dir, torrent) in where_is {
        let v = by_key.get_mut(&key).expect("every key has a volume");
        if let Some(dir) = dir {
            locations_by_key
                .entry(key)
                .or_default()
                .insert(dir.display().to_string());
        }
        if let Some(t) = torrent {
            v.torrents = v.torrents.saturating_add(1);
            v.torrents_size = v.torrents_size.saturating_add(t.size);
            v.torrents_have = v.torrents_have.saturating_add(t.have);
            v.torrents_left = v.torrents_left.saturating_add(t.left);
        }
    }
    for (key, locs) in locations_by_key {
        if let Some(v) = by_key.get_mut(&key) {
            v.locations = locs.into_iter().collect();
        }
    }
    let mut out: Vec<StorageVolume> = by_key.into_values().collect();
    out.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    out
}

fn empty_volume(mount_point: String, error: Option<Text>) -> StorageVolume {
    StorageVolume {
        mount_point,
        device: None,
        file_system: None,
        total: 0,
        free: 0,
        available: 0,
        locations: Vec::new(),
        torrents: 0,
        torrents_size: 0,
        torrents_have: 0,
        torrents_left: 0,
        error,
    }
}

/// The size and free space of the filesystem mounted at `mount`.
fn read_volume(mount: &Path) -> StorageVolume {
    let name = mount.display().to_string();
    match fs4::statvfs(mount) {
        Ok(st) => {
            let (device, file_system) = mount_source(mount).unzip();
            StorageVolume {
                device,
                file_system,
                total: st.total_space(),
                free: st.free_space(),
                available: st.available_space(),
                ..empty_volume(name, None)
            }
        }
        Err(e) => empty_volume(name, Some(Text::from(e))),
    }
}

/// How much may still be written to the disk `dir` is (or will be) on.
pub(crate) fn available(dir: &Path) -> Result<u64, Text> {
    let at = existing(dir)?;
    fs4::available_space(&at).map_err(|e| text!("{path}", path = at.display(); e))
}

/// Whether both are (or will be) on one disk. `false` when that can't be told.
pub(crate) fn same_volume(a: &Path, b: &Path) -> bool {
    matches!((probe(a), probe(b)), (Ok(a), Ok(b)) if a.key == b.key)
}

/// Which disk `dir` is (or will be) on: the same for every folder on it.
pub(crate) fn volume(dir: &Path) -> Result<String, Text> {
    probe(dir).map(|p| p.key)
}

/// `dir`, or the nearest of its parents that exists (a download folder not made yet is
/// on its parent's filesystem).
fn existing(dir: &Path) -> Result<PathBuf, Text> {
    let mut at = Some(dir);
    while let Some(p) = at {
        match std::fs::metadata(p) {
            Ok(_) => return Ok(p.to_path_buf()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => at = p.parent(),
            Err(e) => return Err(text!("{path}", path = p.display(); e)),
        }
    }
    Err(text!(
        "{dir}: no part of the path exists",
        dir = dir.display()
    ))
}

/// The filesystem `dir` is on: the device it's on, and the topmost folder still on that
/// device (where it's mounted). Symbolic links are followed first, so a link to another
/// disk counts on that disk.
#[cfg(unix)]
fn probe(dir: &Path) -> Result<Probe, Text> {
    use std::os::unix::fs::MetadataExt as _;
    let at = existing(dir)?;
    let at = std::fs::canonicalize(&at).map_err(|e| text!("{path}", path = at.display(); e))?;
    let dev = std::fs::metadata(&at)
        .map_err(|e| text!("{path}", path = at.display(); e))?
        .dev();
    let mut mount = at.as_path();
    while let Some(parent) = mount.parent() {
        match std::fs::metadata(parent) {
            Ok(m) if m.dev() == dev => mount = parent,
            _ => break,
        }
    }
    Ok(Probe {
        key: format!("dev:{dev}"),
        mount_point: mount.to_path_buf(),
    })
}

/// The filesystem `dir` is on: its drive (`D:\`) or share (`\\nas\media\`). A volume
/// mounted into a folder of another counts as the drive it's mounted on.
#[cfg(windows)]
fn probe(dir: &Path) -> Result<Probe, Text> {
    use std::path::Component;
    let at = existing(dir)?;
    let mut root = PathBuf::new();
    for c in at.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => root.push(c.as_os_str()),
            _ => break,
        }
    }
    if root.as_os_str().is_empty() {
        return Err(text!("{path} isn't an absolute path", path = dir.display()));
    }
    // Drive letters and share names aren't case-sensitive.
    let key = format!("root:{}", root.display().to_string().to_lowercase());
    Ok(Probe {
        key,
        mount_point: root,
    })
}

/// What is mounted at `mount` and the filesystem's type, from `/proc/self/mountinfo`.
#[cfg(target_os = "linux")]
fn mount_source(mount: &Path) -> Option<(String, String)> {
    let table = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    find_mount(&table, &mount.display().to_string())
}

#[cfg(not(target_os = "linux"))]
fn mount_source(_mount: &Path) -> Option<(String, String)> {
    None
}

/// The source and type of the mount at `mount` in a mountinfo table: its last line for
/// that mount point, the one on top. Fields: id, parent, major:minor, root, mount point,
/// options, optional fields, `-`, type, source, super options; spaces and other special
/// characters in paths are octal escapes (`\040`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn find_mount(table: &str, mount: &str) -> Option<(String, String)> {
    table.lines().rev().find_map(|line| {
        let (head, tail) = line.split_once(" - ")?;
        let point = head.split(' ').nth(4)?;
        let mut tail = tail.split(' ');
        let (fs, source) = (tail.next()?, tail.next()?);
        (unescape(point) == mount).then(|| (unescape(source), fs.to_owned()))
    })
}

/// Undo mountinfo's octal escapes (`\040` is a space).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 4 <= b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_lines() {
        let table = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
40 22 0:35 / /mnt/my\\040disk rw,relatime shared:20 - xfs /dev/sdb1 rw
41 22 0:36 / /mnt/nas rw - nfs4 nas:/export rw
42 22 0:37 / /mnt/nas rw - tmpfs tmpfs rw
";
        assert_eq!(
            find_mount(table, "/"),
            Some(("/dev/sda1".into(), "ext4".into()))
        );
        assert_eq!(
            find_mount(table, "/mnt/my disk"),
            Some(("/dev/sdb1".into(), "xfs".into()))
        );
        // The last mount on a point is the one in use.
        assert_eq!(
            find_mount(table, "/mnt/nas"),
            Some(("tmpfs".into(), "tmpfs".into()))
        );
        assert_eq!(find_mount(table, "/mnt/none"), None);
    }

    #[test]
    fn groups_folders_and_torrents_by_filesystem() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir(&a).unwrap();
        // `b` doesn't exist yet: it counts on its parent's filesystem.
        let t = |p: &Path, size, have, left| TorrentBytes {
            save_path: p.to_path_buf(),
            size,
            have,
            left,
        };
        let v = volumes(
            &[a.clone(), b.clone()],
            &[t(&a, 100, 40, 60), t(&b, 50, 50, 0)],
        );
        assert_eq!(v.len(), 1, "{v:?}");
        let v = &v[0];
        assert_eq!(v.error, None);
        assert!(
            v.total > 0 && v.free <= v.total && v.available <= v.total,
            "{v:?}"
        );
        assert_eq!(v.locations.len(), 2);
        assert_eq!(
            (
                v.torrents,
                v.torrents_size,
                v.torrents_have,
                v.torrents_left
            ),
            (2, 150, 90, 60)
        );
        assert!(a.starts_with(&v.mount_point) || cfg!(unix), "{v:?}");
    }

    #[test]
    fn a_folder_that_cant_be_read_says_why() {
        // A relative path with nothing of it on disk.
        let v = volumes(&[PathBuf::from("no-such-folder-apitorrent/x")], &[]);
        assert_eq!(v.len(), 1);
        assert!(v[0].error.is_some(), "{v:?}");
        assert_eq!(v[0].total, 0);
    }
}
