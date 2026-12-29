//! Files and disks, where the standard library has nothing that is the same on every system:
//! reading and writing at a place in a file, sparse files, and how much space is left.

use apitorrent_text::{Text, text};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// How much may still be written to the disk `dir` is (or will be) on.
pub fn available(dir: &Path) -> Result<u64, Text> {
    let at = existing(dir)?;
    fs4::available_space(&at).map_err(|e| text!("{path}", path = at.display(); e))
}

/// `dir`, or the nearest of its parents that exists (a download folder not made yet is
/// on its parent's filesystem).
pub fn existing(dir: &Path) -> Result<PathBuf, Text> {
    let mut at = Some(dir);
    while let Some(p) = at {
        match std::fs::metadata(p) {
            Ok(_) => return Ok(p.to_path_buf()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => at = p.parent(),
            Err(e) => return Err(text!("{path}", path = p.display(); e)),
        }
    }
    Err(text!(
        "{dir}: no part of the path exists",
        dir = dir.display()
    ))
}

/// Mark a file sparse, so writing far past its end doesn't make NTFS zero-fill the gap
/// first. Pieces arrive in random order, and without this the first write near the end of
/// a large file blocks for as long as it takes to write gigabytes of zeros. Other
/// platforms' filesystems leave holes on their own. Failure (FAT32, exFAT, some network
/// shares) is harmless: writes still work, just slower.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn set_sparse(f: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;

    let mut returned = 0u32;
    // SAFETY: the handle is a valid open file for the duration of the call; with no input
    // buffer FSCTL_SET_SPARSE sets the flag, and there is no output buffer or OVERLAPPED.
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &raw mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        tracing::debug!(error = %io::Error::last_os_error(), "could not make a file sparse");
    }
}

#[cfg(not(windows))]
pub fn set_sparse(_: &File) {}

#[cfg(unix)]
pub fn read_exact_at(f: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.read_exact_at(buf, offset)
}

#[cfg(unix)]
pub fn write_all_at(f: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, offset)
}

#[cfg(windows)]
pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match f.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn write_all_at(f: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match f.seek_write(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
