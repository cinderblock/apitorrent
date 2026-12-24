//! The body of an article, as any news server sends it: decoding never panics, and gives no more
//! than there is.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(piece) = apitorrent_usenet::yenc::decode(data) {
        assert!(piece.data.len() <= data.len());
    }
});
