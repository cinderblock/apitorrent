//! The content library: reusing files other torrents already have.
//!
//! When a torrent is added, each of its files is looked for among the files of the
//! torrents already here. A match is linked into the new torrent's save path (a hard link,
//! or a copy across volumes), so it isn't downloaded again, and the old torrent keeps
//! seeding its own copy. The new torrent then checks its files as usual: pieces that
//! verify are kept, and any that don't are downloaded. Linked files are copy-on-write in
//! the engine, so a torrent never changes another torrent's file through a link.
//!
//! How a candidate is trusted:
//!
//! - **v2 and hybrid files**: the same `pieces root` and length mean the same content.
//! - **Otherwise**: the same length, preferring the same name. Up to [`SAMPLES`] pieces
//!   that lie wholly inside the file are read from the candidate at the new torrent's
//!   alignment and checked against its hashes (v1 or v2). All passing is a full match,
//!   which is hard-linked. Some passing is a **partial** match (a repack that changed one
//!   part, say): the file is cloned or copied, never linked, and the check after that
//!   keeps the pieces that verify, so only the rest is downloaded. Files too small to hold
//!   a whole piece need a matching name; the check after linking settles it.
//!
//! See `docs/architecture.md`, "Content library".

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::verify::{PieceHashes, Verdict};
use apitorrent_metainfo::Torrent;

/// How many pieces of a candidate are checked before trusting it.
pub const SAMPLES: usize = 8;
/// How many same-length candidates are read for one file, same-named ones first.
pub const MAX_CANDIDATES: usize = 32;

/// A torrent whose files may be reused.
#[derive(Debug, Clone)]
pub struct Source {
    pub id: String,
    pub torrent: Arc<Torrent>,
    /// Where each file is on disk, or `None` where it isn't in the save path (deselected).
    pub paths: Vec<Option<PathBuf>>,
    pub have: Bitfield,
    /// Fingerprints of the files (see `crate::fingerprint`), giving a `pieces root` to
    /// files whose torrent has none. Empty when there are none. One is used only if the
    /// file still has the size and time it was fingerprinted at.
    pub fingerprints: Vec<Option<crate::fingerprint::Fingerprint>>,
}

impl Source {
    /// Whether file `i` is completely downloaded: every piece it touches is had.
    fn complete(&self, layout: &Layout, i: usize) -> bool {
        layout.file_pieces(i).all(|p| self.have.get(p))
    }
}

/// One file of the new torrent and where it can come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub file: usize,
    pub source_id: String,
    pub source_file: usize,
    pub from: PathBuf,
    /// Every checked piece passed (or the roots matched), so it is hard-linked. A partial
    /// match is cloned or copied instead. Either way, only the new torrent's own check
    /// proves the bytes (see [`supersede_candidates`]).
    pub full: bool,
    pub by: MatchedBy,
}

/// What a match rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchedBy {
    /// The torrents' `pieces root`s agree. No I/O.
    Root,
    /// The new torrent's root agrees with a fingerprint of the file. No I/O.
    Fingerprint,
    /// Pieces read from the file checked out against the new torrent's hashes.
    Pieces,
    /// The same name and length, and no whole piece to check. The check after linking
    /// settles it.
    Name,
}

/// How a match was put in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linked {
    /// Shares the source's file: copy-on-write in the engine.
    HardLink,
    /// A copy-on-write clone (Btrfs, XFS, APFS, ReFS): a private file sharing extents.
    Reflink,
    /// A private copy.
    Copy,
}

impl Linked {
    /// Whether the file is shared with the source, so writes must not go through it.
    pub fn shared(self) -> bool {
        matches!(self, Self::HardLink)
    }
}

/// What checking a candidate's pieces found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fit {
    /// Every checked piece passed.
    Full,
    /// Some passed: `passed` of `checked`.
    Partial { passed: usize, checked: usize },
    /// None passed.
    Different,
    /// No piece could be checked (the file holds no whole piece).
    Unknown,
}

/// Find existing complete copies of the new torrent's files. `targets` is where each file
/// of the new torrent would go; files already there, and files with priority 0, are left
/// alone. With `partial`, files that match only in places are returned too (see
/// [`Match::full`]).
pub fn find_matches(
    new: &Torrent,
    targets: &[PathBuf],
    priorities: &[u8],
    sources: &[Source],
    partial: bool,
) -> Vec<Match> {
    let layout = Layout::from_info(&new.info);
    let hashes = PieceHashes::new(new);
    let source_layouts: Vec<Layout> = sources
        .iter()
        .map(|s| Layout::from_info(&s.torrent.info))
        .collect();
    // Index the sources' complete files by root and by length.
    let mut by_root = HashMap::new();
    let mut by_length: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();
    for (si, s) in sources.iter().enumerate() {
        for (fi, f) in s.torrent.info.files.iter().enumerate() {
            if f.is_pad() || f.length == 0 || s.paths.get(fi).is_none_or(Option::is_none) {
                continue;
            }
            if !s.complete(&source_layouts[si], fi) {
                continue;
            }
            if let Some(root) = f.pieces_root {
                by_root.entry((root, f.length)).or_insert((si, fi, false));
            } else if let Some(fp) = s.fingerprints.get(fi).copied().flatten()
                && fp.size == f.length
            {
                by_root
                    .entry((fp.pieces_root, f.length))
                    .or_insert((si, fi, true));
            }
            by_length.entry(f.length).or_default().push((si, fi));
        }
    }

    let mut out = Vec::new();
    for (i, f) in new.info.files.iter().enumerate() {
        if f.is_pad() || f.length == 0 || priorities.get(i) == Some(&0) || targets[i].exists() {
            continue;
        }
        let found = f
            .pieces_root
            .and_then(|r| by_root.get(&(r, f.length)).copied())
            .filter(|&(si, fi, from_fingerprint)| {
                // A fingerprint is only good while the file is unchanged since.
                !from_fingerprint
                    || sources[si].fingerprints[fi].is_some_and(|fp| {
                        fp.current(sources[si].paths[fi].as_ref().expect("indexed with a path"))
                    })
            })
            .map(|(si, fi, fp)| {
                let by = if fp {
                    MatchedBy::Fingerprint
                } else {
                    MatchedBy::Root
                };
                ((si, fi), true, by)
            })
            .or_else(|| {
                let name = f.path.last();
                let mut cands = by_length.get(&f.length).cloned().unwrap_or_default();
                // Same name first.
                cands.sort_by_key(|&(si, fi)| {
                    sources[si].torrent.info.files[fi].path.last() != name
                });
                let mut best: Option<((usize, usize), f64)> = None;
                // Each candidate costs reads, so a length shared by many files (a library of
                // same-size samples, say) is capped. Roots and fingerprints aren't.
                for (si, fi) in cands.into_iter().take(MAX_CANDIDATES) {
                    let same_name = sources[si].torrent.info.files[fi].path.last() == name;
                    let from = sources[si].paths[fi]
                        .as_ref()
                        .expect("indexed only with a path");
                    match check_pieces(&hashes, &layout, f.offset, f.length, i, from) {
                        Fit::Full => return Some(((si, fi), true, MatchedBy::Pieces)),
                        Fit::Unknown if same_name => {
                            return Some(((si, fi), true, MatchedBy::Name));
                        }
                        Fit::Partial { passed, checked } if partial => {
                            #[allow(clippy::cast_precision_loss)]
                            let score = passed as f64 / checked as f64;
                            if best.is_none_or(|(_, b)| score > b) {
                                best = Some(((si, fi), score));
                            }
                        }
                        _ => {}
                    }
                }
                best.map(|(c, _)| (c, false, MatchedBy::Pieces))
            });
        if let Some(((si, fi), full, by)) = found {
            out.push(Match {
                file: i,
                source_id: sources[si].id.clone(),
                source_file: fi,
                from: sources[si].paths[fi]
                    .clone()
                    .expect("indexed only with a path"),
                full,
                by,
            });
        }
    }
    out
}

/// The pieces [`check_pieces`] reads for file `i` (at `offset`, `length` bytes): up to
/// [`SAMPLES`] of those lying wholly inside the file, spread evenly from the first such
/// piece to the last. Empty when the file holds no whole piece.
fn sample_pieces(layout: &Layout, offset: u64, length: u64, i: usize) -> Vec<u32> {
    let inside: Vec<u32> = layout
        .file_pieces(i)
        .filter(|&p| {
            let start = layout.piece_offset(p);
            start >= offset && start + u64::from(layout.piece_size(p)) <= offset + length
        })
        .collect();
    if inside.len() <= SAMPLES {
        inside
    } else {
        (0..SAMPLES)
            .map(|k| inside[k * (inside.len() - 1) / (SAMPLES - 1)])
            .collect()
    }
}

/// The pieces whose hashes a [`Prefilter`] compares when another torrent is added: they stay
/// in memory, so adding one reads no other torrent's metadata.
pub(crate) fn samples(info: &apitorrent_metainfo::Info) -> Vec<u32> {
    let layout = Layout::from_info(info);
    let files = info.files.iter().enumerate();
    files
        .filter(|(_, f)| !f.is_pad() && f.length > 0)
        .flat_map(|(i, f)| sample_pieces(&layout, f.offset, f.length, i))
        .collect()
}

/// Rules out, from the torrents' metadata alone, the torrents [`find_matches`] could take
/// nothing from for a new torrent, so only the rest are asked for their state (a round
/// trip each) and read. Without it, a library of same-length files made adding the n-th
/// torrent cost n round trips.
///
/// A torrent is kept if any of its files could match a wanted file of the same length:
///
/// - by root: the new file has a `pieces root`, and the other file has the same one, or
///   none (a fingerprint may give it one);
/// - by name: the new file holds no whole piece, and the names agree;
/// - by pieces: unless both torrents have v1 hashes, the same piece length and the file at
///   the same alignment, and none of the pieces [`check_pieces`] would read has the hash of
///   the other torrent's piece over the same bytes. A complete file holds what its own
///   hashes say, so reading it would find no piece passing.
#[derive(Debug)]
pub struct Prefilter<'a> {
    new: &'a Torrent,
    layout: Layout,
    /// The new torrent's wanted files, sorted by length: length, index, and the pieces to
    /// compare. A sorted list, not a hash map: it is searched once per file of every
    /// torrent here, so hashing the length was most of the cost.
    wanted: Vec<(u64, usize, Vec<u32>)>,
}

impl<'a> Prefilter<'a> {
    /// The files of `new` worth looking for: not padding, not empty, and wanted.
    pub fn new(new: &'a Torrent, priorities: &[u8]) -> Self {
        let layout = Layout::from_info(&new.info);
        let mut wanted: Vec<(u64, usize, Vec<u32>)> = new
            .info
            .files
            .iter()
            .enumerate()
            .filter(|(i, f)| !f.is_pad() && f.length > 0 && priorities.get(*i) != Some(&0))
            .map(|(i, f)| (f.length, i, sample_pieces(&layout, f.offset, f.length, i)))
            .collect();
        wanted.sort_by_key(|w| w.0);
        Self {
            new,
            layout,
            wanted,
        }
    }

    /// The lengths of the wanted files, each once.
    pub fn lengths(&self) -> Vec<u64> {
        let mut lengths: Vec<u64> = self.wanted.iter().map(|w| w.0).collect();
        lengths.dedup();
        lengths
    }

    pub fn is_empty(&self) -> bool {
        self.wanted.is_empty()
    }

    /// Whether `other` could supply any wanted file.
    pub fn could_supply(&self, other: &Torrent) -> bool {
        other.info.files.iter().any(|g| {
            if g.is_pad() {
                return false;
            }
            let from = self.wanted.partition_point(|w| w.0 < g.length);
            self.wanted[from..]
                .iter()
                .take_while(|w| w.0 == g.length)
                .any(|(_, i, picks)| self.could_match(*i, picks, other, g))
        })
    }

    fn could_match(
        &self,
        i: usize,
        picks: &[u32],
        other: &Torrent,
        g: &apitorrent_metainfo::FileEntry,
    ) -> bool {
        let f = &self.new.info.files[i];
        if f.pieces_root.is_some() && (g.pieces_root.is_none() || g.pieces_root == f.pieces_root) {
            return true;
        }
        if picks.is_empty() {
            return f.path.last() == g.path.last();
        }
        let (new, old) = (&self.new.info, &other.info);
        let piece = new.piece_length;
        if new.v1_pieces.is_empty()
            || old.v1_pieces.is_empty()
            || old.piece_length != piece
            || f.offset % piece != g.offset % piece
        {
            return true;
        }
        // The first bytes are enough to rule a piece out, and those of the pieces this looks
        // at are always in memory (see [`samples`]).
        let hash = |pieces: &apitorrent_metainfo::V1Pieces, at: u64| {
            usize::try_from(at).ok().and_then(|at| pieces.sample(at))
        };
        picks.iter().any(|&p| {
            // The other torrent's piece over the same bytes of the file.
            let q = (g.offset + (self.layout.piece_offset(p) - f.offset)) / piece;
            let (theirs, ours) = (hash(&old.v1_pieces, q), hash(&new.v1_pieces, u64::from(p)));
            old.piece_size(q) != u64::from(self.layout.piece_size(p))
                || theirs.is_none()
                || theirs == ours
        })
    }
}

/// Check the pieces [`sample_pieces`] picks for the new torrent's file `i` (at `offset`,
/// `length` bytes), reading them from the candidate.
pub(crate) fn check_pieces(
    hashes: &PieceHashes,
    layout: &Layout,
    offset: u64,
    length: u64,
    i: usize,
    candidate: &Path,
) -> Fit {
    let picks = sample_pieces(layout, offset, length, i);
    if picks.is_empty() {
        return Fit::Unknown;
    }
    let Ok(mut file) = std::fs::File::open(candidate) else {
        return Fit::Different;
    };
    let _open = match hashes.open() {
        Ok(open) => open,
        Err(e) => {
            tracing::error!(error = %e, "could not check a file for reuse");
            return Fit::Different;
        }
    };
    let (mut passed, mut checked) = (0, 0);
    for p in picks {
        let mut buf = vec![0u8; layout.piece_size(p) as usize];
        if read_at(&mut file, layout.piece_offset(p) - offset, &mut buf).is_err() {
            return Fit::Different;
        }
        match hashes.verify(p, &buf) {
            Ok(Verdict::Valid) => {
                passed += 1;
                checked += 1;
            }
            Ok(Verdict::Invalid) => checked += 1,
            // A v2 piece whose layer isn't here yet tells us nothing.
            Ok(Verdict::Unknown) => {}
            Err(_) => unreachable!("the hashes are open"),
        }
    }
    match (passed, checked) {
        (_, 0) => Fit::Unknown,
        (p, c) if p == c => Fit::Full,
        (0, _) => Fit::Different,
        (passed, checked) => Fit::Partial { passed, checked },
    }
}

/// What sampling a candidate for one file found (see [`sample_fit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFit {
    /// Every checked piece passed.
    Full,
    /// Some passed.
    Partial,
    /// None passed, or the candidate can't be read.
    Different,
    /// No piece could be checked (the file holds no whole piece).
    Unknown,
}

/// Check a candidate for file `file` of `new` the way [`find_matches`] does: up to
/// [`SAMPLES`] pieces lying wholly inside the file, read from `candidate` at `new`'s
/// alignment. Reads the disk: call it off the async runtime.
pub fn sample_fit(new: &Torrent, file: usize, candidate: &Path) -> SampleFit {
    Sampler::new(new).fit(file, candidate)
}

/// Checks candidates for several files of one torrent.
pub(crate) struct Sampler<'a> {
    torrent: &'a Torrent,
    layout: Layout,
    hashes: PieceHashes,
}

impl<'a> Sampler<'a> {
    pub fn new(torrent: &'a Torrent) -> Self {
        Self {
            torrent,
            layout: Layout::from_info(&torrent.info),
            hashes: PieceHashes::new(torrent),
        }
    }

    /// See [`sample_fit`].
    pub fn fit(&self, file: usize, candidate: &Path) -> SampleFit {
        let f = &self.torrent.info.files[file];
        let (hashes, layout) = (&self.hashes, &self.layout);
        match check_pieces(hashes, layout, f.offset, f.length, file, candidate) {
            Fit::Full => SampleFit::Full,
            Fit::Partial { .. } => SampleFit::Partial,
            Fit::Different => SampleFit::Different,
            Fit::Unknown => SampleFit::Unknown,
        }
    }

    /// For a file too small to hold a whole piece: whether the pieces it shares with the files
    /// beside it are right, each of them read at its place in `places`. False when a neighbour
    /// isn't there, since nothing can be said then. Reads the disk.
    pub fn fits_among(&self, file: usize, places: &[PathBuf]) -> bool {
        let mut pieces = self.layout.file_pieces(file);
        !pieces.is_empty() && pieces.all(|p| self.piece_fits(p, places))
    }

    fn piece_fits(&self, piece: u32, places: &[PathBuf]) -> bool {
        let mut buf = vec![0u8; self.layout.piece_size(piece) as usize];
        let parts = self
            .layout
            .segments(self.layout.piece_offset(piece), buf.len());
        for s in parts.iter().filter(|s| !s.pad) {
            let part = &mut buf[s.buf_offset..s.buf_offset + s.len];
            let read = std::fs::File::open(&places[s.file])
                .and_then(|mut f| read_at(&mut f, s.file_offset, part));
            if read.is_err() {
                return false;
            }
        }
        self.hashes
            .verify(piece, &buf)
            .inspect_err(|e| tracing::error!(error = %e, "could not check a file for reuse"))
            .is_ok_and(|v| v == Verdict::Valid)
    }
}

fn read_at(f: &mut std::fs::File, at: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(buf)
}

/// Put a match in place. A full match is hard-linked when the volume allows; a partial one
/// never is, since its bytes will change. Otherwise a copy-on-write clone, and failing
/// that a copy (when `allow_copy`). Returns `None` if nothing worked.
pub fn materialize(from: &Path, to: &Path, full: bool, allow_copy: bool) -> Option<Linked> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    if full && std::fs::hard_link(from, to).is_ok() {
        return Some(Linked::HardLink);
    }
    // Clone or copy beside the target, then rename, so a half-made file never sits at the
    // target path.
    let tmp = apitorrent_engine::storage::beside(to, "apitorrent-copy");
    let _ = std::fs::remove_file(&tmp);
    let how = if reflink_copy::reflink(from, &tmp).is_ok() {
        Linked::Reflink
    } else if allow_copy && std::fs::copy(from, &tmp).is_ok() {
        Linked::Copy
    } else {
        let _ = std::fs::remove_file(&tmp);
        return None;
    };
    if std::fs::rename(&tmp, to).is_ok() {
        Some(how)
    } else {
        let _ = std::fs::remove_file(&tmp);
        None
    }
}

/// A source every one of whose files was matched, and the new torrent's files that took
/// them over. The new torrent supersedes it once its check proves those files
/// ([`files_verified`]): sampling a few pieces can miss a changed region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupersedeCandidate {
    pub source_id: String,
    pub files: Vec<usize>,
}

/// The sources every one of whose files was matched (see [`SupersedeCandidate`]).
pub fn supersede_candidates(matches: &[Match], sources: &[Source]) -> Vec<SupersedeCandidate> {
    let mut used: HashMap<&str, HashMap<usize, usize>> = HashMap::new();
    for m in matches {
        used.entry(m.source_id.as_str())
            .or_default()
            .insert(m.source_file, m.file);
    }
    sources
        .iter()
        .filter_map(|s| {
            let files: HashSet<usize> = s
                .torrent
                .info
                .files
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.is_pad() && f.length > 0)
                .map(|(i, _)| i)
                .collect();
            let u = used.get(s.id.as_str())?;
            (!files.is_empty() && files.iter().all(|f| u.contains_key(f))).then(|| {
                let mut ours: Vec<usize> = u.values().copied().collect();
                ours.sort_unstable();
                SupersedeCandidate {
                    source_id: s.id.clone(),
                    files: ours,
                }
            })
        })
        .collect()
}

/// Whether the check proved files `files` of a torrent: every piece wholly inside each one
/// is had. Pieces shared with a neighbouring file aren't required, since that neighbour
/// may still be downloading (v2 files share no pieces, so for them this is every piece).
/// A file too small to hold a whole piece needs all the pieces it touches.
pub fn files_verified(layout: &Layout, have: &Bitfield, files: &[usize]) -> bool {
    files.iter().all(|&i| {
        let span = &layout.files()[i];
        let (start, end) = (span.offset, span.offset + span.length);
        let pieces: Vec<u32> = layout.file_pieces(i).collect();
        let inside: Vec<u32> = pieces
            .iter()
            .copied()
            .filter(|&p| {
                let at = layout.piece_offset(p);
                at >= start && at + u64::from(layout.piece_size(p)) <= end
            })
            .collect();
        let needed = if inside.is_empty() { pieces } else { inside };
        needed.iter().all(|&p| have.get(p))
    })
}

/// Whether a tracker's error says the torrent is gone from it. Trackers word this
/// differently; these cover the common ones. For a tracker a `tracker-adapter` plugin
/// covers, the plugin decides instead (see `adapters`).
pub fn is_unregistered(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    [
        "unregistered",
        "not registered",
        "torrent not found",
        "unknown torrent",
        "torrent does not exist",
        "info hash not found",
        "infohash not found",
        "torrent has been deleted",
        "trumped",
    ]
    .iter()
    .any(|p| m.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};

    fn data(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| {
                u8::try_from(i % 256)
                    .unwrap()
                    .wrapping_mul(31)
                    .wrapping_add(seed)
            })
            .collect()
    }

    fn build(name: &str, version: Version, files: &[(&str, &[u8])]) -> Arc<Torrent> {
        let mut b = TorrentBuilder::new(name, version).piece_length(16 * 1024);
        for (path, bytes) in files {
            b = b.file(FileSource::from_bytes(&[path], bytes.to_vec()));
        }
        Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap())
    }

    fn source(id: &str, t: &Arc<Torrent>, dir: &Path) -> Source {
        let paths = t
            .info
            .files
            .iter()
            .map(|f| {
                (!f.is_pad()).then(|| {
                    let mut p = dir.to_path_buf();
                    for c in &f.path {
                        p.push(c);
                    }
                    p
                })
            })
            .collect::<Vec<_>>();
        for p in paths.iter().flatten() {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        }
        Source {
            id: id.into(),
            torrent: t.clone(),
            paths,
            have: Bitfield::full(u32::try_from(t.info.piece_count()).unwrap()),
            fingerprints: Vec::new(),
        }
    }

    #[test]
    fn v1_single_episodes_match_a_pack() {
        let dir = tempfile::tempdir().unwrap();
        let e1 = data(100_000, 1);
        let e2 = data(70_000, 2);
        let s1 = build("e1.mkv", Version::V1, &[("e1.mkv", &e1)]);
        let s2 = build("e2.mkv", Version::V1, &[("e2.mkv", &e2)]);
        let pack = build("Season 1", Version::V1, &[("e1.mkv", &e1), ("e2.mkv", &e2)]);
        let src1 = source("s1", &s1, &dir.path().join("a"));
        let src2 = source("s2", &s2, &dir.path().join("b"));
        std::fs::write(src1.paths[0].as_ref().unwrap(), &e1).unwrap();
        std::fs::write(src2.paths[0].as_ref().unwrap(), &e2).unwrap();
        let target_dir = dir.path().join("pack");
        let targets: Vec<PathBuf> = pack
            .info
            .files
            .iter()
            .map(|f| f.path.iter().fold(target_dir.clone(), |p, c| p.join(c)))
            .collect();
        let matches = find_matches(
            &pack,
            &targets,
            &[4, 4],
            &[src1.clone(), src2.clone()],
            true,
        );
        assert_eq!(matches.len(), 2, "{matches:?}");
        let ids: Vec<String> = supersede_candidates(&matches, &[src1, src2])
            .into_iter()
            .map(|c| c.source_id)
            .collect();
        assert_eq!(ids, ["s1", "s2"]);
    }

    #[test]
    fn a_different_file_of_the_same_length_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let real = data(100_000, 1);
        let other = data(100_000, 9);
        let s = build("x.bin", Version::V1, &[("x.bin", &other)]);
        let src = source("s", &s, dir.path());
        std::fs::write(src.paths[0].as_ref().unwrap(), &other).unwrap();
        let new = build("x.bin", Version::V1, &[("x.bin", &real)]);
        let targets = vec![dir.path().join("new").join("x.bin")];
        assert!(find_matches(&new, &targets, &[4], &[src], true).is_empty());
    }

    #[test]
    fn v2_matches_by_root_alone() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = data(50_000, 3);
        let s = build("renamed.bin", Version::V2, &[("renamed.bin", &bytes)]);
        let src = source("s", &s, dir.path());
        std::fs::write(src.paths[0].as_ref().unwrap(), &bytes).unwrap();
        let new = build("original.bin", Version::V2, &[("original.bin", &bytes)]);
        let targets = vec![dir.path().join("new").join("original.bin")];
        let m = find_matches(&new, &targets, &[4], &[src], true);
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn incomplete_sources_and_skipped_files_are_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = data(100_000, 4);
        let s = build("x.bin", Version::V1, &[("x.bin", &bytes)]);
        let mut src = source("s", &s, dir.path());
        std::fs::write(src.paths[0].as_ref().unwrap(), &bytes).unwrap();
        let new = build("x.bin", Version::V1, &[("x.bin", &bytes)]);
        let targets = vec![dir.path().join("new").join("x.bin")];
        assert!(find_matches(&new, &targets, &[0], std::slice::from_ref(&src), true).is_empty());
        src.have.clear(2);
        assert!(find_matches(&new, &targets, &[4], &[src], true).is_empty());
    }

    /// A repack that changed one region: the file matches only in places, so it is
    /// offered as a partial match, which never supersedes the source.
    fn repack_case(version: Version) {
        let dir = tempfile::tempdir().unwrap();
        let old = data(16 * 1024 * 20, 5);
        let mut new_bytes = old.clone();
        // Change one piece in the middle, one the sampling checks (of 20 pieces it reads
        // 0, 2, 5, 8, 10, 13, 16 and 19).
        for b in &mut new_bytes[16 * 1024 * 10..16 * 1024 * 11] {
            *b = b.wrapping_add(1);
        }
        let s = build("show.mkv", version, &[("show.mkv", &old)]);
        let src = source("s", &s, dir.path());
        std::fs::write(src.paths[0].as_ref().unwrap(), &old).unwrap();
        let new = build("show.mkv", version, &[("show.mkv", &new_bytes)]);
        let targets = vec![dir.path().join("new").join("show.mkv")];

        let m = find_matches(&new, &targets, &[4], std::slice::from_ref(&src), true);
        assert_eq!(m.len(), 1, "{version:?}");
        assert!(!m[0].full, "{version:?}");
        assert!(
            find_matches(&new, &targets, &[4], std::slice::from_ref(&src), false).is_empty(),
            "partial reuse can be turned off"
        );

        // It is cloned or copied, never linked, so changing it leaves the source alone.
        let how = materialize(&m[0].from, &targets[0], false, true).unwrap();
        assert!(!how.shared(), "{how:?}");
        std::fs::write(&targets[0], &new_bytes).unwrap();
        assert_eq!(std::fs::read(src.paths[0].as_ref().unwrap()).unwrap(), old);
    }

    #[test]
    fn a_repack_is_a_partial_match_v1() {
        repack_case(Version::V1);
    }

    #[test]
    fn a_repack_is_a_partial_match_v2() {
        // The roots differ, so v2 pieces are checked against the piece layers.
        repack_case(Version::V2);
    }

    /// A v2 torrent of a file a v1 torrent has, under another name: a fingerprint finds it
    /// without reading the file, and a stale one isn't trusted.
    #[test]
    fn a_fingerprint_lets_a_v2_torrent_match_a_v1_file() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = data(10_000, 6);
        let s = build("old-name.bin", Version::V1, &[("old-name.bin", &bytes)]);
        let mut src = source("s", &s, dir.path());
        std::fs::write(src.paths[0].as_ref().unwrap(), &bytes).unwrap();
        let new = build("new-name.bin", Version::V2, &[("new-name.bin", &bytes)]);
        let targets = vec![dir.path().join("new").join("new-name.bin")];
        // Without a fingerprint the file is found by reading it.
        let m = find_matches(&new, &targets, &[4], std::slice::from_ref(&src), true);
        assert_eq!(m[0].by, MatchedBy::Pieces);
        let fp = crate::fingerprint::compute(
            src.paths[0].as_ref().unwrap(),
            0,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        src.fingerprints = vec![Some(fp)];
        let m = find_matches(&new, &targets, &[4], std::slice::from_ref(&src), true);
        assert_eq!(m.len(), 1);
        assert!(m[0].full);
        assert_eq!(
            m[0].by,
            MatchedBy::Fingerprint,
            "with one, without reading it"
        );

        // Once the file changes, the fingerprint is stale and not trusted.
        let mut changed = bytes.clone();
        changed[0] ^= 1;
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(src.paths[0].as_ref().unwrap(), &changed).unwrap();
        assert!(find_matches(&new, &targets, &[4], &[src], true).is_empty());
    }

    /// Whether the prefilter keeps `other` for `new`, with every file wanted.
    fn kept(new: &Torrent, other: &Torrent) -> bool {
        Prefilter::new(new, &vec![4; new.info.files.len()]).could_supply(other)
    }

    #[test]
    fn the_prefilter_rules_out_only_what_cannot_match() {
        let real = data(100_000, 1);
        let other = data(100_000, 9);
        let new = build("x.bin", Version::V1, &[("x.bin", &real)]);
        // The same length, aligned alike, no piece alike: nothing to read.
        assert!(!kept(
            &new,
            &build("y.bin", Version::V1, &[("y.bin", &other)])
        ));
        // The same bytes under another name.
        assert!(kept(
            &new,
            &build("y.bin", Version::V1, &[("y.bin", &real)])
        ));
        // Another length.
        assert!(!kept(
            &new,
            &build("x.bin", Version::V1, &[("x.bin", &real[..99_999])])
        ));
        // One piece alike is enough (a repack).
        let mut repack = other.clone();
        repack[..16 * 1024].copy_from_slice(&real[..16 * 1024]);
        assert!(kept(
            &new,
            &build("x.bin", Version::V1, &[("x.bin", &repack)])
        ));
        // Another alignment: the hashes cover other bytes, so only reading can tell.
        let pack = build(
            "pack",
            Version::V1,
            &[("a.nfo", &data(1_000, 2)), ("y.bin", &other)],
        );
        assert!(kept(&new, &pack));
        // Another piece length.
        let b = TorrentBuilder::new("y.bin", Version::V1)
            .piece_length(32 * 1024)
            .file(FileSource::from_bytes(&["y.bin"], other.clone()));
        assert!(kept(
            &new,
            &Torrent::from_bytes(&b.build().unwrap()).unwrap()
        ));
        // Skipped files aren't looked for.
        let same = build("y.bin", Version::V1, &[("y.bin", &real)]);
        assert!(!Prefilter::new(&new, &[0]).could_supply(&same));
    }

    #[test]
    fn the_prefilter_keeps_roots_fingerprints_and_names() {
        let bytes = data(50_000, 3);
        let other = data(50_000, 4);
        let v2 = build("a.bin", Version::V2, &[("a.bin", &bytes)]);
        // The same root.
        assert!(kept(
            &v2,
            &build("b.bin", Version::V2, &[("b.bin", &bytes)])
        ));
        // A v1 file may have a fingerprint giving it the root.
        assert!(kept(
            &v2,
            &build("b.bin", Version::V1, &[("b.bin", &other)])
        ));
        // Hybrids: another root, and v1 hashes that rule it out.
        // (Two files each: a hybrid of one file in a folder of its own name is ambiguous.)
        let hybrid = build(
            "a",
            Version::Hybrid,
            &[("a.bin", &bytes), ("a.txt", &data(1_234, 5))],
        );
        let pair = |big: &[u8]| {
            build(
                "b",
                Version::Hybrid,
                &[("b.bin", big), ("b.txt", &data(1_234, 6))],
            )
        };
        assert!(!kept(&hybrid, &pair(&other)));
        assert!(kept(&hybrid, &pair(&bytes)));
        // A file holding no whole piece matches by name only. (The other files differ in
        // length, so neither is compared with the other at another alignment.)
        let small = data(5_000, 5);
        let new = build(
            "pack",
            Version::V1,
            &[
                ("a.bin", &data(20_000, 6)),
                ("x.nfo", &small),
                ("c.bin", &data(21_000, 7)),
            ],
        );
        let x = |name: &str| {
            build(
                "other",
                Version::V1,
                &[
                    ("a.bin", &data(20_000, 8)),
                    (name, &data(5_000, 9)),
                    ("c.bin", &data(21_000, 10)),
                ],
            )
        };
        assert!(kept(&new, &x("x.nfo")));
        assert!(!kept(&new, &x("y.nfo")));
    }

    /// Whatever `find_matches` takes, the prefilter kept: run the cases above both ways.
    #[test]
    fn the_prefilter_never_drops_a_match() {
        let dir = tempfile::tempdir().unwrap();
        let real = data(100_000, 1);
        let mut repack = data(100_000, 9);
        repack[16 * 1024..32 * 1024].copy_from_slice(&real[16 * 1024..32 * 1024]);
        let new = build("x.bin", Version::V1, &[("x.bin", &real)]);
        let targets = vec![dir.path().join("new").join("x.bin")];
        for (k, bytes) in [real.clone(), repack, data(100_000, 9)].iter().enumerate() {
            let s = build("y.bin", Version::V1, &[("y.bin", bytes)]);
            let src = source("s", &s, &dir.path().join(k.to_string()));
            std::fs::write(src.paths[0].as_ref().unwrap(), bytes).unwrap();
            let found = !find_matches(&new, &targets, &[4], &[src], true).is_empty();
            assert!(!found || kept(&new, &s), "case {k}");
            assert_eq!(found, kept(&new, &s), "case {k}: exact for aligned v1");
        }
    }

    #[test]
    fn hard_links_share_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a.bin");
        std::fs::write(&from, b"hello").unwrap();
        let to = dir.path().join("sub").join("b.bin");
        assert_eq!(materialize(&from, &to, true, false), Some(Linked::HardLink));
        assert_eq!(std::fs::read(&to).unwrap(), b"hello");
    }

    /// A directory for a reflink test: on the cloning volume CI mounts when
    /// `APITORRENT_REFLINK_DIR` is set (then a clone must work), otherwise in the system
    /// temp directory, where it may not.
    fn reflink_scratch() -> (tempfile::TempDir, bool) {
        match std::env::var_os("APITORRENT_REFLINK_DIR") {
            Some(d) => (tempfile::tempdir_in(d).unwrap(), true),
            None => (tempfile::tempdir().unwrap(), false),
        }
    }

    /// A partial match is cloned where the volume can (Btrfs, XFS, APFS, `ReFS`), and the
    /// clone is a private file: writing it leaves the source alone.
    #[test]
    fn partial_matches_are_reflinked_where_the_volume_clones() {
        let (dir, clones) = reflink_scratch();
        let bytes = data(1 << 20, 7);
        let from = dir.path().join("a.bin");
        std::fs::write(&from, &bytes).unwrap();
        let to = dir.path().join("sub").join("b.bin");
        // No copy fallback, so `None` means the clone failed.
        let how = materialize(&from, &to, false, false);
        if clones {
            assert_eq!(how, Some(Linked::Reflink), "the volume should clone");
        }
        let Some(how) = how else {
            assert!(!to.exists());
            return;
        };
        assert_eq!(how, Linked::Reflink);
        assert!(!how.shared());
        assert_eq!(std::fs::read(&to).unwrap(), bytes);
        let mut f = std::fs::OpenOptions::new().write(true).open(&to).unwrap();
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(4096)).unwrap();
        std::io::Write::write_all(&mut f, &[0xee; 4096]).unwrap();
        f.sync_all().unwrap();
        drop(f);
        assert_eq!(
            std::fs::read(&from).unwrap(),
            bytes,
            "the source is untouched"
        );
        let mut changed = bytes.clone();
        changed[4096..8192].fill(0xee);
        assert_eq!(std::fs::read(&to).unwrap(), changed);
    }

    #[test]
    fn unregistered_messages() {
        assert!(is_unregistered("Unregistered torrent"));
        assert!(is_unregistered("Torrent not registered with this tracker"));
        assert!(is_unregistered("torrent not found"));
        assert!(!is_unregistered("connection timed out"));
    }
}
