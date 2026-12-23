//! The torrents' finished files as a read-only folder, for programs that read files rather
//! than ask a server: media servers, backups, a file manager.
//!
//! In the folder is one for each space, and in that one for each torrent. An archive that is
//! here and can be read is a folder with its files, which are unpacked as they are read;
//! nothing is written anywhere.
//!
//! [`View`] says what is in the folder, on any system. Linux shows it, through FUSE, for as
//! long as the setting is on (`Keeper`).

#[cfg(target_os = "linux")]
mod fuse;
#[cfg(target_os = "linux")]
mod keeper;
mod view;

#[cfg(target_os = "linux")]
pub use fuse::{MountError, Mounted, mount};
#[cfg(target_os = "linux")]
pub use keeper::Keeper;
pub use view::{Entry, Place, View};
