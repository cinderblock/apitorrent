//! Write the MP4 of a film to a file: `cargo run --example remux -- film.mkv film.mp4`.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use apitorrent_remux::{Plan, Reader, Source};
use bytes::Bytes;

struct Film(File, u64);

impl Source for Film {
    type Error = io::Error;

    fn length(&self) -> u64 {
        self.1
    }

    fn read(&mut self, from: u64, len: usize) -> impl Future<Output = io::Result<Bytes>> + Send {
        let mut read = || {
            self.0.seek(SeekFrom::Start(from))?;
            let mut buffer = vec![0; len];
            let n = self.0.read(&mut buffer)?;
            buffer.truncate(n);
            Ok(buffer.into())
        };
        std::future::ready(read())
    }
}

/// A file never keeps anyone waiting.
fn now<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => unreachable!("files are read at once"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(from), Some(to)) = (args.next(), args.next()) else {
        return Err("which film, and where to?".into());
    };
    let file = File::open(from)?;
    let length = file.metadata()?.len();
    let mut film = Film(file, length);
    let plan = Arc::new(now(Plan::new(&mut film))?);
    println!("{} bytes, from {length}", plan.length());
    let mut reader = Reader::new(plan, film);
    let mut out = io::BufWriter::new(File::create(to)?);
    let mut at = 0;
    loop {
        let bytes = now(reader.read(at, 1 << 20))?;
        if bytes.is_empty() {
            break;
        }
        out.write_all(&bytes)?;
        at += bytes.len() as u64;
    }
    out.flush()?;
    assert_eq!(at, reader.length());
    Ok(())
}
