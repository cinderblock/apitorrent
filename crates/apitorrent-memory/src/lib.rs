//! What the process's memory is made of, as far as it can be measured from inside:
//!
//! - [`process`]: what the system says, split into the private part and the part backed by
//!   files (the program's code, its libraries, mapped files).
//! - [`Counting`]: a global allocator that counts the bytes in Rust's live allocations, so
//!   the private part can be split into what Rust holds and what the allocator keeps.
//!
//! Each binary that wants the count installs the allocator:
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOC: apitorrent_memory::Counting = apitorrent_memory::Counting;
//! ```

mod counting;
pub mod heap;
mod process;

pub use counting::{Counting, heap_live};
pub use process::{ProcessMemory, process};
