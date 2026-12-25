//! Writing what comes out of an archive, held to what the archive said about it.

use apitorrent_text::text;
use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use crate::contents::Planned;
use crate::{Error, Watch};

/// How much is written between two looks at the free space.
const LOOK_EVERY: u64 = 64 << 20;

/// The folder an archive is unpacked to.
pub(crate) struct Out {
    root: PathBuf,
    state: Rc<RefCell<State>>,
}

struct State {
    watch: Arc<dyn Watch>,
    total: u64,
    done: u64,
    /// `done` at the last look at the free space.
    looked: u64,
    /// Files that are complete.
    files: usize,
    /// What went wrong while writing. The formats' readers pass on an [`io::Error`] at most.
    error: Option<Error>,
}

impl State {
    /// Keep `e`, and give the caller something to stop with.
    fn fail(&mut self, e: Error) -> io::Error {
        let short = io::Error::other(e.to_string());
        self.error.get_or_insert(e);
        short
    }
}

impl Out {
    pub fn new(root: &Path, total: u64, watch: Arc<dyn Watch>) -> Self {
        Self {
            root: root.to_path_buf(),
            state: Rc::new(RefCell::new(State {
                watch,
                total,
                done: 0,
                looked: 0,
                files: 0,
                error: None,
            })),
        }
    }

    fn place(&self, entry: &Planned) -> PathBuf {
        let mut path = self.root.clone();
        path.extend(&entry.path);
        path
    }

    /// Make every folder.
    pub fn folders(&self, planned: &[Planned]) -> Result<(), Error> {
        for entry in planned {
            let place = self.place(entry);
            let dir = if entry.folder {
                Some(place.as_path())
            } else {
                place.parent()
            };
            if let Some(dir) = dir {
                std::fs::create_dir_all(dir).map_err(|e| {
                    Error::io(text!("couldn't make {folder}", folder = dir.display()), e)
                })?;
            }
        }
        Ok(())
    }

    /// The file for `entry`, which nothing may be at yet.
    pub fn file(&self, entry: &Planned) -> io::Result<Output> {
        let path = self.place(entry);
        // Never over another file, and never with rights an archive asks for.
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| {
                let doing = text!("couldn't make {path}", path);
                self.state.borrow_mut().fail(Error::io(doing, e))
            })?;
        Ok(Output {
            file,
            path,
            left: entry.size,
            modified: entry.modified,
            finished: false,
            state: Rc::clone(&self.state),
        })
    }

    /// Unpack one file from `from`. What went wrong with the writing is in [`Out::error`].
    pub fn copy<R: Read + ?Sized>(&self, entry: &Planned, from: &mut R) -> io::Result<()> {
        let mut file = self.file(entry)?;
        io::copy(from, &mut file)?;
        file.flush()
    }

    /// What went wrong while writing, once.
    pub fn error(&self) -> Option<Error> {
        self.state.borrow_mut().error.take()
    }

    /// Check that every file was written.
    pub fn complete(&self, planned: &[Planned]) -> Result<(), Error> {
        let expected = planned.iter().filter(|p| !p.folder).count();
        if self.state.borrow().files == expected {
            Ok(())
        } else {
            Err(Error::Damaged("files are missing in it".to_owned()))
        }
    }
}

/// A file being unpacked. Flushing it ends it.
pub(crate) struct Output {
    file: std::fs::File,
    path: PathBuf,
    /// How many bytes it may still get.
    left: u64,
    modified: Option<SystemTime>,
    finished: bool,
    state: Rc<RefCell<State>>,
}

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.state.borrow_mut();
        if state.watch.stopped() {
            return Err(state.fail(Error::Stopped));
        }
        let len = buf.len() as u64;
        if len > self.left {
            return Err(state.fail(Error::Damaged(
                "a file in it is larger than it says".to_owned(),
            )));
        }
        if state.done + len > state.looked + LOOK_EVERY {
            state.looked = state.done;
            if let Err(e) = state.watch.room(state.total.saturating_sub(state.done)) {
                return Err(state.fail(Error::NoRoom(e)));
            }
        }
        let n = self.file.write(buf).map_err(|e| {
            let doing = text!("couldn't write {path}", path = self.path);
            state.fail(Error::io(doing, e))
        })?;
        self.left -= n as u64;
        state.done += n as u64;
        state.watch.progress(state.done, state.total);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        let mut state = self.state.borrow_mut();
        if self.left > 0 {
            return Err(state.fail(Error::Damaged(
                "a file in it is smaller than it says".to_owned(),
            )));
        }
        if let Some(at) = self.modified {
            // Some filesystems take no such time. The file is whole without it.
            let _ = self.file.set_modified(at);
        }
        self.file.sync_all().map_err(|e| {
            let doing = text!("couldn't write {path}", path = self.path);
            state.fail(Error::io(doing, e))
        })?;
        self.finished = true;
        state.files += 1;
        Ok(())
    }
}
