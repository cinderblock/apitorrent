//! A zip that is made while it is sent, never on disk, and whose exact size is known before.
//!
//! Nothing is compressed: films, music, and archives hardly shrink. The data still goes in
//! Deflate's form, as its uncompressed blocks (RFC 1951, 3.2.4), because a file's checksum is
//! only known after it was sent. Then it follows the data, and programs that unpack a zip as it
//! arrives can only find the end of such a file when it is Deflate. That costs 5 bytes in 64
//! KiB.
//!
//! One that broke off can go on: the same files, dated with the same time, make the same zip.
//! Its tag has both, so nothing is remembered but the checksums of what was read, which save
//! reading it all again.

use apitorrent_text::text;
use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use crc32fast::Hasher;
use sha2::{Digest as _, Sha256};
use tokio::sync::mpsc;

use apitorrent_core::content::{ContentFile, OpenFile};
use apitorrent_core::{Core, Key};

use crate::content_routes::Access;
use apitorrent_http::{Grant as _, Slot};

/// What one of Deflate's uncompressed blocks holds at most.
const BLOCK: usize = 0xffff;
const BLOCK_HEAD: usize = 5;
/// How much of a file is read at a time.
const CHUNK: usize = 4 * BLOCK;

/// From here on, a size or an offset doesn't fit in 32 bits and goes in a ZIP64 field.
const LIMIT_32: u64 = 0xffff_ffff;
const LIMIT_16: usize = 0xffff;

const DEFLATE: u16 = 8;
/// The checksum follows the data; the name is UTF-8.
const FLAGS: u16 = 1 << 3 | 1 << 11;

/// A file to go in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    pub index: usize,
    /// Its path in the zip, with `/` between folders.
    pub path: String,
    pub size: u64,
}

/// What a zip of `files` is called, and what goes in it. The innermost folder they are all in
/// becomes the zip's only folder; without one, it is named after the torrent.
pub(crate) fn items(torrent: &str, files: Vec<ContentFile>) -> (String, Vec<Item>) {
    let folders = |f: &ContentFile| f.path[..f.path.len().saturating_sub(1)].to_vec();
    let mut common = files.first().map(folders).unwrap_or_default();
    for f in &files {
        let theirs = folders(f);
        let same = common.iter().zip(&theirs).take_while(|(a, b)| a == b);
        let same = same.count();
        common.truncate(same);
    }
    let above = common.len().saturating_sub(1);
    let name = common.pop().unwrap_or_else(|| torrent.to_owned());
    let items = files
        .into_iter()
        .map(|f| {
            let mut path = f.path[above..].join("/");
            // Longer than a zip can say, which only a torrent made to cause trouble has.
            if path.len() > LIMIT_16 {
                let name = f.path.last().map_or("", String::as_str);
                path = format!("{} {name}", f.index).chars().take(1000).collect();
            }
            Item {
                index: f.index,
                path,
                size: f.length,
            }
        })
        .collect();
    (name, items)
}

/// The checksum of a file's first `length` bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Prefix {
    crc: u32,
    length: u64,
}

impl Prefix {
    /// With `data` after it.
    fn then(self, data: &[u8]) -> Self {
        let mut crc = Hasher::new_with_initial_len(self.crc, self.length);
        crc.update(data);
        Self {
            crc: crc.finalize(),
            length: self.length + data.len() as u64,
        }
    }
}

/// How many torrents [`Checksums`] are kept of.
const MOST_TORRENTS: usize = 64;

/// The checksums of what went into zips, by torrent and file. What a torrent's file holds never
/// changes, so they stay right.
#[derive(Debug, Clone, Default)]
pub(crate) struct Checksums(Arc<Mutex<HashMap<String, HashMap<usize, Prefix>>>>);

impl Checksums {
    fn get(&self, id: &str, index: usize) -> Prefix {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let known = all.get(id).and_then(|files| files.get(&index));
        known.copied().unwrap_or_default()
    }

    /// Keep one, unless a longer one is known.
    fn keep(&self, id: &str, index: usize, new: Prefix) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !all.contains_key(id) {
            if all.len() >= MOST_TORRENTS
                && let Some(any) = all.keys().next().cloned()
            {
                all.remove(&any);
            }
            all.insert(id.to_owned(), HashMap::new());
        }
        let known = all
            .get_mut(id)
            .expect("it was put there")
            .entry(index)
            .or_default();
        if new.length > known.length {
            *known = new;
        }
    }
}

/// Where a zip's files come from.
pub(crate) struct Source {
    pub core: Core,
    pub key: Key,
    pub checksums: Checksums,
}

impl Source {
    async fn open(&self, item: &Item) -> io::Result<OpenFile> {
        let file = self.core.open_file(&self.key, item.index).await;
        file.map_err(io::Error::other)
    }

    /// The checksum of a file up to `until`, which reads what isn't known of it.
    async fn checksum(
        &self,
        item: &Item,
        until: u64,
        file: &mut OpenFile,
        access: &mut Access,
    ) -> io::Result<Prefix> {
        let mut sum = self.checksums.get(&self.key.id, item.index);
        if sum.length > until {
            sum = Prefix::default();
        }
        while sum.length < until {
            let data = read(file, sum.length, until, access).await?;
            sum = sum.then(&data);
            self.checksums.keep(&self.key.id, item.index, sum);
        }
        Ok(sum)
    }
}

/// The next chunk of a file, from `at` and not past `until`.
async fn read(file: &mut OpenFile, at: u64, until: u64, access: &mut Access) -> io::Result<Bytes> {
    if !access.holds().await {
        return Err(io::Error::other(text!("access was taken away")));
    }
    let len = usize::try_from((until - at).min(CHUNK as u64)).expect("small");
    file.read(at, len).await.map_err(io::Error::other)
}

/// A zip still to be made.
#[derive(Debug)]
pub(crate) struct Zip {
    items: Vec<Item>,
    /// The files' time: when the zip was asked for.
    time: Time,
}

#[derive(Debug, Clone, Copy)]
struct Time {
    unix: u32,
    dos_date: u16,
    dos_time: u16,
}

/// A file that was written: what its entry in the directory says of it.
struct Written {
    crc: u32,
    /// Where it starts.
    offset: u64,
}

impl Zip {
    pub(crate) fn new(items: Vec<Item>, now: SystemTime) -> Self {
        Self {
            items,
            time: Time::of(now),
        }
    }

    /// The zip that [`Self::tag`] gave `tag`, if `items` of torrent `id` are still what is in it.
    pub(crate) fn tagged(id: &str, items: &[Item], tag: &str) -> Option<Self> {
        let (_, rest) = tag.rsplit_once("-zip-")?;
        let (time, _) = rest.split_once('-')?;
        let secs = u32::from_str_radix(time, 16).ok()?;
        let then = UNIX_EPOCH + std::time::Duration::from_secs(secs.into());
        let zip = Self::new(items.to_vec(), then);
        (zip.tag(id) == tag).then_some(zip)
    }

    /// Its `ETag`: two zips with the same one are the same, byte for byte.
    pub(crate) fn tag(&self, id: &str) -> String {
        let mut hash = Sha256::new();
        for item in &self.items {
            hash.update((item.index as u64).to_le_bytes());
            hash.update(item.size.to_le_bytes());
            hash.update((item.path.len() as u64).to_le_bytes());
            hash.update(item.path.as_bytes());
        }
        let hash = hash.finalize();
        let hash = u64::from_le_bytes(hash[..8].try_into().expect("8 bytes"));
        format!("\"{id}-zip-{:x}-{hash:016x}\"", self.time.unix)
    }

    /// How long the whole zip will be.
    pub(crate) fn length(&self) -> u64 {
        let mut at = 0;
        let mut directory = 0;
        for item in &self.items {
            let written = Written { crc: 0, offset: at };
            directory += self.entry(item, &written).len() as u64;
            at += self.head(item).len() as u64
                + packed_size(item.size)
                + descriptor(item, 0).len() as u64;
        }
        at + directory + end(self.items.len(), at, directory).len() as u64
    }

    /// The zip's bytes in `part`, as they are made. An error ends them short of that.
    pub(crate) fn into_body(
        self,
        from: Source,
        part: Range<u64>,
        access: Access,
        slot: Slot,
    ) -> Body {
        // One chunk waits while the last one goes out.
        let (tx, rx) = mpsc::channel(1);
        tokio::spawn(async move {
            let work = self.write(&from, part, access, &tx, &slot);
            let result = tokio::select! {
                r = work => r,
                // Whoever wanted it is gone.
                () = tx.closed() => return,
            };
            if let Err(e) = result {
                tracing::debug!(error = %e, "a zip ended early");
                let _ = tx.send(Err(e)).await;
            }
        });
        Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|x| (x, rx))
        }))
    }

    async fn write(
        &self,
        from: &Source,
        part: Range<u64>,
        mut access: Access,
        tx: &mpsc::Sender<io::Result<Bytes>>,
        slot: &Slot,
    ) -> io::Result<()> {
        let mut out = Out {
            tx,
            slot,
            at: 0,
            part,
        };
        // Where each file starts, and its checksum if it was needed on the way.
        let mut written = Vec::with_capacity(self.items.len());
        for item in &self.items {
            if out.is_done() {
                return Ok(());
            }
            let offset = out.at;
            out.send(self.head(item)).await?;
            let after = descriptor(item, 0).len() as u64;
            let crc = if out.skips(packed_size(item.size) + after) {
                None
            } else {
                Some(self.write_file(item, from, &mut access, &mut out).await?)
            };
            written.push((offset, crc));
        }
        if out.is_done() {
            return Ok(());
        }
        let start = out.at;
        for (item, (offset, crc)) in self.items.iter().zip(written) {
            let crc = if let Some(crc) = crc {
                crc
            } else {
                let mut file = from.open(item).await?;
                let sum = from.checksum(item, item.size, &mut file, &mut access);
                sum.await?.crc
            };
            out.send(self.entry(item, &Written { crc, offset })).await?;
        }
        let end = end(self.items.len(), start, out.at - start);
        out.send(end).await
    }

    /// Send a file's data and what goes after it, but for what is before the part asked for.
    /// Returns its checksum.
    async fn write_file(
        &self,
        item: &Item,
        from: &Source,
        access: &mut Access,
        out: &mut Out<'_>,
    ) -> io::Result<u32> {
        let mut file = from.open(item).await?;
        // The chunks before the one the part starts in needn't be read. The last one always is.
        let before = out.part.start.saturating_sub(out.at) / packed_size(CHUNK as u64);
        let before = before.min(item.size.saturating_sub(1) / CHUNK as u64);
        let first = before * CHUNK as u64;
        out.at += before * packed_size(CHUNK as u64);
        let mut sum = from.checksums.get(&from.key.id, item.index);
        // The checksum of what is sent, for when less than that is known of what came before.
        let mut rest = (sum.length < first).then(Hasher::new);
        let mut at = first;
        loop {
            let data = read(&mut file, at, item.size, access).await?;
            if let Some(rest) = &mut rest {
                rest.update(&data);
            } else if let Some(new) = sum
                .length
                .checked_sub(at)
                .and_then(|known| data.get(usize::try_from(known).ok()?..))
                .filter(|new| !new.is_empty())
            {
                sum = sum.then(new);
                from.checksums.keep(&from.key.id, item.index, sum);
            }
            at += data.len() as u64;
            out.send(blocks(&data, at == item.size)).await?;
            if out.is_done() {
                // Nobody asks for the checksum any more.
                return Ok(0);
            }
            if at == item.size {
                break;
            }
        }
        if let Some(rest) = rest {
            let known = from.checksum(item, first, &mut file, access).await?;
            let mut all = Hasher::new_with_initial_len(known.crc, known.length);
            all.combine(&rest);
            sum = Prefix {
                crc: all.finalize(),
                length: item.size,
            };
            from.checksums.keep(&from.key.id, item.index, sum);
        }
        out.send(descriptor(item, sum.crc)).await?;
        Ok(sum.crc)
    }

    /// What goes before a file's data.
    fn head(&self, item: &Item) -> Vec<u8> {
        let big = is_big(item);
        let mut b = Vec::with_capacity(80 + item.path.len());
        u32s(&mut b, &[0x0403_4b50]);
        u16s(&mut b, &[version(big), FLAGS, DEFLATE]);
        u16s(&mut b, &[self.time.dos_time, self.time.dos_date]);
        // The checksum and the sizes come after the data. A ZIP64 field here says that those
        // sizes have 64 bits.
        let size = if big { u32::MAX } else { 0 };
        u32s(&mut b, &[0, size, size]);
        let extra = if big { 20 } else { 0 } + Time::FIELD;
        u16s(&mut b, &[name_length(item), extra]);
        b.extend(item.path.as_bytes());
        if big {
            u16s(&mut b, &[1, 16]);
            u64s(&mut b, &[0, 0]);
        }
        self.time.field(&mut b);
        b
    }

    /// A file's entry in the directory at the end.
    fn entry(&self, item: &Item, w: &Written) -> Vec<u8> {
        let packed = packed_size(item.size);
        // The ZIP64 field has only what doesn't fit where it belongs, in this order.
        let wide: Vec<u64> = [item.size, packed, w.offset]
            .into_iter()
            .filter(|&n| n >= LIMIT_32)
            .collect();
        let mut b = Vec::with_capacity(96 + item.path.len());
        u32s(&mut b, &[0x0201_4b50]);
        let version = version(!wide.is_empty() || is_big(item));
        // Made by: Unix, for the permissions below.
        u16s(&mut b, &[3 << 8 | version, version, FLAGS, DEFLATE]);
        u16s(&mut b, &[self.time.dos_time, self.time.dos_date]);
        u32s(&mut b, &[w.crc, narrow(packed), narrow(item.size)]);
        let wide_field = if wide.is_empty() {
            0
        } else {
            4 + 8 * u16::try_from(wide.len()).expect("three at most")
        };
        u16s(&mut b, &[name_length(item), wide_field + Time::FIELD]);
        // No comment, on disk 0, nothing special inside.
        u16s(&mut b, &[0, 0, 0]);
        // An ordinary file, for its owner to write and all to read.
        u32s(&mut b, &[0o100_644 << 16, narrow(w.offset)]);
        b.extend(item.path.as_bytes());
        if !wide.is_empty() {
            u16s(&mut b, &[1, wide_field - 4]);
            u64s(&mut b, &wide);
        }
        self.time.field(&mut b);
        b
    }
}

/// Where the zip goes: all of it is made, or passed over, but only `part` of it is sent.
struct Out<'a> {
    tx: &'a mpsc::Sender<io::Result<Bytes>>,
    slot: &'a Slot,
    /// Where in the zip the next bytes belong.
    at: u64,
    part: Range<u64>,
}

impl Out<'_> {
    async fn send(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        let length = bytes.len() as u64;
        let within = |place: u64| {
            let place = place.saturating_sub(self.at).min(length);
            usize::try_from(place).expect("within what is in memory")
        };
        let (from, to) = (within(self.part.start), within(self.part.end));
        self.at += length;
        if from >= to {
            return Ok(());
        }
        self.tx
            .send(Ok(Bytes::from(bytes).slice(from..to)))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        self.slot.sent();
        Ok(())
    }

    /// Pass over the next `length` bytes, if all of them are before the part asked for.
    fn skips(&mut self, length: u64) -> bool {
        let skips = self.at + length <= self.part.start;
        if skips {
            self.at += length;
        }
        skips
    }

    fn is_done(&self) -> bool {
        self.at >= self.part.end
    }
}

impl Time {
    /// The size of [`Self::field`].
    const FIELD: u16 = 9;

    fn of(now: SystemTime) -> Self {
        let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // Days to a date (Howard Hinnant's `civil_from_days`), for years from 1970 on.
        let days = secs / 86400 + 719_468;
        let era = days / 146_097;
        let doe = days % 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + u64::from(month <= 2);
        let small = |n: u64| u16::try_from(n).unwrap_or(u16::MAX);
        let second = secs % 86400;
        Self {
            unix: u32::try_from(secs).unwrap_or(u32::MAX),
            dos_date: small(year.clamp(1980, 2107) - 1980) << 9 | small(month) << 5 | small(day),
            dos_time: small(second / 3600) << 11
                | small(second / 60 % 60) << 5
                | small(second % 60 / 2),
        }
    }

    /// The time in UTC, as an extra field. Zip's own has no time zone.
    fn field(self, b: &mut Vec<u8>) {
        u16s(b, &[0x5455, Self::FIELD - 4]);
        b.push(1);
        u32s(b, &[self.unix]);
    }
}

/// `data` as uncompressed blocks. An empty file is one empty block.
fn blocks(data: &[u8], last: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + BLOCK_HEAD * (data.len() / BLOCK + 1));
    let mut head = |part: &[u8], last: bool| {
        let len = u16::try_from(part.len()).expect("a block's size");
        out.push(u8::from(last));
        u16s(&mut out, &[len, !len]);
        out.extend_from_slice(part);
    };
    let mut parts = data.chunks(BLOCK).peekable();
    if parts.peek().is_none() {
        head(&[], last);
    }
    while let Some(part) = parts.next() {
        head(part, last && parts.peek().is_none());
    }
    out
}

/// What `size` bytes take up as [`blocks`].
fn packed_size(size: u64) -> u64 {
    size + size.div_ceil(BLOCK as u64).max(1) * BLOCK_HEAD as u64
}

fn is_big(item: &Item) -> bool {
    packed_size(item.size) >= LIMIT_32
}

/// What goes after a file's data.
fn descriptor(item: &Item, crc: u32) -> Vec<u8> {
    let mut b = Vec::with_capacity(24);
    u32s(&mut b, &[0x0807_4b50, crc]);
    let sizes = [packed_size(item.size), item.size];
    if is_big(item) {
        u64s(&mut b, &sizes);
    } else {
        u32s(&mut b, &sizes.map(narrow));
    }
    b
}

/// What goes after the directory, which starts at `start` and is `size` long.
fn end(count: usize, start: u64, size: u64) -> Vec<u8> {
    let mut b = Vec::with_capacity(98);
    if count >= LIMIT_16 || start >= LIMIT_32 || size >= LIMIT_32 {
        u32s(&mut b, &[0x0606_4b50]);
        u64s(&mut b, &[44]);
        u16s(&mut b, &[3 << 8 | version(true), version(true)]);
        u32s(&mut b, &[0, 0]);
        u64s(&mut b, &[count as u64, count as u64, size, start]);
        // Where that is.
        u32s(&mut b, &[0x0706_4b50, 0]);
        u64s(&mut b, &[start + size]);
        u32s(&mut b, &[1]);
    }
    let count = u16::try_from(count).unwrap_or(u16::MAX);
    u32s(&mut b, &[0x0605_4b50]);
    u16s(&mut b, &[0, 0, count, count]);
    u32s(&mut b, &[narrow(size), narrow(start)]);
    u16s(&mut b, &[0]);
    b
}

/// The zip version it takes to read it: 4.5 for ZIP64.
fn version(big: bool) -> u16 {
    if big { 45 } else { 20 }
}

fn name_length(item: &Item) -> u16 {
    u16::try_from(item.path.len()).expect("a path is shorter than 64 KiB")
}

fn narrow(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn u16s(b: &mut Vec<u8>, all: &[u16]) {
    b.extend(all.iter().flat_map(|n| n.to_le_bytes()));
}

fn u32s(b: &mut Vec<u8>, all: &[u32]) {
    b.extend(all.iter().flat_map(|n| n.to_le_bytes()));
}

fn u64s(b: &mut Vec<u8>, all: &[u64]) {
    b.extend(all.iter().flat_map(|n| n.to_le_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{Read, Seek, SeekFrom};

    /// A zip in memory, but for the data of large files, which is only counted.
    #[derive(Default)]
    struct Sparse {
        /// Where each part starts, and what is in it. Zeros up to the next.
        parts: Vec<(u64, Vec<u8>)>,
        length: u64,
        at: u64,
    }

    impl Sparse {
        fn push(&mut self, bytes: Vec<u8>) {
            let length = bytes.len() as u64;
            self.parts.push((self.length, bytes));
            self.length += length;
        }
    }

    impl Read for Sparse {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let next = self.parts.partition_point(|(from, _)| *from <= self.at);
            let until = self.parts.get(next).map_or(self.length, |(from, _)| *from);
            let (from, bytes) = &self.parts[next - 1];
            let into = usize::try_from(self.at - from).unwrap();
            let n = if into < bytes.len() {
                (&bytes[into..]).read(buf)?
            } else {
                let n = usize::try_from(until - self.at).unwrap().min(buf.len());
                buf[..n].fill(0);
                n
            };
            self.at += n as u64;
            Ok(n)
        }
    }

    impl Seek for Sparse {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.at = match to {
                SeekFrom::Start(n) => n,
                SeekFrom::End(n) => self.length.checked_add_signed(n).unwrap(),
                SeekFrom::Current(n) => self.at.checked_add_signed(n).unwrap(),
            };
            Ok(self.at)
        }
    }

    fn item(path: &str, size: u64) -> Item {
        Item {
            index: 0,
            path: path.to_owned(),
            size,
        }
    }

    /// `data` is the files' contents; one that is missing is as large as it says, and empty.
    fn build(zip: &Zip, data: &[Option<&[u8]>]) -> Sparse {
        let mut out = Sparse::default();
        let mut written = Vec::new();
        for (item, data) in zip.items.iter().zip(data) {
            let offset = out.length;
            out.push(zip.head(item));
            let crc = data.map_or(0, crc32fast::hash);
            match data {
                Some(d) => out.push(blocks(d, true)),
                None => out.length += packed_size(item.size),
            }
            out.push(descriptor(item, crc));
            written.push(Written { crc, offset });
        }
        let start = out.length;
        for (item, w) in zip.items.iter().zip(&written) {
            out.push(zip.entry(item, w));
        }
        let end = end(zip.items.len(), start, out.length - start);
        out.push(end);
        out
    }

    #[test]
    fn beyond_four_gigabytes() {
        const GIB: u64 = 1 << 30;
        let items = vec![
            item("small", 5),
            item("big", 5 * GIB),
            // Fits in 32 bits, but not with its blocks' heads.
            item("edge", LIMIT_32 - 10),
            item("after", 5),
        ];
        let zip = Zip::new(items, SystemTime::now());
        let sparse = build(&zip, &[Some(b"first"), None, None, Some(b"after")]);
        assert_eq!(zip.length(), sparse.length);
        let mut read = zip::ZipArchive::new(sparse).unwrap();
        let sizes: Vec<u64> = (0..4)
            .map(|i| read.by_index_raw(i).unwrap().size())
            .collect();
        assert_eq!(sizes, [5, 5 * GIB, LIMIT_32 - 10, 5]);
        for (name, expected) in [("small", "first"), ("after", "after")] {
            let mut text = String::new();
            let mut file = read.by_name(name).unwrap();
            file.read_to_string(&mut text).unwrap();
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn more_files_than_fit_in_16_bits() {
        let items: Vec<Item> = (0..70_000).map(|i| item(&i.to_string(), 1)).collect();
        let zip = Zip::new(items, SystemTime::now());
        let sparse = build(&zip, &vec![Some(&b"x"[..]); 70_000]);
        assert_eq!(zip.length(), sparse.length);
        let mut read = zip::ZipArchive::new(sparse).unwrap();
        assert_eq!(read.len(), 70_000);
        assert_eq!(read.by_index(69_999).unwrap().name().unwrap(), "69999");
    }

    #[test]
    fn data_in_blocks() {
        for size in [0, 1, BLOCK - 1, BLOCK, BLOCK + 1, CHUNK, CHUNK + 1] {
            let data = vec![7; size];
            let mut parts = data.chunks(CHUNK).peekable();
            let mut packed = if data.is_empty() {
                blocks(&[], true)
            } else {
                Vec::new()
            };
            while let Some(part) = parts.next() {
                packed.extend(blocks(part, parts.peek().is_none()));
            }
            assert_eq!(packed.len() as u64, packed_size(size as u64), "{size}");
        }
    }

    #[test]
    fn times() {
        let at = |secs| Time::of(UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let packed = |high: u16, middle: u16, low: u16, bits| high << bits | middle << 5 | low;
        // 2026-12-21 13:05:59 UTC
        let t = at(1_797_858_359);
        assert_eq!(t.dos_date, packed(2026 - 1980, 12, 21, 9));
        assert_eq!(t.dos_time, packed(13, 5, 29, 11));
        // 2028-02-29 00:00:00 UTC
        assert_eq!(at(1_835_395_200).dos_date, packed(48, 2, 29, 9));
    }

    #[test]
    fn a_zip_starts_at_the_files_folder() {
        let file = |index, path: &str| ContentFile {
            index,
            path: path.split('/').map(str::to_owned).collect(),
            length: 1,
            finished: true,
        };
        let named = |files: Vec<ContentFile>| {
            let (name, items) = items("The torrent", files);
            let paths: Vec<String> = items.into_iter().map(|i| i.path).collect();
            format!("{name}: {}", paths.join(" "))
        };
        let nested = vec![file(0, "p/a/x"), file(1, "p/a/b/y")];
        assert_eq!(named(nested), "a: a/x a/b/y");
        let apart = vec![file(0, "p/ab/x"), file(1, "p/a/y")];
        assert_eq!(named(apart), "p: p/ab/x p/a/y");
        assert_eq!(named(vec![file(0, "x")]), "The torrent: x");
        let long = format!("p/{}end", "é/".repeat(40_000));
        let long = vec![file(7, &long), file(8, "p/z")];
        assert_eq!(named(long), "p: 7 end p/z");
    }
}
