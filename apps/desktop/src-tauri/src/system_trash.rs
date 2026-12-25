//! Files to the system's own trash: the Recycle Bin on Windows, the Trash on macOS. The person
//! using the app knows where that is, and it is theirs to empty.
//!
//! Both systems can delete for good where a trash can't take something. Neither may here:
//! what can't go is refused, before the first file moves where that can be known.

#[cfg(windows)]
pub use windows_bin::RecycleBin as System;

#[cfg(target_os = "macos")]
pub use mac::Trash as System;

#[cfg(windows)]
// The last two are in what `implement` makes.
#[allow(unsafe_code, clippy::inline_always, clippy::ref_as_ptr)]
mod windows_bin {
    use std::collections::HashMap;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use apitorrent_core::trash::SystemTrash;
    use apitorrent_text::{Text, text};
    use windows::Win32::Foundation::{E_ABORT, ERROR_SUCCESS, RPC_E_CHANGED_MODE};
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::UI::Shell::{
        FOF_NO_UI, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation,
        IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };
    use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result as WinResult, implement};

    const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\";

    #[derive(Debug)]
    pub struct RecycleBin;

    impl SystemTrash for RecycleBin {
        fn trash(&self, paths: &[PathBuf]) -> Result<(), Text> {
            recycle(paths).map(|_| ())
        }
    }

    /// Move files and folders to the Recycle Bin; returns where they are in it.
    pub(super) fn recycle(paths: &[PathBuf]) -> Result<Vec<PathBuf>, Text> {
        check_room(paths)?;
        let _com = Com::start()?;
        let log = Arc::new(Mutex::new(Log::default()));
        let done = perform(paths, &log);
        let log = std::mem::take(&mut *lock(&log));
        // What went wrong with one of them says more than that the whole was cut short.
        if let Some(why) = log.refused {
            return Err(why);
        }
        done.map_err(|e| Text::raw(e.message()))?;
        Ok(log.now_at)
    }

    /// COM on this thread, for as long as it lives.
    struct Com(bool);

    impl Com {
        fn start() -> Result<Self, Text> {
            // SAFETY: balanced by `CoUninitialize` when this is dropped, on the same thread.
            let r = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if r == RPC_E_CHANGED_MODE {
                return Ok(Self(false)); // It runs already, in the other mode; that works too.
            }
            r.ok().map_err(|e| Text::raw(e.message()))?;
            Ok(Self(true))
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: `start` initialized it on this thread, which can't have changed:
                // this isn't sent anywhere.
                unsafe { CoUninitialize() };
            }
        }
    }

    fn perform(paths: &[PathBuf], log: &Arc<Mutex<Log>>) -> WinResult<()> {
        // SAFETY: COM runs on this thread, and every pointer outlives the call it is passed to.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOperationFlags(
                FOF_NO_UI | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE,
            )?;
            let sink: IFileOperationProgressSink = Sink(log.clone()).into();
            for path in paths {
                let item: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(plain(path).as_os_str()), None)?;
                op.DeleteItem(&item, &sink)?;
            }
            op.PerformOperations()?;
            if op.GetAnyOperationsAborted()?.as_bool() {
                return Err(E_ABORT.into());
            }
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct Log {
        refused: Option<Text>,
        now_at: Vec<PathBuf>,
    }

    fn lock(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
        log.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hears about each item before and after it goes, and stops one that would be deleted. COM
    /// may call it from any thread.
    #[implement(IFileOperationProgressSink)]
    struct Sink(Arc<Mutex<Log>>);

    impl Sink {
        fn refuse(&self, item: &Ref<IShellItem>, why: Text) {
            lock(&self.0)
                .refused
                .get_or_insert_with(|| match path_of(item) {
                    Some(path) => text!("{path}: {why}", path, why),
                    None => why,
                });
        }
    }

    fn path_of(item: &Ref<IShellItem>) -> Option<PathBuf> {
        // SAFETY: the string is copied, then freed with COM's allocator, as documented.
        unsafe {
            let name = item.as_ref()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = name.to_string().ok().map(PathBuf::from);
            windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _));
            path
        }
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for Sink_Impl {
        fn PreDeleteItem(&self, flags: u32, item: Ref<IShellItem>) -> WinResult<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0.cast_unsigned() == 0 {
                self.refuse(&item, text!("there is no Recycle Bin for it"));
                return Err(E_ABORT.into());
            }
            Ok(())
        }
        fn PostDeleteItem(
            &self,
            _: u32,
            item: Ref<IShellItem>,
            result: HRESULT,
            now: Ref<IShellItem>,
        ) -> WinResult<()> {
            if result.is_err() {
                self.refuse(&item, Text::raw(result.message()));
            } else if let Some(at) = path_of(&now) {
                lock(&self.0).now_at.push(at);
            }
            Ok(())
        }
        fn StartOperations(&self) -> WinResult<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> WinResult<()> {
            Ok(())
        }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> WinResult<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> WinResult<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> WinResult<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> WinResult<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> WinResult<()> {
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> WinResult<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> WinResult<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> WinResult<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> WinResult<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> WinResult<()> {
            Ok(())
        }
    }

    /// Windows deletes for good what doesn't fit in a drive's Recycle Bin, and makes room for
    /// what does by deleting what is oldest in it. So all of it has to fit.
    fn check_room(paths: &[PathBuf]) -> Result<(), Text> {
        let mut drives: HashMap<PathBuf, u64> = HashMap::new();
        for path in paths {
            let path = plain(path);
            let size =
                size_of(&path).map_err(|e| text!("can't read {path}", path = path.display(); e))?;
            let on = volume_path(&path)
                .ok_or_else(|| text!("{path}: its drive can't be found", path = path.display()))?;
            *drives.entry(on).or_default() += size;
        }
        for (drive, size) in drives {
            let shown = drive.display();
            let Some(room) = capacity(&drive) else {
                return Err(text!(
                    "there is no Recycle Bin for files on {drive}",
                    drive = shown
                ));
            };
            if room == 0 {
                return Err(text!(
                    "the Recycle Bin of {drive} is set to delete files at once",
                    drive = shown
                ));
            }
            if size > room {
                return Err(text!(
                    "they are bigger than the Recycle Bin of {drive}, which holds {size} MB",
                    drive = shown,
                    size = room >> 20
                ));
            }
        }
        Ok(())
    }

    /// The bytes in a file or folder, without following links.
    fn size_of(path: &Path) -> std::io::Result<u64> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_dir() {
            return Ok(meta.len());
        }
        std::fs::read_dir(path)?.try_fold(0u64, |n, e| Ok(n.saturating_add(size_of(&e?.path())?)))
    }

    /// How many bytes a drive's Recycle Bin holds: 0 when it is set to delete at once, `None`
    /// when the drive has none (a network share).
    fn capacity(drive: &Path) -> Option<u64> {
        let id = volume_id(drive)?;
        if setting(&id, "NukeOnDelete") == Some(1) {
            return Some(0);
        }
        if let Some(mb) = setting(&id, "MaxCapacity") {
            return Some(u64::from(mb) << 20);
        }
        // Never opened by Explorer. Its default is 5% of the drive, and some more.
        let mut total = 0;
        // SAFETY: the pointers outlive the call.
        unsafe { GetDiskFreeSpaceExW(&HSTRING::from(drive), None, Some(&raw mut total), None) }
            .ok()?;
        Some(total / 20)
    }

    fn setting(volume: &str, name: &str) -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: `value` is as big as `size` says, and all pointers outlive the call.
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(format!("{SETTINGS}{volume}")),
                &HSTRING::from(name),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&raw mut size),
            )
        };
        (r == ERROR_SUCCESS).then_some(value)
    }

    /// The root of the drive a path is on: `C:\`, or the folder it is mounted in.
    fn volume_path(path: &Path) -> Option<PathBuf> {
        // Of the folder: a link would lead to the drive of what it links to.
        let dir = path.parent()?;
        let mut buf = vec![0u16; 32_768];
        // SAFETY: the buffer's length goes with it.
        unsafe { GetVolumePathNameW(&HSTRING::from(dir), &mut buf) }.ok()?;
        Some(PathBuf::from(until_nul(&buf)))
    }

    /// The `{…}` in the name of a drive's volume.
    fn volume_id(drive: &Path) -> Option<String> {
        let mut buf = [0u16; 64];
        // SAFETY: the buffer's length goes with it.
        unsafe { GetVolumeNameForVolumeMountPointW(&HSTRING::from(drive), &mut buf) }.ok()?;
        let name = until_nul(&buf);
        let (from, to) = (name.find('{')?, name.find('}')?);
        name.get(from..=to).map(str::to_owned)
    }

    fn until_nul(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    /// The path as the shell reads it: with `\` only, and no `\\?\`.
    fn plain(path: &Path) -> PathBuf {
        let path: PathBuf = path.components().collect();
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        let text = String::from_utf16_lossy(&wide);
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        text.strip_prefix(r"\\?\").map_or(path, PathBuf::from)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Take out of the bin what a test put in it: the file, and what the bin knows of it.
        fn clean_up(at: &Path) {
            let name = at.file_name().unwrap().to_string_lossy().into_owned();
            assert!(
                name.starts_with("$R") && at.to_string_lossy().contains("$Recycle.Bin"),
                "{}",
                at.display()
            );
            if at.is_dir() {
                std::fs::remove_file(at.join("x").join("b")).unwrap();
                std::fs::remove_dir(at.join("x")).unwrap();
                std::fs::remove_dir(at).unwrap();
            } else {
                std::fs::remove_file(at).unwrap();
            }
            std::fs::remove_file(at.with_file_name(name.replacen("$R", "$I", 1))).unwrap();
        }

        #[test]
        fn files_and_folders_go_to_the_recycle_bin() {
            let t = tempfile::tempdir().unwrap();
            let (file, folder) = (t.path().join("a ü.txt"), t.path().join("folder"));
            std::fs::write(&file, b"a").unwrap();
            std::fs::create_dir_all(folder.join("x")).unwrap();
            std::fs::write(folder.join("x").join("b"), b"b").unwrap();
            let at = recycle(&[file.clone(), folder.clone()]).unwrap();
            assert!(!file.exists() && !folder.exists());
            assert_eq!(at.len(), 2, "{at:?}");
            assert_eq!(std::fs::read(&at[0]).unwrap(), b"a");
            assert_eq!(std::fs::read(at[1].join("x").join("b")).unwrap(), b"b");
            for p in &at {
                clean_up(p);
            }
        }

        #[test]
        fn what_does_not_fit_stays() {
            let t = tempfile::tempdir().unwrap();
            let (small, big) = (t.path().join("small"), t.path().join("big"));
            std::fs::write(&small, b"s").unwrap();
            let room = capacity(&volume_path(&small).unwrap()).unwrap();
            assert!(room > 0);
            // It takes no space, only its length counts.
            let f = std::fs::File::create(&big).unwrap();
            let sparse = std::process::Command::new("fsutil")
                .args(["sparse", "setflag"])
                .arg(&big)
                .output()
                .unwrap();
            assert!(sparse.status.success(), "{sparse:?}");
            f.set_len(room + 1).unwrap();
            drop(f);
            let e = recycle(&[small.clone(), big.clone()]).unwrap_err();
            assert!(e.to_string().contains("bigger than the Recycle Bin"), "{e}");
            assert!(small.exists() && big.exists());
        }

        #[test]
        fn a_file_that_is_missing_or_in_use_is_an_error() {
            use std::os::windows::fs::OpenOptionsExt;
            let t = tempfile::tempdir().unwrap();
            assert!(recycle(&[t.path().join("missing")]).is_err());
            let file = t.path().join("used");
            std::fs::write(&file, b"u").unwrap();
            let pin = std::fs::File::options()
                .read(true)
                .share_mode(3)
                .open(&file)
                .unwrap();
            assert!(recycle(std::slice::from_ref(&file)).is_err());
            assert!(file.exists());
            drop(pin);
        }

        #[test]
        fn paths_as_the_shell_reads_them() {
            assert_eq!(plain(Path::new(r"\\?\C:\a\b")), Path::new(r"C:\a\b"));
            assert_eq!(plain(Path::new(r"\\?\UNC\s\d\b")), Path::new(r"\\s\d\b"));
            assert_eq!(plain(Path::new("C:/a/b")).as_os_str(), r"C:\a\b");
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};

    use apitorrent_core::trash::SystemTrash;
    use apitorrent_text::{Text, text};
    use objc2_foundation::{NSFileManager, NSURL};

    #[derive(Debug)]
    pub struct Trash;

    impl SystemTrash for Trash {
        fn trash(&self, paths: &[PathBuf]) -> Result<(), Text> {
            paths.iter().try_for_each(|p| trash(p).map(|_| ()))
        }
    }

    /// Move a file or folder to the Trash; returns where it is in it. Fails on a drive that
    /// has none.
    pub(super) fn trash(path: &Path) -> Result<Option<PathBuf>, Text> {
        let failed = |why: Text| text!("{path}: {why}", path, why);
        let url = NSURL::from_file_path(path)
            .ok_or_else(|| failed(text!("it isn't a path the system can use")))?;
        let mut now = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut now))
            .map_err(|e| failed(Text::raw(e.localizedDescription())))?;
        Ok(now.and_then(|u| u.to_file_path()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_file_goes_to_the_trash() {
            let t = tempfile::tempdir().unwrap();
            let file = t.path().join("apitorrent test ü.txt");
            std::fs::write(&file, b"a").unwrap();
            let at = trash(&file).unwrap().expect("it is somewhere");
            assert!(!file.exists());
            assert_eq!(std::fs::read(&at).unwrap(), b"a");
            std::fs::remove_file(&at).unwrap();
            assert!(trash(&file).is_err(), "it isn't there any more");
        }
    }
}
