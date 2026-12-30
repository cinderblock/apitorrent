//! Films in Matroska (MKV) as MP4, for players that only know that. The video and the sound are the
//! same bytes in another container: nothing is decoded.
//!
//! The MP4 is never whole anywhere. A [`Plan`] says where everything goes in it, which takes only
//! the start of the film and its index, and a [`Reader`] makes any part of it from the part of the
//! film it comes from. So its length is known, and players can skip to any byte.
//!
//! It is a fragmented MP4: its tables of frames are spread over the file. An ordinary one has a
//! table of all frames at the start, for which the whole film would have to be read first.
//!
//! ```text
//! ftyp moov sidx | slot | slot | … | mfra
//!                  │
//!                  └ moof mdat free
//! ```
//!
//! Each entry of the film's index starts a *slot*: a fragment that starts with a key frame. How
//! large its frames are is known from the index, and how large their tables get at most from how
//! long it lasts, so a slot gets room for that. What it doesn't need is filled with nothing
//! (`free`). In a slot, the sound of each half second is next to its video, so that a player needs
//! little of it to play the two together.
//!
//! This has no I/O: a [`Source`] reads the film.

mod boxes;
mod codecs;
mod ebml;
mod matroska;
mod plan;
mod reader;
mod stream;

use bytes::Bytes;

pub use plan::Plan;
pub use reader::Reader;

/// It goes up when the same film becomes another MP4, so that nobody puts parts of both together.
pub const VERSION: u32 = 1;

/// A film to read.
pub trait Source: Send {
    type Error: Send;

    fn length(&self) -> u64;

    /// Up to `len` bytes from `from` on, and at least one unless the film ends there.
    fn read(
        &mut self,
        from: u64,
        len: usize,
    ) -> impl Future<Output = Result<Bytes, Self::Error>> + Send;
}

/// Why a film can't be an MP4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unfit {
    #[error("it isn't a Matroska file")]
    NotMatroska,
    #[error("it has no index")]
    NoIndex,
    #[error("its video can't be in an MP4 that players know")]
    Video,
    #[error("its sound can't be in an MP4 that players know")]
    Sound,
    #[error("it is damaged, or made in an unusual way")]
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error<E> {
    #[error(transparent)]
    Unfit(#[from] Unfit),
    /// The film can't be read.
    #[error("{0}")]
    Source(E),
}
