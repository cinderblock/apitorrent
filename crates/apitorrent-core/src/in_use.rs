//! What is being sent to people ([`InUse`]), and the key with which programs on this machine ask
//! whether a restart is fine.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use apitorrent_media::in_use::{InUse, LONGEST_WAIT, NotYet, QUIET, Use};

use crate::Core;

/// The key that programs on this machine show to ask whether a restart is fine. Only who may
/// read the data directory has it. Behind a reverse proxy on the same machine, every request
/// comes from there, so an address says nothing.
#[derive(Debug, Default)]
pub(crate) struct LocalKey(OnceLock<String>);

/// Where the key is kept.
pub fn local_key_file(data_dir: &Path) -> PathBuf {
    data_dir.join("local-key")
}

impl Core {
    /// What is being sent to people.
    pub fn sending(&self) -> &InUse {
        &self.inner.in_use
    }

    /// Write a new key for programs on this machine (see [`local_key_file`]).
    pub fn make_local_key(&self) -> io::Result<()> {
        let key = hex::encode(rand::random::<[u8; 32]>());
        let path = local_key_file(&self.inner.config.data_dir);
        crate::automation::channel::write_private_for_now(&path, key.as_bytes())?;
        self.inner.local_key.0.get_or_init(|| key);
        Ok(())
    }

    pub fn is_local_key(&self, given: &str) -> bool {
        self.inner.local_key.0.get().is_some_and(|key| {
            aws_lc_rs::constant_time::verify_slices_are_equal(key.as_bytes(), given.as_bytes())
                .is_ok()
        })
    }
}
