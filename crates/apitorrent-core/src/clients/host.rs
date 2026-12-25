//! The machine a client runs on: this one, or another.

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apitorrent_import::files::Files;
use apitorrent_import::line::Line;
use apitorrent_import::machine::Machine;
use apitorrent_import::system::{Places, There};
use apitorrent_types::ClientKind;

/// Where a client's files are read, and where it is asked from.
#[derive(Debug, Clone, Default)]
pub struct Host {
    other: Option<Other>,
    /// Look here, instead of in the usual places.
    #[cfg(test)]
    pub(super) places: Option<Places>,
}

#[derive(Debug, Clone)]
struct Other {
    machine: Arc<dyn Machine>,
    /// The account's home directory.
    home: PathBuf,
    /// Copies of its files are kept in here, while they are used.
    copies: PathBuf,
}

impl Host {
    /// This machine.
    #[must_use]
    pub fn here() -> Self {
        Self::default()
    }

    /// The same, looking in these places.
    #[cfg(test)]
    pub(crate) fn looking_in(self, places: Places) -> Self {
        Self {
            places: Some(places),
            ..self
        }
    }

    /// Another machine. Copies of the files read there are kept under `copies`, only while
    /// they are used.
    ///
    /// # Errors
    ///
    /// A message for the user: the connection was lost.
    pub async fn other(machine: Arc<dyn Machine>, copies: &Path) -> Result<Self, Text> {
        let home = machine.home().await.map_err(Text::from)?;
        Ok(Self {
            other: Some(Other {
                machine,
                home: PathBuf::from(home),
                copies: copies.to_path_buf(),
            }),
            #[cfg(test)]
            places: None,
        })
    }

    #[must_use]
    pub fn is_here(&self) -> bool {
        self.other.is_none()
    }

    /// Where connections to its clients are made from.
    pub(super) fn line(&self) -> Line {
        match &self.other {
            None => Line::here(),
            Some(o) => Line::through(o.machine.clone()),
        }
    }

    /// Run `read` on the files as they are now, off the async runtime. It is given where to
    /// look for each client. It may run several times, so it must only read.
    ///
    /// # Errors
    ///
    /// A message for the user: the connection was lost, or nothing can be copied here.
    pub(super) async fn read<T: Send + 'static>(
        &self,
        read: impl Fn(&dyn Fn(ClientKind) -> Places) -> T + Send + Sync + 'static,
    ) -> Result<T, Text> {
        #[cfg(test)]
        let fixed = self.places.clone();
        #[cfg(not(test))]
        let fixed: Option<Places> = None;
        let Some(other) = self.other.clone() else {
            let run = move || {
                read(&|client| fixed.clone().unwrap_or_else(|| super::places(client, None)))
            };
            return Ok(tokio::task::spawn_blocking(run)
                .await
                .expect("reading a client's files panicked"));
        };
        let failed = |e: Text| {
            text!(
                "its files on {machine} couldn't be read: {why}",
                machine = other.machine.name().to_string(),
                why = e
            )
        };
        let files = Files::of_other(&other.copies).map_err(|e| failed(e.into()))?;
        let home = other.home.clone();
        let read = move |files: &Files| {
            let there = There {
                files: files.clone(),
                home: home.clone(),
            };
            read(&|client| match &fixed {
                Some(p) => Places {
                    files: files.clone(),
                    ..p.clone()
                },
                None => super::places(client, Some(&there)),
            })
        };
        files
            .look(&*other.machine, read)
            .await
            .map_err(|e| failed(e.into()))
    }
}
