//! The blocks of a Matroska file, one after another from any cluster on.

use bytes::{Buf as _, Bytes, BytesMut};

use crate::ebml::{Elements, Head, LONGEST_HEAD, unsigned};
use crate::matroska::{Block, block, id};
use crate::{Error, Source, Unfit};

/// How much is read at once.
const CHUNK: usize = 256 * 1024;
/// A frame is never near this.
const LARGEST_BLOCK: usize = 64 << 20;

/// Reads a part of a file from its start to its end, except what is skipped.
pub(crate) struct Stream {
    /// The place in the file of the next byte.
    at: u64,
    /// Where it stops.
    end: u64,
    /// What was read from there on.
    buf: BytesMut,
    cluster: Option<Cluster>,
}

#[derive(Clone, Copy)]
struct Cluster {
    at: u64,
    end: Option<u64>,
    time: Option<i64>,
}

/// A block, and where it was.
pub(crate) struct Found {
    pub cluster: u64,
    /// In ticks.
    pub time: i64,
    pub block: Block,
}

impl Stream {
    pub fn new(at: u64, end: u64) -> Self {
        Self {
            at,
            end,
            buf: BytesMut::new(),
            cluster: None,
        }
    }

    pub fn at(&self) -> u64 {
        self.at
    }

    /// Have `n` bytes here, or as many as there are.
    async fn fill<S: Source>(&mut self, source: &mut S, n: usize) -> Result<(), Error<S::Error>> {
        while self.buf.len() < n {
            let from = self.at + self.buf.len() as u64;
            let left = usize::try_from(self.end.saturating_sub(from)).unwrap_or(usize::MAX);
            let len = (n - self.buf.len()).max(CHUNK).min(left);
            if len == 0 {
                break;
            }
            let bytes = source.read(from, len).await.map_err(Error::Source)?;
            if bytes.is_empty() {
                break;
            }
            self.buf.extend_from_slice(&bytes);
        }
        Ok(())
    }

    fn skip(&mut self, n: u64) {
        self.at = self.at.saturating_add(n);
        match usize::try_from(n) {
            Ok(n) if n <= self.buf.len() => self.buf.advance(n),
            _ => self.buf.clear(),
        }
    }

    /// The start of the next element, which stays the next. `None` at the end.
    pub async fn head<S: Source>(
        &mut self,
        source: &mut S,
    ) -> Result<Option<Head>, Error<S::Error>> {
        self.fill(source, LONGEST_HEAD).await?;
        if self.buf.is_empty() {
            return Ok(None);
        }
        let head = Head::parse(&self.buf).ok_or(Unfit::Broken)?;
        Ok(Some(head))
    }

    /// Go into the element that `head` is of.
    pub fn enter(&mut self, head: Head) {
        self.skip(head.len as u64);
    }

    /// Go past the element that `head` is of.
    pub fn pass(&mut self, head: Head) -> Result<(), Unfit> {
        let size = head.size.ok_or(Unfit::Broken)?;
        self.skip(size.saturating_add(head.len as u64));
        Ok(())
    }

    /// The content of the element that `head` is of; `None` when the file ends in it.
    pub async fn content<S: Source>(
        &mut self,
        source: &mut S,
        head: Head,
        most: usize,
    ) -> Result<Option<Bytes>, Error<S::Error>> {
        let size = head.size.and_then(|n| usize::try_from(n).ok());
        let size = size.filter(|n| *n <= most).ok_or(Unfit::Broken)?;
        self.fill(source, head.len + size).await?;
        if self.buf.len() < head.len + size {
            return Ok(None);
        }
        self.enter(head);
        self.at += size as u64;
        Ok(Some(self.buf.split_to(size).freeze()))
    }

    /// The next block; `None` at the end.
    pub async fn next<S: Source>(
        &mut self,
        source: &mut S,
    ) -> Result<Option<Found>, Error<S::Error>> {
        loop {
            if self
                .cluster
                .is_some_and(|c| c.end.is_some_and(|end| self.at >= end))
            {
                self.cluster = None;
            }
            let Some(head) = self.head(source).await? else {
                return Ok(None);
            };
            match head.id {
                id::CLUSTER => {
                    let at = self.at;
                    self.enter(head);
                    self.cluster = Some(Cluster {
                        at,
                        end: head.size.map(|n| self.at.saturating_add(n)),
                        time: None,
                    });
                }
                other if id::is_top(other) => {
                    self.cluster = None;
                    self.pass(head)?;
                }
                id::CLUSTER_TIME => {
                    let time = self.time(source, head).await?;
                    self.cluster.as_mut().ok_or(Unfit::Broken)?.time = Some(time);
                }
                id::SIMPLE_BLOCK | id::BLOCK_GROUP => {
                    let cluster = self.cluster.ok_or(Unfit::Broken)?;
                    let time = cluster.time.ok_or(Unfit::Broken)?;
                    let content = self.content(source, head, LARGEST_BLOCK).await?;
                    let Some(content) = content else {
                        return Ok(None);
                    };
                    let found = if head.id == id::SIMPLE_BLOCK {
                        block(&content, None)
                    } else {
                        grouped(&content)
                    };
                    // One that can't be read is left out, as players do.
                    if let Some(block) = found {
                        return Ok(Some(Found {
                            cluster: cluster.at,
                            time: time.saturating_add(block.time.into()),
                            block,
                        }));
                    }
                }
                _ => self.pass(head)?,
            }
        }
    }

    /// Go to a place in the content of the cluster that comes next, once its time is known.
    pub async fn jump<S: Source>(
        &mut self,
        source: &mut S,
        place: u64,
    ) -> Result<(), Error<S::Error>> {
        let head = self.head(source).await?;
        let Some(head) = head.filter(|h| h.id == id::CLUSTER) else {
            return Ok(());
        };
        let at = self.at;
        self.enter(head);
        let content = self.at;
        // Its time is the first in it, or behind a checksum.
        let time = loop {
            let Some(head) = self.head(source).await? else {
                return Ok(());
            };
            match head.id {
                id::CLUSTER_TIME => break self.time(source, head).await?,
                id::SIMPLE_BLOCK | id::BLOCK_GROUP => return Err(Unfit::Broken.into()),
                _ => self.pass(head)?,
            }
        };
        self.cluster = Some(Cluster {
            at,
            end: head.size.map(|n| content.saturating_add(n)),
            time: Some(time),
        });
        let to = content.saturating_add(place);
        if to > self.at {
            self.skip(to - self.at);
        }
        Ok(())
    }

    /// A cluster's time.
    async fn time<S: Source>(
        &mut self,
        source: &mut S,
        head: Head,
    ) -> Result<i64, Error<S::Error>> {
        let content = self.content(source, head, 8).await?;
        let time = content.and_then(|c| unsigned(&c)?.try_into().ok());
        Ok(time.ok_or(Unfit::Broken)?)
    }
}

/// The block in a group. It is a key frame when it refers to no other.
fn grouped(content: &Bytes) -> Option<Block> {
    let mut found = None;
    let mut key = true;
    for (id, b) in Elements(content) {
        match id {
            id::BLOCK => found = Some(content.slice_ref(b)),
            id::REFERENCE => key = false,
            _ => {}
        }
    }
    block(&found?, Some(key))
}
