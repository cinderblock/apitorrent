use std::fs;

use apitorrent_import::testing::Folder;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};

use super::*;

const PIECE: u64 = 16 << 10;

/// `len` bytes that differ from file to file.
fn data(seed: u32, len: u32) -> Vec<u8> {
    (0..len).map(|i| ((i ^ seed) * 31 % 253) as u8).collect()
}

struct World {
    dir: tempfile::TempDir,
    torrent: Torrent,
    files: Vec<(&'static str, Vec<u8>)>,
}

impl World {
    /// A torrent whose files are all there, on a machine that is a folder here.
    fn new(files: &[(&'static str, u32)], piece: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut b = TorrentBuilder::new("T", Version::V1).piece_length(piece);
        fs::create_dir_all(dir.path().join("there/T")).unwrap();
        let files: Vec<_> = (1..)
            .zip(files)
            .map(|(seed, &(name, len))| (name, data(seed, len)))
            .collect();
        for (name, bytes) in &files {
            b = b.file(FileSource::from_bytes(&[name], bytes.clone()));
            fs::write(dir.path().join("there/T").join(name), bytes).unwrap();
        }
        Self {
            torrent: Torrent::from_bytes(&b.build().unwrap()).unwrap(),
            dir,
            files,
        }
    }

    fn there(&self, name: &str) -> PathBuf {
        self.dir.path().join("there/T").join(name)
    }

    fn here(&self) -> PathBuf {
        self.dir.path().join("here")
    }

    fn ours(&self, skipped: &[usize]) -> Arc<Ours> {
        let placements = (0..self.files.len())
            .map(|i| {
                if skipped.contains(&i) {
                    Placement::Parts
                } else {
                    Placement::Save
                }
            })
            .collect();
        Arc::new(Ours::in_folder(&self.torrent, &self.here(), placements))
    }

    fn theirs(&self, machine: &Arc<Folder>) -> Theirs {
        let path = |name: &str| self.there(name).exists().then(|| format!("/T/{name}"));
        Theirs {
            machine: machine.clone(),
            files: self.files.iter().map(|(name, _)| path(name)).collect(),
            parts: Vec::new(),
        }
    }

    fn machine(&self) -> Arc<Folder> {
        Arc::new(Folder::new(&self.dir.path().join("there")))
    }

    fn is_here(&self, file: usize) -> bool {
        fs::read(self.here().join(file.to_string())).is_ok_and(|b| b == self.files[file].1)
    }
}

async fn all(
    ours: &Arc<Ours>,
    theirs: &Theirs,
    pieces: &Bitfield,
    have: &Mutex<Bitfield>,
) -> Result<Vec<u32>, CopyError> {
    fetch_all(ours, theirs, pieces, have, &AtomicBool::new(false), &|_| {}).await
}

fn none(ours: &Ours) -> Mutex<Bitfield> {
    Mutex::new(Bitfield::new(ours.layout().piece_count()))
}

#[tokio::test]
async fn everything_is_copied_and_counted() {
    let files = [
        ("a", 5_000),
        ("big", 20 << 20),
        ("empty", 0),
        ("b", 300_000),
        ("c", 1),
    ];
    let w = World::new(&files, 256 << 10);
    let ours = w.ours(&[]);
    let have = none(&ours);
    let copied = Mutex::new(0);
    let pieces = Bitfield::full(ours.layout().piece_count());
    let failed = fetch_all(
        &ours,
        &w.theirs(&w.machine()),
        &pieces,
        &have,
        &AtomicBool::new(false),
        &|n| *copied.lock().unwrap() += n,
    )
    .await
    .unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(*copied.lock().unwrap(), ours.layout().total_length());
    ours.finish().unwrap();
    assert!((0..files.len()).all(|i| w.is_here(i)));
    let here = ours.check(&pieces, &AtomicBool::new(false)).unwrap();
    assert!(here.is_full() && have.lock().unwrap().is_full());
}

#[tokio::test]
async fn after_a_lost_connection_the_rest_is_fetched() {
    let w = World::new(&[("a", 100_000), ("b", 40 << 20)], PIECE);
    let ours = w.ours(&[]);
    let pieces = Bitfield::full(ours.layout().piece_count());
    let machine = w.machine();
    machine.breaks_after.store(20 << 20, Ordering::Relaxed);
    let e = all(&ours, &w.theirs(&machine), &pieces, &none(&ours)).await;
    assert!(matches!(e, Err(CopyError::Lost(_))), "{e:?}");
    drop(ours);

    // As after a restart: only the disk knows what was copied.
    let ours = w.ours(&[]);
    let here = ours.check(&pieces, &AtomicBool::new(false)).unwrap();
    let before = here.count_ones();
    assert!(before > 0 && !here.is_full(), "{before}");
    let have = Mutex::new(here);
    let copied = Mutex::new(0);
    let failed = fetch_all(
        &ours,
        &w.theirs(&w.machine()),
        &pieces,
        &have,
        &AtomicBool::new(false),
        &|_| *copied.lock().unwrap() += 1,
    )
    .await
    .unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(*copied.lock().unwrap() + before, pieces.len());
    assert!(w.is_here(0) && w.is_here(1));
}

#[tokio::test]
async fn only_what_is_right_there_is_taken() {
    let w = World::new(&[("a", 100_000), ("b", 50_000), ("c", 100_000)], PIECE);
    // One byte of "a" differs, "b" isn't there, and "c" is cut short.
    let mut bytes = w.files[0].1.clone();
    bytes[20_000] ^= 1;
    fs::write(w.there("a"), bytes).unwrap();
    fs::remove_file(w.there("b")).unwrap();
    fs::write(w.there("c"), &w.files[2].1[..90_000]).unwrap();
    let ours = w.ours(&[]);
    let pieces = Bitfield::full(ours.layout().piece_count());
    let have = none(&ours);
    let failed = all(&ours, &w.theirs(&w.machine()), &pieces, &have)
        .await
        .unwrap();
    // "b" is in pieces 6 to 9, and "c" ends in piece 14 of 16.
    assert_eq!(failed, [1, 6, 7, 8, 9, 14, 15]);
    assert_eq!(have.lock().unwrap().count_ones(), 16 - 7);
}

#[tokio::test]
async fn pieces_it_does_not_say_it_has_are_left() {
    let w = World::new(&[("a", 100_000)], PIECE);
    let ours = w.ours(&[]);
    let mut pieces = Bitfield::new(ours.layout().piece_count());
    pieces.set(2);
    pieces.set(5);
    let have = none(&ours);
    let failed = all(&ours, &w.theirs(&w.machine()), &pieces, &have)
        .await
        .unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(*have.lock().unwrap(), pieces);
}

/// "skipped" is in pieces 1 to 3, and shares the first and the last of them.
const SHARED: [(&str, u32); 3] = [("a", 20_000), ("skipped", 40_000), ("c", 20_000)];

fn without_the_middle() -> Bitfield {
    let mut pieces = Bitfield::full(5);
    pieces.clear(2);
    pieces
}

#[tokio::test]
async fn a_skipped_files_share_comes_from_the_file() {
    let w = World::new(&SHARED, PIECE);
    let ours = w.ours(&[1]);
    let (pieces, have) = (without_the_middle(), none(&ours));
    let failed = all(&ours, &w.theirs(&w.machine()), &pieces, &have)
        .await
        .unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    ours.finish().unwrap();
    assert!(w.is_here(0) && w.is_here(2));
    assert!(!w.here().join("1").exists());
    let here = ours.check(&pieces, &AtomicBool::new(false)).unwrap();
    assert_eq!(here, pieces);
}

#[tokio::test]
async fn a_skipped_files_share_comes_from_the_part_store() {
    let w = World::new(&SHARED, PIECE);
    let whole = fs::read(w.there("skipped")).unwrap();
    fs::remove_file(w.there("skipped")).unwrap();
    // libtorrent's: piece 3 in slot 0, and piece 1 in slot 1.
    let mut store: Vec<u8> = Vec::new();
    for word in [5, 16 << 10, u32::MAX, 1, u32::MAX, 0, u32::MAX] {
        store.extend(u32::to_be_bytes(word));
    }
    store.resize(1024, 0);
    let mut slots = vec![0; 32 << 10];
    slots[..10_848].copy_from_slice(&whole[29_152..]);
    slots[(16 << 10) + 3_616..].copy_from_slice(&whole[..12_768]);
    store.extend(slots);
    let hashes = w.torrent.info.info_hashes();
    let name = format!(".{}.parts", hashes.get_v1().unwrap().to_hex());
    fs::write(w.dir.path().join("there").join(name), store).unwrap();

    let ours = w.ours(&[1]);
    let machine = w.machine();
    let mut theirs = w.theirs(&machine);
    let (pieces, have) = (without_the_middle(), none(&ours));
    let failed = all(&ours, &theirs, &pieces, &have).await.unwrap();
    assert_eq!(failed, [1, 3]);

    let names: Vec<Vec<String>> = w
        .torrent
        .info
        .files
        .iter()
        .map(|f| f.path.clone())
        .collect();
    let copies = w.dir.path().join("copies");
    theirs.parts = fetch_parts(&*machine, &w.torrent, "/", &names, &copies)
        .await
        .unwrap();
    let failed = all(&ours, &theirs, &pieces, &have).await.unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    ours.finish().unwrap();
    assert!(w.is_here(0) && w.is_here(2));
}

#[tokio::test]
async fn it_stops_when_asked() {
    let w = World::new(&[("a", 100_000)], PIECE);
    let ours = w.ours(&[]);
    let pieces = Bitfield::full(ours.layout().piece_count());
    let (stop, theirs) = (AtomicBool::new(true), w.theirs(&w.machine()));
    let e = fetch_all(&ours, &theirs, &pieces, &none(&ours), &stop, &|_| {}).await;
    assert!(matches!(e, Err(CopyError::Stopped)));
}
