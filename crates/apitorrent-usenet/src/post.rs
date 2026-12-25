//! All that a post takes until its files can be used: downloading it, checking and repairing
//! it with its PAR2 files, and unpacking its archives.
//!
//! Every step works in the unfinished download's folder, and picks up what an earlier run
//! left there. [`finish`](crate::finish) then gives the files their place.

use apitorrent_text::{Text, text};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use apitorrent_fetch::{Backend as _, Ended, Stopped, Work};
use apitorrent_unpack::{Archive, Error, Limits, Listed, Problem, Watch, find};
use tokio_util::sync::CancellationToken;

use crate::download::{self, Fetch, fetched};
use crate::finish;
use crate::nzb::Nzb;
use crate::pool::{Pool, Way};
use crate::repair::{self, Checked, Failed, REPAIRED, Repairing};

/// The folder in an unfinished download's with what came out of its archives, each in a folder
/// with the number of its first part.
pub(crate) const UNPACKED: &str = "unpacked";
/// A file that no PAR2 set covers may be lost if it is less than this part of the post: often
/// a picture or a text about it.
const TRIFLE: u64 = 100;

/// What is being done.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    Downloading,
    /// Checking the files, and repairing them if that is needed.
    Checking,
    Unpacking,
}

/// Tells anybody who wants to know what is being done, and how much of it is.
#[derive(Debug, Default)]
pub struct Steps(Mutex<Now>);

#[derive(Debug, Default)]
enum Now {
    #[default]
    Downloading,
    Checking(Repairing),
    Unpacking(f64),
}

impl Steps {
    fn set(&self, now: Now) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = now;
    }

    /// The step, and how much of it is done, from 0 to 1. A download tells that itself.
    pub fn now(&self) -> (Step, Option<f64>) {
        match &*self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            Now::Downloading => (Step::Downloading, None),
            Now::Checking(repairing) => (Step::Checking, repairing.progress()),
            Now::Unpacking(done) => (Step::Unpacking, Some(*done)),
        }
    }
}

/// How to unpack a post.
#[derive(Clone)]
pub struct Unpacking {
    /// To try on its archives, after the one in the NZB file.
    pub passwords: Vec<String>,
    /// Whether the disk has room for this many more bytes. The error says why not.
    pub room: Arc<dyn Fn(u64) -> Result<(), Text> + Send + Sync>,
}

impl std::fmt::Debug for Unpacking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unpacking").finish_non_exhaustive()
    }
}

/// Gets a post.
#[derive(Debug)]
pub struct Get {
    pub pool: Arc<Pool>,
    pub way: Way,
    pub nzb: Arc<Nzb>,
    /// `None` leaves its archives packed.
    pub unpacking: Option<Unpacking>,
    pub steps: Arc<Steps>,
}

impl Get {
    /// Download, check, repair, and unpack the post into `work`'s folder.
    pub async fn run(&self, work: &Work) -> Result<Ended, Stopped> {
        let ended = self.steps(work).await;
        self.steps.set(Now::Downloading);
        ended
    }

    async fn steps(&self, work: &Work) -> Result<Ended, Stopped> {
        let part = &work.part;
        if finish::is_planned(part) {
            return Ok(Ended::Complete);
        }
        if self.whole(work).await? == Ended::Paused {
            return Ok(Ended::Paused);
        }
        let Some(how) = self.unpacking.clone() else {
            return Ok(Ended::Complete);
        };
        self.steps.set(Now::Unpacking(0.0));
        let watch: Arc<dyn Watch> = Arc::new(Follow {
            stop: work.stop.clone(),
            steps: self.steps.clone(),
            room: how.room,
        });
        let mut passwords: Vec<String> = self.nzb.password.iter().cloned().collect();
        passwords.extend(how.passwords);
        let (part, nzb) = (part.clone(), self.nzb.clone());
        match blocking(move || unpack(&part, &nzb, &passwords, &watch)).await? {
            Err(Error::Stopped) => Ok(Ended::Paused),
            Err(e @ (Error::PasswordNeeded | Error::WrongPassword)) => {
                Err(Stopped::NeedsPassword(e.text()))
            }
            Err(e @ (Error::NoRoom(_) | Error::Io { .. })) => Err(Stopped::Disk(e.text())),
            Err(e) => Err(Stopped::CantUnpack(e.text())),
            Ok(()) => Ok(Ended::Complete),
        }
    }

    /// Download it and repair it, with as many recovery volumes as that takes.
    async fn whole(&self, work: &Work) -> Result<Ended, Stopped> {
        let recovery: BTreeSet<usize> = self.recovery().collect();
        // Those that an earlier run found it needs.
        let here = |n: &usize| work.part.join(n.to_string()).is_file();
        let mut chosen: BTreeSet<usize> = recovery.iter().copied().filter(here).collect();
        loop {
            let mut lost = None;
            if !repair::is_begun(&work.part) {
                self.steps.set(Now::Downloading);
                let fetch = Fetch::new(self.pool.clone(), self.way.clone(), self.nzb.clone())
                    .skipping(recovery.difference(&chosen).copied());
                match fetch.run(work).await {
                    Ok(Ended::Complete) => {}
                    Err(Stopped::Incomplete(why)) => lost = Some(why),
                    other => return other,
                }
            }
            let more = match self.check(work).await? {
                None => return Ok(Ended::Paused),
                Some(Checked::Whole(names)) => {
                    let (part, nzb) = (work.part.clone(), self.nzb.clone());
                    let fine = blocking(move || nothing_else_is_lost(&part, &nzb, &names)).await?;
                    return match lost {
                        Some(why) if !fine? => Err(Stopped::Incomplete(why)),
                        _ => Ok(Ended::Complete),
                    };
                }
                Some(Checked::Unknown) if lost.is_none() => return Ok(Ended::Complete),
                // The PAR2 file itself may be lost. Every volume has all that is in it.
                Some(Checked::Unknown) => repair::volumes(&self.nzb, &chosen, 1),
                Some(Checked::Short(blocks)) => repair::volumes(&self.nzb, &chosen, blocks),
            };
            if more.is_empty() {
                let why = lost.unwrap_or_else(|| text!("some of its files are damaged"));
                return Err(Stopped::Incomplete(if recovery.is_empty() {
                    why
                } else {
                    text!(
                        "{why}, and there isn't enough recovery data to repair it",
                        why
                    )
                }));
            }
            chosen.extend(more);
        }
    }

    fn recovery(&self) -> impl Iterator<Item = usize> {
        let files = self.nzb.files.iter().enumerate();
        files
            .filter(|(_, f)| f.is_recovery_volume())
            .map(|(n, _)| n)
    }

    /// `None` when it was told to stop.
    async fn check(&self, work: &Work) -> Result<Option<Checked>, Stopped> {
        let repairing = Repairing::default();
        self.steps.set(Now::Checking(repairing.clone()));
        let (part, nzb, job) = (work.part.clone(), self.nzb.clone(), repairing.clone());
        let mut checked = tokio::task::spawn_blocking(move || repair::repair(&part, &nzb, &job));
        let done = tokio::select! {
            done = &mut checked => done,
            () = work.stop.cancelled() => {
                repairing.stop();
                // It may be moving files.
                checked.await
            }
        };
        match done.unwrap_or_else(|e| Err(io::Error::other(e).into())) {
            Ok(checked) => Ok(Some(checked)),
            Err(Failed::Stopped) => Ok(None),
            Err(e @ Failed::Hopeless(_)) => Err(Stopped::Incomplete(e.text())),
            Err(Failed::Disk(e)) => Err(Stopped::Disk(Text::from(e))),
        }
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Stopped> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Stopped::Disk(Text::raw(e)))
}

/// Whether the files that the PAR2 sets have nothing to say about are here too, but for
/// trifles. `names` are those of the files they cover.
fn nothing_else_is_lost(part: &Path, nzb: &Nzb, names: &[String]) -> Result<bool, Stopped> {
    let disk = |e: io::Error| Stopped::Disk(Text::from(e));
    let covered: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let spent = repair::spent(part).map_err(disk)?;
    let is_covered = |n: &usize| {
        let name = nzb.files[*n].name().map(|n| n.to_lowercase());
        name.is_some_and(|n| covered.contains(&n))
    };
    if !(0..nzb.files.len()).any(|n| is_covered(&n)) {
        // Its files go by other names here, so what is lost can't be told from what was
        // rebuilt.
        return Ok(true);
    }
    let lost = download::damaged(part, nzb).map_err(disk)?;
    let all = nzb.bytes();
    let mut lost = lost.into_iter().filter(|n| {
        let par2 = nzb.files[*n]
            .name()
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".par2"));
        !par2 && !is_covered(n) && !spent.contains(&n.to_string())
    });
    Ok(lost.all(|n| nzb.files[n].bytes() < all / TRIFLE))
}

/// A file of an unfinished download that is complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ready {
    /// Where it is in the download's folder, with `/`.
    pub from: String,
    /// Its path, with `/`.
    pub path: String,
    /// It is only for checking the others, and that is done.
    pub par2: bool,
}

/// The files that are ready, except for what came out of archives.
pub(crate) fn ready(part: &Path, nzb: &Nzb) -> io::Result<Vec<Ready>> {
    let mut out = Vec::new();
    for path in files_in(&part.join(REPAIRED))? {
        out.push(Ready {
            from: format!("{REPAIRED}/{path}"),
            path,
            par2: false,
        });
    }
    let checked = repair::is_begun(part);
    let spent = repair::spent(part)?;
    let mut taken: HashSet<String> = out.iter().map(|r| r.path.to_lowercase()).collect();
    for file in fetched(part, nzb)? {
        let from = file.at.file_name().unwrap_or_default().to_string_lossy();
        if spent.contains(&*from) || !file.at.is_file() {
            continue;
        }
        // The beginning of one may be lost.
        let named = file.name.to_ascii_lowercase().ends_with(".par2");
        out.push(Ready {
            from: from.into_owned(),
            path: download::unused(file.name, &mut taken),
            par2: checked && (named || repair::is_par2(&file.at)?),
        });
    }
    Ok(out)
}

/// The files below `dir`, with `/`, sorted. None if it isn't there.
pub(crate) fn files_in(dir: &Path) -> io::Result<Vec<String>> {
    fn add(dir: &Path, above: &str, out: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string();
            let name = name.map_err(|_| io::Error::other(text!("a file's name isn't text")))?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                add(&entry.path(), &format!("{above}{name}/"), out)?;
            } else if kind.is_file() {
                out.push(format!("{above}{name}"));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    match add(dir, "", &mut out) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !dir.exists() => {}
        done => done?,
    }
    out.sort();
    Ok(out)
}

/// `path`, with `/`, in `dir`.
pub(crate) fn below(dir: &Path, path: &str) -> PathBuf {
    path.split('/').fold(dir.to_path_buf(), |p, c| p.join(c))
}

/// An archive among the files that are ready.
pub(crate) struct Packed {
    found: apitorrent_unpack::Found,
    /// The folder in [`UNPACKED`] for its files.
    pub folder: String,
}

impl Packed {
    /// Its name, without the ending.
    pub fn name(&self) -> &str {
        let folder = &self.found.folder;
        folder.rsplit_once('/').map_or(folder, |(_, name)| name)
    }

    /// Its files, by their number in the list.
    pub fn parts(&self) -> &[usize] {
        &self.found.parts
    }
}

pub(crate) fn archives(ready: &[Ready]) -> Vec<Packed> {
    let listed: Vec<Listed<'_>> = ready
        .iter()
        .map(|r| Listed {
            path: &r.path,
            here: true,
        })
        .collect();
    let found = find(&listed).into_iter().filter(|f| f.kind.unpacks());
    found
        .map(|found| Packed {
            folder: found.parts[0].to_string(),
            found,
        })
        .collect()
}

/// Unpack what isn't yet. An archive that this program can't unpack, or won't, stays as it is.
fn unpack(
    part: &Path,
    nzb: &Nzb,
    passwords: &[String],
    watch: &Arc<dyn Watch>,
) -> Result<(), Error> {
    let io = |doing: Text| move |error| Error::Io { doing, error };
    let ready = ready(part, nzb).map_err(io(text!("couldn't read the download's folder")))?;
    let all = part.join(UNPACKED);
    for packed in archives(&ready) {
        let into = all.join(&packed.folder);
        if into.is_dir() {
            continue;
        }
        match &packed.found.problem {
            Some(Problem::Missing(part)) => return Err(Error::MissingPart(part.clone())),
            Some(Problem::SplitZip) => continue,
            None => {}
        }
        let parts = packed.parts().iter();
        let parts = parts.map(|n| below(part, &ready[*n].from)).collect();
        let working = all.join("working");
        match fs::remove_dir_all(&working) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(io(text!("couldn't clear the folder to unpack to"))(e));
            }
            _ => {}
        }
        fs::create_dir_all(&all).map_err(io(text!("couldn't make the folder to unpack to")))?;
        let done = Archive::open(packed.found.kind, parts, passwords, Limits::default())
            .and_then(|a| a.unpack(&working, watch));
        match done {
            Ok(()) => {
                fs::rename(&working, &into)
                    .map_err(io(text!("couldn't keep what was unpacked")))?;
            }
            Err(e @ (Error::Refused(_) | Error::Unsupported(_))) => {
                tracing::warn!(error = %e, "an archive in a Usenet post stays packed");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

struct Follow {
    stop: CancellationToken,
    steps: Arc<Steps>,
    room: Arc<dyn Fn(u64) -> Result<(), Text> + Send + Sync>,
}

impl Watch for Follow {
    fn stopped(&self) -> bool {
        self.stop.is_cancelled()
    }

    fn progress(&self, done: u64, total: u64) {
        #[expect(clippy::cast_precision_loss, reason = "to show")]
        let part = done as f64 / total.max(1) as f64;
        self.steps.set(Now::Unpacking(part));
    }

    fn room(&self, more: u64) -> Result<(), Text> {
        (self.room)(more)
    }
}

#[cfg(test)]
mod tests;
