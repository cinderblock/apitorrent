//! An MKV film as MP4: whatever is in the film, that never panics, and the MP4 is as long as was
//! said, or ends with an error.
#![no_main]
use std::convert::Infallible;
use std::future::ready;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use apitorrent_remux::{Plan, Reader, Source};
use bytes::Bytes;
use libfuzzer_sys::fuzz_target;

struct Film(Bytes);

impl Source for Film {
    type Error = Infallible;

    fn length(&self) -> u64 {
        self.0.len() as u64
    }

    fn read(
        &mut self,
        from: u64,
        len: usize,
    ) -> impl Future<Output = Result<Bytes, Infallible>> + Send {
        let from = usize::try_from(from).map_or(self.0.len(), |n| n.min(self.0.len()));
        let to = from.saturating_add(len).min(self.0.len());
        ready(Ok(self.0.slice(from..to)))
    }
}

fn now<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => unreachable!("it is all here"),
    }
}

fuzz_target!(|data: &[u8]| {
    let mut film = Film(Bytes::copy_from_slice(data));
    let Ok(plan) = now(Plan::new(&mut film)) else {
        return;
    };
    let length = plan.length();
    let mut reader = Reader::new(Arc::new(plan), film);
    let mut at = 0;
    // It can say that it is far longer than it is.
    while at < length.min(1 << 20) {
        match now(reader.read(at, 1 << 16)) {
            Ok(bytes) => {
                assert!(!bytes.is_empty(), "it ends early");
                at += bytes.len() as u64;
            }
            Err(_) => return,
        }
    }
});
