// No console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Counts Rust's live allocations, for the status bar's memory breakdown.
#[global_allocator]
static ALLOC: apitorrent_memory::Counting = apitorrent_memory::Counting;

fn main() {
    apitorrent_memory::limit_pools();
    apitorrent_memory::keep_trimmed();
    apitorrent_desktop_lib::run();
}
