//! An `.nzb` file: parsing never panics, no name leads out of a folder, and no article ID can
//! carry a second command to the news server.
#![no_main]
use apitorrent_usenet::nzb::Nzb;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(nzb) = Nzb::parse(data) else { return };
    for file in &nzb.files {
        let _ = (file.bytes(), file.is_recovery_volume());
        if let Some(name) = file.name() {
            assert!(!name.is_empty() && name != "." && name != "..");
            assert!(!name.contains(['/', '\\', '\0']));
        }
        for segment in &file.segments {
            assert!(!segment.id.contains(['\r', '\n', ' ', '<', '>']));
        }
    }
});
