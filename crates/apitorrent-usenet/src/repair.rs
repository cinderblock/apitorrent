//! Checking the files of a post with the PAR2 files in it, and repairing them.
//!
//! PAR2 files say what each file of a post should be, block by block, and what it is called.
//! The recovery volumes hold spare blocks: any one of them can stand in for any block that is
//! lost. They are only downloaded when they are needed ([`volumes`]).
//!
//! What a set covers ends up in a folder of its own ([`REPAIRED`]) under its real name: a file
//! that is whole is moved there, any other is rebuilt there. So doing it again after a crash
//! does what is left to do.
//!
//! PAR2 files come from strangers. What they claim is checked before anything is made of it
//! ([`believable`]).

use apitorrent_text::{Text, text};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use oxipar_core::{
    FileStatus, Job, LoadResult, Outcome, RecoverySet, RepairError, RepairOptions, VerifyError,
    VerifyOptions, VerifyReport, load_files, repair_set, verify_set,
};
use serde::{Deserialize, Serialize};

use crate::download::{Fetched, fetched};
use crate::nzb::Nzb;

/// The folder in an unfinished download's with the files that PAR2 vouches for.
pub(crate) const REPAIRED: &str = "repaired";
/// The file in it that says which of the downloaded files are of no more use.
const SPENT: &str = "spent.json";
/// How every PAR2 packet begins.
const MAGIC: &[u8] = b"PAR2\0PKT";
/// The most blocks a set can have, by the format.
const MAX_BLOCKS: u64 = 32_768;
/// The largest block. Checking holds a few in memory.
const MAX_BLOCK: u64 = 256 << 20;
/// Memory for the blocks being rebuilt. With more to rebuild it takes more passes.
const MEMORY: u64 = 512 << 20;

/// Follows a repair from another thread, and can stop it.
#[derive(Debug, Clone, Default)]
pub struct Repairing(Job);

impl Repairing {
    pub fn stop(&self) {
        self.0.cancel();
    }

    /// How much of the step it is at is done, from 0 to 1.
    pub fn progress(&self) -> Option<f64> {
        let now = self.0.progress()?;
        #[expect(clippy::cast_precision_loss, reason = "to show")]
        (now.total > 0).then(|| (now.done as f64 / now.total as f64).clamp(0.0, 1.0))
    }
}

/// What came of a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// There are no PAR2 files to check with, or none that make sense.
    Unknown,
    /// Every file that is covered is whole. These are their names.
    Whole(Vec<String>),
    /// It takes this many more blocks to repair.
    Short(u64),
}

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Failed {
    Stopped,
    Hopeless(Text),
    Disk(#[from] io::Error),
}

impl Failed {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Stopped => text!("stopped"),
            Self::Hopeless(why) => text!("the post can't be repaired"; why),
            Self::Disk(e) => Text::from(e),
        }
    }
}

apitorrent_text::told!(Failed);

/// Whether the download in `part` is being repaired: then what was fetched is on the move, and
/// nothing is to be fetched again.
pub(crate) fn is_begun(part: &Path) -> bool {
    part.join(SPENT).is_file()
}

/// The downloaded files that a repair has made of no use, by their name in `part`.
pub(crate) fn spent(part: &Path) -> io::Result<HashSet<String>> {
    match fs::read(part.join(SPENT)) {
        Ok(text) => Ok(serde_json::from_slice::<Spent>(&text)?.files),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(e) => Err(e),
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Spent {
    files: HashSet<String>,
}

fn write_spent(part: &Path, files: HashSet<String>) -> io::Result<()> {
    let new = part.join("spent.new");
    let mut file = File::create(&new)?;
    file.write_all(&serde_json::to_vec(&Spent { files })?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, part.join(SPENT))
}

/// Whether the file at `at` begins as a PAR2 file does. Posts give files names of all kinds.
pub(crate) fn is_par2(at: &Path) -> io::Result<bool> {
    let mut head = [0; MAGIC.len()];
    match File::open(at)?.read_exact(&mut head) {
        Ok(()) => Ok(head == MAGIC),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether a set can be what it says it is. `most` is what the files of the post can have at
/// most. One that isn't would have room made for whatever it claims.
fn believable(set: &RecoverySet, most: u64) -> bool {
    let Some(main) = &set.main else {
        return false;
    };
    let block = main.slice_size;
    if block == 0 || block % 4 != 0 || block > MAX_BLOCK.min(most) {
        return false;
    }
    let (mut bytes, mut blocks) = (0u64, 0u64);
    for file in set.files.values() {
        // One that is only half described can't be used, but does no harm.
        let Some(about) = &file.description else {
            continue;
        };
        bytes = bytes.saturating_add(about.length);
        blocks = blocks.saturating_add(about.length.div_ceil(block));
    }
    bytes <= most && blocks <= MAX_BLOCKS
}

fn name_of(at: &Path) -> String {
    at.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Check the files in `part` against the PAR2 files there, and repair them if that is
/// possible. Reads all of them, so it takes a while.
pub fn repair(part: &Path, nzb: &Nzb, repairing: &Repairing) -> Result<Checked, Failed> {
    let job = &repairing.0;
    let mut spent = spent(part)?;
    let (mut par2, mut others) = (Vec::new(), Vec::new());
    for Fetched { at, .. } in fetched(part, nzb)? {
        // Moved by a repair that was broken off.
        if !at.is_file() {
            continue;
        }
        if is_par2(&at)? {
            par2.push(at);
        } else if !spent.contains(&name_of(&at)) {
            others.push(at);
        }
    }
    if par2.is_empty() {
        return Ok(Checked::Unknown);
    }
    let loaded = load_files(&par2, job).map_err(|e| {
        if job.is_cancelled() {
            Failed::Stopped
        } else {
            Failed::Disk(io::Error::other(e))
        }
    })?;
    let most = nzb.most_bytes();
    let base = part.join(REPAIRED);
    let mut names = Vec::new();
    let mut short = 0;
    let mut ready = Vec::new();
    for set in loaded.sets.values() {
        if !believable(set, most) {
            tracing::warn!("a post has a PAR2 set that makes no sense: it isn't used");
            continue;
        }
        let Some(report) = check(set, &base, &others, job)? else {
            continue;
        };
        match report.outcome() {
            Outcome::InsufficientCriticalData => continue,
            Outcome::RepairNotPossible => {
                short += report
                    .missing_slices()
                    .saturating_sub(report.recovery_slices);
            }
            Outcome::AllCorrect | Outcome::RepairPossible => {}
        }
        names.extend(report.files.iter().map(|f| f.name.clone()));
        ready.push((set, report));
    }
    if ready.is_empty() {
        return Ok(Checked::Unknown);
    }
    if short > 0 {
        return Ok(Checked::Short(short));
    }

    // From here on files move. Those of which only pieces are used stay, but nobody wants them.
    for (_, report) in &ready {
        let used = report.extras.iter().filter(|e| e.slices_found > 0);
        spent.extend(used.map(|e| name_of(&e.path)));
    }
    let covered: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let named = fetched(part, nzb)?.into_iter();
    spent.extend(
        named
            .filter(|f| covered.contains(&f.name.to_lowercase()))
            .map(|f| name_of(&f.at)),
    );
    write_spent(part, spent)?;
    fs::create_dir_all(&base)?;
    let mut first = true;
    for (set, mut report) in ready {
        // A file that two sets cover has moved by now.
        if !first {
            let left: Vec<PathBuf> = others.iter().filter(|p| p.is_file()).cloned().collect();
            match check(set, &base, &left, job)? {
                Some(now) => report = now,
                None => continue,
            }
        }
        first = false;
        mend(&loaded, set, &report, job)?;
    }
    Ok(Checked::Whole(names))
}

/// What is there of a set's files, in `base` under their names or among `others` under any.
/// `None` when the set can't be used.
fn check(
    set: &RecoverySet,
    base: &Path,
    others: &[PathBuf],
    job: &Job,
) -> Result<Option<VerifyReport>, Failed> {
    let options = VerifyOptions {
        base_dir: base.to_path_buf(),
        extra_files: others.to_vec(),
        threads: Some(threads()),
        full_hash: true,
        whole_extras_only: false,
    };
    let report = match verify_set(set, &options, job) {
        Ok(report) => report,
        Err(VerifyError::Cancelled) => return Err(Failed::Stopped),
        Err(e) => {
            tracing::warn!(error = %e, "a post has a PAR2 set that can't be used");
            return Ok(None);
        }
    };
    for file in &report.files {
        if let FileStatus::UnsafeName(why) = file.status {
            tracing::warn!(why, "a PAR2 set has a name that isn't safe: it isn't used");
            return Ok(None);
        }
    }
    if let Some(e) = report.extras.iter().find_map(|e| e.error.as_ref()) {
        return Err(Failed::Disk(io::Error::other(e.clone())));
    }
    Ok(Some(report))
}

fn mend(
    loaded: &LoadResult,
    set: &RecoverySet,
    report: &VerifyReport,
    job: &Job,
) -> Result<(), Failed> {
    let options = RepairOptions {
        threads: Some(threads()),
        memory_limit: Some(MEMORY),
        in_place: true,
    };
    match repair_set(loaded, set, report, &options, job) {
        Ok(done) => {
            if done.slices_recomputed > 0 {
                tracing::info!(blocks = done.slices_recomputed, "repaired a Usenet post");
            }
            Ok(())
        }
        Err(_) if job.is_cancelled() => Err(Failed::Stopped),
        Err(RepairError::Io { path, error } | RepairError::Commit { path, error }) => {
            Err(io::Error::new(error.kind(), format!("{}: {error}", name_of(&path))).into())
        }
        Err(e) => Err(Failed::Hopeless(Text::of(&e))),
    }
}

/// Half the processors: downloads and seeding go on meanwhile.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
}

/// The recovery volumes to download for `blocks` more blocks: few, and with few blocks too
/// many. `had` are those that were tried. Empty when there are no more.
pub fn volumes(nzb: &Nzb, had: &BTreeSet<usize>, blocks: u64) -> Vec<usize> {
    let files = nzb.files.iter().enumerate();
    let mut left: Vec<(u64, usize)> = files
        .filter(|(n, _)| !had.contains(n))
        .filter_map(|(n, f)| Some((f.recovery_blocks()?, n)))
        .collect();
    left.sort_unstable();
    let mut chosen = Vec::new();
    let mut need = blocks.max(1);
    while need > 0 && !left.is_empty() {
        // The smallest that is enough, else the largest and then some more.
        let at = left.partition_point(|(has, _)| *has < need);
        let (has, n) = left.remove(at.min(left.len() - 1));
        chosen.push(n);
        need = need.saturating_sub(has);
    }
    chosen
}

#[cfg(test)]
pub(crate) mod tests {
    use md5::{Digest as _, Md5};
    use oxipar_core::{CreateOptions, Redundancy, Slicing, create_set};

    use super::*;
    use crate::download::tests::a_folder;
    use crate::nzb::{NzbFile, Segment};

    const BLOCK: usize = 1000;

    /// Noise. Blocks must not be alike: a copy of one is as good as the block itself.
    pub(crate) fn data(len: usize, seed: usize) -> Vec<u8> {
        let mut x = (seed as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[3]
        };
        std::iter::repeat_with(next).take(len).collect()
    }

    /// `files`, and PAR2 files with `spare` blocks for them, sorted by name.
    pub(crate) fn with_par2(
        files: &[(String, Vec<u8>)],
        spare: u32,
        block: u64,
    ) -> Vec<(String, Vec<u8>)> {
        let at = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for (name, data) in files {
            paths.push(at.path().join(name));
            fs::write(at.path().join(name), data).unwrap();
        }
        let options = CreateOptions {
            slicing: Slicing::Size(block),
            redundancy: Redundancy::Count(spare),
            ..CreateOptions::default()
        };
        create_set(&at.path().join("film.par2"), &paths, &options, &Job::new()).unwrap();
        let mut all: Vec<_> = fs::read_dir(at.path())
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| {
                let name = e.file_name().into_string().unwrap();
                (name, fs::read(e.path()).unwrap())
            })
            .collect();
        all.sort();
        all
    }

    fn a_post(spare: u32) -> Vec<(String, Vec<u8>)> {
        let files = [("film.rar", 20_500), ("film.r00", 9_999)];
        let files = files.map(|(name, len)| (name.to_owned(), data(len, len)));
        with_par2(&files, spare, BLOCK as u64)
    }

    fn get<'a>(post: &'a mut [(String, Vec<u8>)], name: &str) -> &'a mut (String, Vec<u8>) {
        post.iter_mut().find(|(n, _)| n == name).unwrap()
    }

    fn run(post: &[(String, Vec<u8>)]) -> (tempfile::TempDir, Result<Checked, Failed>) {
        let at = tempfile::tempdir().unwrap();
        let nzb = a_folder(at.path(), post);
        let done = repair(at.path(), &nzb, &Repairing::default());
        (at, done)
    }

    fn is_mended(at: &Path) {
        let good = a_post(1);
        for name in ["film.rar", "film.r00"] {
            let want = &good.iter().find(|(n, _)| n == name).unwrap().1;
            assert!(fs::read(at.join(REPAIRED).join(name)).unwrap() == *want);
        }
    }

    #[test]
    fn files_that_are_whole_get_their_real_names() {
        let mut post = a_post(2);
        get(&mut post, "film.rar").0 = "b91e77c0".into();
        get(&mut post, "film.par2").0 = "02aa".into();
        post.push(("film.nfo".into(), b"about it".to_vec()));
        let (at, done) = run(&post);
        let Checked::Whole(mut names) = done.unwrap() else {
            panic!("it is whole");
        };
        names.sort();
        assert_eq!(names, ["film.r00", "film.rar"]);
        is_mended(at.path());
        let left = spent(at.path()).unwrap();
        let nfo = (post.len() - 1).to_string();
        assert!(!left.contains(&nfo));
        assert!(at.path().join(nfo).is_file());
    }

    #[test]
    fn damage_is_repaired_and_done_again_after_a_crash() {
        let mut post = a_post(6);
        for at in [5, 7_000, 7_500, 20_100] {
            get(&mut post, "film.rar").1[at] ^= 1;
        }
        get(&mut post, "film.r00").1.truncate(9_000);
        let (at, done) = run(&post);
        assert!(matches!(done.unwrap(), Checked::Whole(_)));
        is_mended(at.path());
        assert!(is_begun(at.path()));
        // The damaged ones are of no use to anybody.
        assert_eq!(spent(at.path()).unwrap().len(), 2);

        // As if it had stopped after the first file.
        fs::remove_file(at.path().join(REPAIRED).join("film.r00")).unwrap();
        let other = tempfile::tempdir().unwrap();
        let nzb = a_folder(other.path(), &post);
        fs::remove_file(at.path().join(SPENT)).unwrap();
        let again = repair(at.path(), &nzb, &Repairing::default()).unwrap();
        assert!(matches!(again, Checked::Whole(_)));
        is_mended(at.path());
    }

    #[test]
    fn says_how_many_blocks_it_takes() {
        let mut post = a_post(2);
        for block in 0..5 {
            get(&mut post, "film.rar").1[block * 2 * BLOCK] ^= 1;
        }
        let before = get(&mut post, "film.rar").1.clone();
        let (at, done) = run(&post);
        assert_eq!(done.unwrap(), Checked::Short(3));
        // Nothing has moved, so fetching goes on.
        assert!(!is_begun(at.path()));
        let n = post.iter().position(|(n, _)| n == "film.rar").unwrap();
        assert!(fs::read(at.path().join(n.to_string())).unwrap() == before);

        let none = run(&[("a".into(), b"PAR2 is a format".to_vec())]).1;
        assert_eq!(none.unwrap(), Checked::Unknown);
    }

    #[test]
    fn stops() {
        let at = tempfile::tempdir().unwrap();
        let nzb = a_folder(at.path(), &a_post(1));
        let repairing = Repairing::default();
        repairing.stop();
        let done = repair(at.path(), &nzb, &repairing);
        assert!(matches!(done, Err(Failed::Stopped)));
        assert!(!is_begun(at.path()));
    }

    fn packet(set: [u8; 16], kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
        let rest = [&set[..], kind, body].concat();
        let len = (64 + body.len() as u64).to_le_bytes();
        [MAGIC, &len, Md5::digest(&rest).as_slice(), &rest].concat()
    }

    /// A set of one file, with one recovery block, that is valid but for what it claims.
    fn claims(name: &str, length: u64, block: u64) -> Vec<u8> {
        let id = Md5::digest([&[1; 16][..], &length.to_le_bytes(), name.as_bytes()].concat());
        let main = [&block.to_le_bytes()[..], &1u32.to_le_bytes(), &id].concat();
        let set = Md5::digest(&main).into();
        let mut about = [&id[..], &[2; 16], &[1; 16], &length.to_le_bytes()].concat();
        about.extend(name.as_bytes());
        about.resize(about.len().next_multiple_of(4), 0);
        [
            packet(set, b"PAR 2.0\0Main\0\0\0\0", &main),
            packet(set, b"PAR 2.0\0FileDesc", &about),
            packet(set, b"PAR 2.0\0RecvSlic", &[0; 1004]),
        ]
        .concat()
    }

    #[test]
    fn sets_that_lie_are_not_used() {
        // The same made honestly is understood: its one block can be had.
        let honest = run(&[("x".into(), claims("a.bin", 900, 1000))]).1;
        assert!(matches!(honest, Err(Failed::Hopeless(_))), "{honest:?}");
        for (length, block) in [
            (1 << 40, 4),
            (u64::MAX, 4),
            (u64::MAX, u64::MAX - 3),
            (1 << 62, 1 << 60),
            (900, 1 << 40),
            (900, 0),
            (900, 1001),
            (900_000, 4),
        ] {
            let done = run(&[("x".into(), claims("a.bin", length, block))]).1;
            assert_eq!(done.unwrap(), Checked::Unknown, "{length} {block}");
        }
    }

    /// The kind and the body of each packet in a PAR2 file.
    fn packets(mut file: &[u8]) -> Vec<([u8; 16], Vec<u8>)> {
        let mut out = Vec::new();
        while !file.is_empty() {
            let len = u64::from_le_bytes(file[8..16].try_into().unwrap());
            let (packet, rest) = file.split_at(usize::try_from(len).unwrap());
            out.push((packet[48..64].try_into().unwrap(), packet[64..].to_vec()));
            file = rest;
        }
        out
    }

    /// Whatever a PAR2 file says, with all its checksums right, it does no harm: no panic, no
    /// memory for what isn't there, and no file anywhere else.
    #[test]
    fn nonsense_that_adds_up_does_no_harm() {
        let post = a_post(3);
        let odd = [0, 1, 0x7f, 0x80, 0xff];
        for round in 0..100 {
            let mut noise = data(4096, round).into_iter();
            let mut pick = |below: usize| {
                let two = [noise.next().unwrap(), noise.next().unwrap()];
                usize::from(u16::from_le_bytes(two)) % below
            };
            let mut post = post.clone();
            get(&mut post, "film.rar").1[7_000] ^= 1;
            for (_, file) in post.iter_mut().filter(|(_, f)| f.starts_with(MAGIC)) {
                let mut all = packets(file);
                for _ in 0..=pick(3) {
                    let n = pick(all.len());
                    let (kind, body) = &mut all[n];
                    let before = body.clone();
                    match pick(4) {
                        0 => body.truncate(pick(body.len() + 1) / 4 * 4),
                        1 => body.extend([0xff; 8]),
                        _ => {
                            // The fields come first.
                            let within = body.len().clamp(1, 80);
                            if let Some(b) = body.get_mut(pick(within)) {
                                *b = odd[pick(odd.len())];
                            }
                        }
                    }
                    // A file goes by a checksum of what is said about it.
                    if kind == b"PAR 2.0\0FileDesc" && body.len() > 56 {
                        let id = Md5::digest(&body[32..]);
                        body[..16].copy_from_slice(&id);
                        for (_, body) in &mut all {
                            let mut at = 0;
                            while at + 16 <= body.len() {
                                if body[at..at + 16] == before[..16] {
                                    body[at..at + 16].copy_from_slice(&id);
                                }
                                at += 4;
                            }
                        }
                    }
                }
                let main = all
                    .iter()
                    .find(|(kind, _)| kind == b"PAR 2.0\0Main\0\0\0\0");
                let set = main.map_or([0; 16], |(_, body)| Md5::digest(body).into());
                *file = all.iter().flat_map(|(k, b)| packet(set, k, b)).collect();
            }
            let above = tempfile::tempdir().unwrap();
            let at = above.path().join("post.part");
            fs::create_dir(&at).unwrap();
            let nzb = a_folder(&at, &post);
            let _ = repair(&at, &nzb, &Repairing::default());
            assert_eq!(fs::read_dir(above.path()).unwrap().count(), 1, "{round}");
        }
    }

    #[test]
    fn names_that_lead_elsewhere_are_not_used() {
        for name in ["../out", "/out", "a/../../out", "..", "."] {
            let (at, done) = run(&[("x".into(), claims(name, 900, 1000))]);
            assert_eq!(done.unwrap(), Checked::Unknown, "{name}");
            assert!(!at.path().join(REPAIRED).exists());
        }
    }

    #[test]
    fn few_volumes_are_chosen() {
        let file = |subject: &str| NzbFile {
            subject: format!("\"{subject}\""),
            posted: None,
            segments: vec![Segment {
                number: 1,
                bytes: 1,
                id: "a@b".into(),
            }],
        };
        let nzb = Nzb {
            files: ["a.rar", "a.par2", "a.vol0+1.par2", "a.vol1+2.par2"]
                .into_iter()
                .chain(["a.vol3+4.par2", "a.vol7-14.PAR2"])
                .map(file)
                .collect(),
            ..Nzb::default()
        };
        let choose = |had: &[usize], n| volumes(&nzb, &had.iter().copied().collect(), n);
        assert_eq!(choose(&[], 1), [2]);
        assert_eq!(choose(&[], 0), [2]);
        assert_eq!(choose(&[], 3), [4]);
        assert_eq!(choose(&[], 9), [5, 2]);
        assert_eq!(choose(&[2], 9), [5, 3]);
        assert_eq!(choose(&[], 100), [5, 4, 3, 2]);
        assert!(choose(&[2, 3, 4, 5], 1).is_empty());
    }
}
