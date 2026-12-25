//! Startup check for an already-running desktop instance.
//!
//! `tauri-plugin-single-instance` forwards arguments to an existing copy and immediately exits
//! silently — even when the existing copy is unresponsive, trapped on another desktop (such as a
//! sandboxed/hidden desktop), or fails to bring a visible window to the front. On Windows we run
//! [`preflight`] before building the Tauri app: we try to hand off and confirm a visible window
//! actually appears on the current desktop, and if not, show a small native prompt asking the user
//! whether to close the other copy and start here, retry, or cancel.

#[cfg(any(windows, test))]
use apitorrent_text::text;

/// Must match `identifier` in `tauri.conf.json` (checked by a unit test below).
#[cfg(any(windows, test))]
pub(crate) const APP_IDENTIFIER: &str = "io.github.cinderblock.apitorrent";

/// Outcome of the pre-Tauri single-instance check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupAction {
    /// Proceed with starting this instance normally.
    Launch,
    /// Another instance handled the launch (or the user cancelled); exit cleanly.
    Exit,
}

/// Why an existing instance couldn't be foregrounded cleanly.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Conflict {
    /// The existing instance's event window wasn't found on this desktop (running on another
    /// desktop, mid-crash, or holding a stale mutex).
    Unreachable { pids: Vec<u32> },
    /// Found the event window on this desktop, but no visible window appeared after asking it to
    /// show itself (or it timed out).
    NotVisible { pid: u32, responded: bool },
}

/// User choice from the mini prompt window.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptChoice {
    Replace,
    Retry,
    Cancel,
}

/// Text shown in the native prompt window.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptCopy {
    pub title: String,
    pub heading: String,
    pub body: String,
    pub replace_label: String,
    pub replace_note: String,
    pub retry_label: String,
    pub retry_note: String,
}

#[cfg(any(windows, test))]
impl Conflict {
    pub(crate) fn pids(&self) -> Vec<u32> {
        match self {
            Self::Unreachable { pids } => pids.clone(),
            Self::NotVisible { pid, .. } => vec![*pid],
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn format_pids(pids: &[u32]) -> Option<String> {
    match pids {
        [] => None,
        [one] => Some(format!("PID {one}")),
        many => {
            let joined = many
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("PIDs {joined}"))
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn prompt_copy(conflict: &Conflict) -> PromptCopy {
    let body = match conflict {
        Conflict::Unreachable { pids } => match format_pids(pids) {
            Some(who) => text!("Another copy of apitorrent ({processes}) is running in the background or on another \
                 desktop and couldn't be brought to the front.", processes = who).shown(),
            None => text!("Another copy of apitorrent is already running, but its window couldn't be \
                     reached on this desktop.").shown(),
        },
        Conflict::NotVisible {
            pid,
            responded: true,
        } => text!("apitorrent (PID {pid}) received the request to open, but didn't show a visible \
             window on this desktop.", pid).shown(),
        Conflict::NotVisible {
            pid,
            responded: false,
        } => text!("apitorrent (PID {pid}) is already running, but didn't respond within 3 seconds.", pid).shown(),
    };

    let replace_note = match format_pids(&conflict.pids()) {
        Some(who) => text!(
            "Stops {processes} and opens a fresh apitorrent window.",
            processes = who
        )
        .shown(),
        None => text!("Closes the other copy and opens a fresh apitorrent window.").shown(),
    };

    PromptCopy {
        title: "apitorrent".to_owned(),
        heading: text!("apitorrent is already running, but its window isn't visible").shown(),
        body,
        replace_label: text!("Close the other copy and start here").shown(),
        replace_note,
        retry_label: text!("Try bringing it forward again").shown(),
        retry_note: text!("Ask the running copy to show its window on this desktop.").shown(),
    }
}

/// Build the NUL-separated `cwd\0arg0\0arg1...` payload that `tauri-plugin-single-instance`
/// expects on Windows (`WMCOPYDATA_SINGLE_INSTANCE_DATA_NUL`).
#[cfg(any(windows, test))]
pub(crate) fn encode_forward_payload<S: AsRef<str>>(cwd: &str, args: &[S]) -> String {
    let mut data = cwd.to_owned();
    for arg in args {
        data.push('\0');
        data.push_str(arg.as_ref());
    }
    data
}

/// Run the startup single-instance check before Tauri initializes.
pub(crate) fn preflight() -> StartupAction {
    #[cfg(windows)]
    {
        win::preflight_windows()
    }
    #[cfg(not(windows))]
    {
        StartupAction::Launch
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    use apitorrent_text::text;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenMutexW, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        TerminateProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Controls::{
        TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_WARNING_ICON,
        TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_USE_COMMAND_LINKS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, FindWindowW, GWL_EXSTYLE, GetWindowLongW,
        GetWindowRect, GetWindowThreadProcessId, IDCANCEL, IDNO, IDYES, IsIconic, IsWindowVisible,
        MB_ICONWARNING, MB_YESNOCANCEL, MessageBoxW, SMTO_NORMAL, SW_RESTORE, SendMessageTimeoutW,
        SetForegroundWindow, ShowWindow, WM_COPYDATA, WS_EX_TOOLWINDOW,
    };

    use super::{
        APP_IDENTIFIER, Conflict, PromptChoice, StartupAction, encode_forward_payload, prompt_copy,
    };

    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WMCOPYDATA_SINGLE_INSTANCE_DATA_NUL: usize = 1543;
    const FIND_WINDOW_WAIT: Duration = Duration::from_millis(400);
    const FORWARD_TIMEOUT_MS: u32 = 3_000;
    const VISIBLE_WAIT: Duration = Duration::from_millis(800);
    const EXIT_WAIT: Duration = Duration::from_secs(3);

    const BTN_REPLACE: i32 = 1001;
    const BTN_RETRY: i32 = 1002;

    fn encode_wide(s: impl AsRef<OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn mutex_name() -> Vec<u16> {
        encode_wide(format!("{APP_IDENTIFIER}-sim"))
    }

    fn event_class_name() -> Vec<u16> {
        encode_wide(format!("{APP_IDENTIFIER}-sic"))
    }

    fn event_window_name() -> Vec<u16> {
        encode_wide(format!("{APP_IDENTIFIER}-siw"))
    }

    /// Returns `true` if another process currently owns the single-instance mutex.
    fn mutex_exists() -> bool {
        let name = mutex_name();
        // SAFETY: `name` is NUL-terminated UTF-16; handle is closed immediately if non-null.
        unsafe {
            let h = OpenMutexW(SYNCHRONIZE, 0, name.as_ptr());
            if h.is_null() {
                false
            } else {
                CloseHandle(h);
                true
            }
        }
    }

    /// Locate the existing instance's single-instance event target window on the current desktop.
    fn find_event_window(timeout: Duration) -> Option<(HWND, u32)> {
        let class = event_class_name();
        let title = event_window_name();
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: both strings are NUL-terminated UTF-16.
            let hwnd = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
            if !hwnd.is_null() {
                let mut pid = 0u32;
                // SAFETY: `hwnd` was just returned by `FindWindowW`; `pid` is a valid out pointer.
                unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
                if pid != 0 {
                    return Some((hwnd, pid));
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Forward our working directory and CLI arguments to the existing instance and let it take
    /// foreground focus.
    fn forward_to_existing(hwnd: HWND, pid: u32) -> bool {
        // SAFETY: `pid` is the target process ID; `AllowSetForegroundWindow` is safe to call.
        unsafe { AllowSetForegroundWindow(pid) };

        let cwd = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let args: Vec<String> = std::env::args_os()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let payload = encode_forward_payload(&cwd, &args);
        let bytes = payload.as_bytes();
        let Ok(len) = u32::try_from(bytes.len()) else {
            return false;
        };
        let cds = COPYDATASTRUCT {
            dwData: WMCOPYDATA_SINGLE_INSTANCE_DATA_NUL,
            cbData: len,
            lpData: bytes.as_ptr().cast_mut().cast(),
        };

        // SAFETY: `cds` and `bytes` remain live for the duration of `SendMessageTimeoutW`.
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_COPYDATA,
                0,
                (&raw const cds) as LPARAM,
                SMTO_NORMAL,
                FORWARD_TIMEOUT_MS,
                std::ptr::null_mut(),
            )
        };
        sent != 0
    }

    struct EnumState {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_visible_for_pid(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` points to a stack-allocated `EnumState` for the duration of `EnumWindows`.
        let state = unsafe { &mut *(lparam as *mut EnumState) };
        let mut wpid = 0u32;
        // SAFETY: `hwnd` is a valid top-level window handle passed by `EnumWindows`.
        unsafe { GetWindowThreadProcessId(hwnd, &raw mut wpid) };
        if wpid != state.pid {
            return 1;
        }
        // SAFETY: querying visibility, style, and rect on an enumerated HWND.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            if (ex_style & WS_EX_TOOLWINDOW.cast_signed()) != 0 {
                return 1;
            }
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &raw mut rect) == 0
                || rect.right <= rect.left
                || rect.bottom <= rect.top
            {
                return 1;
            }
        }
        state.found = hwnd;
        0
    }

    /// Find a visible, non-tool top-level window belonging to `pid` on the current desktop.
    fn find_visible_window(pid: u32) -> Option<HWND> {
        let mut state = EnumState {
            pid,
            found: std::ptr::null_mut(),
        };
        // SAFETY: `state` stays alive on the stack while `EnumWindows` executes synchronously.
        unsafe { EnumWindows(Some(enum_visible_for_pid), (&raw mut state) as LPARAM) };
        (!state.found.is_null()).then_some(state.found)
    }

    fn wait_for_visible_window(pid: u32, timeout: Duration) -> Option<HWND> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(hwnd) = find_visible_window(pid) {
                return Some(hwnd);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn bring_window_to_front(hwnd: HWND) {
        // SAFETY: `hwnd` was just found as a visible top-level window.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }

    /// Find PIDs of other running processes with the same executable name as this process.
    fn find_other_instance_pids() -> Vec<u32> {
        let self_pid = unsafe { GetCurrentProcessId() };
        let Some(exe_name) = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        else {
            return Vec::new();
        };

        // SAFETY: snapshot handle is checked for invalid/null and closed before returning.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Vec::new();
        }

        let mut pids = Vec::new();
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).expect("fits in u32");

        // SAFETY: `entry.dwSize` is initialized and `snap` is a valid process snapshot.
        unsafe {
            if Process32FirstW(snap, &raw mut entry) != 0 {
                loop {
                    if entry.th32ProcessID != self_pid && entry.th32ProcessID != 0 {
                        let end = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
                        if name == exe_name {
                            pids.push(entry.th32ProcessID);
                        }
                    }
                    if Process32NextW(snap, &raw mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    /// Stop `pids` and wait up to [`EXIT_WAIT`] for the single-instance mutex to be released.
    fn terminate_and_wait(pids: &[u32]) -> bool {
        let targets = if pids.is_empty() {
            find_other_instance_pids()
        } else {
            pids.to_vec()
        };

        for &pid in &targets {
            // SAFETY: opens the target process handle, terminates it, waits briefly, and closes.
            unsafe {
                let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
                if !h.is_null() {
                    let _ = TerminateProcess(h, 0);
                    let _ = WaitForSingleObject(h, 1_500);
                    CloseHandle(h);
                }
            }
        }

        let deadline = Instant::now() + EXIT_WAIT;
        loop {
            if !mutex_exists() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    type TaskDialogIndirectFn =
        unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut i32) -> i32;

    fn show_task_dialog(conflict: &Conflict) -> Option<PromptChoice> {
        let dll = encode_wide("comctl32.dll");
        // SAFETY: dynamically look up `TaskDialogIndirect` so binaries without a ComCtl32 v6
        // manifest (such as test harnesses) still load and cleanly fall back to `MessageBoxW`.
        let proc = unsafe {
            let module = LoadLibraryW(dll.as_ptr());
            if module.is_null() {
                return None;
            }
            GetProcAddress(module, c"TaskDialogIndirect".as_ptr().cast())
        }?;
        // SAFETY: `TaskDialogIndirect` has the exact signature of `TaskDialogIndirectFn`.
        let task_dialog_indirect: TaskDialogIndirectFn = unsafe { std::mem::transmute(proc) };

        let copy = prompt_copy(conflict);
        let title = encode_wide(&copy.title);
        let heading = encode_wide(&copy.heading);
        let body = encode_wide(&copy.body);
        let replace_text = encode_wide(format!("{}\n{}", copy.replace_label, copy.replace_note));
        let retry_text = encode_wide(format!("{}\n{}", copy.retry_label, copy.retry_note));

        let buttons = [
            TASKDIALOG_BUTTON {
                nButtonID: BTN_REPLACE,
                pszButtonText: replace_text.as_ptr(),
            },
            TASKDIALOG_BUTTON {
                nButtonID: BTN_RETRY,
                pszButtonText: retry_text.as_ptr(),
            },
        ];

        let cfg = TASKDIALOGCONFIG {
            cbSize: u32::try_from(std::mem::size_of::<TASKDIALOGCONFIG>()).expect("fits in u32"),
            dwFlags: TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION,
            dwCommonButtons: TDCBF_CANCEL_BUTTON,
            pszWindowTitle: title.as_ptr(),
            Anonymous1: TASKDIALOGCONFIG_0 {
                pszMainIcon: TD_WARNING_ICON,
            },
            pszMainInstruction: heading.as_ptr(),
            pszContent: body.as_ptr(),
            cButtons: u32::try_from(buttons.len()).expect("fits in u32"),
            pButtons: buttons.as_ptr(),
            nDefaultButton: BTN_REPLACE,
            ..TASKDIALOGCONFIG::default()
        };

        let mut clicked = 0i32;
        // SAFETY: all pointers inside `cfg` live until `task_dialog_indirect` returns.
        let hr = unsafe {
            task_dialog_indirect(
                &raw const cfg,
                &raw mut clicked,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if hr != 0 {
            return None;
        }
        Some(match clicked {
            BTN_REPLACE => PromptChoice::Replace,
            BTN_RETRY => PromptChoice::Retry,
            _ => PromptChoice::Cancel,
        })
    }

    fn show_message_box(conflict: &Conflict) -> PromptChoice {
        let copy = prompt_copy(conflict);
        let title = encode_wide(&copy.title);
        let text = encode_wide(format!(
            "{}\n\n{}\n\n{}",
            copy.heading,
            copy.body,
            text!(
                "Yes: {replace}\nNo: {retry}\nCancel: Do nothing",
                replace = copy.replace_label,
                retry = copy.retry_label
            )
            .shown()
        ));
        // SAFETY: both strings are NUL-terminated UTF-16.
        let res = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNOCANCEL | MB_ICONWARNING,
            )
        };
        match res {
            IDYES => PromptChoice::Replace,
            IDNO => PromptChoice::Retry,
            IDCANCEL => PromptChoice::Cancel,
            _ => PromptChoice::Cancel,
        }
    }

    fn prompt_user(conflict: &Conflict) -> PromptChoice {
        show_task_dialog(conflict).unwrap_or_else(|| show_message_box(conflict))
    }

    pub(super) fn preflight_windows() -> StartupAction {
        loop {
            if !mutex_exists() {
                return StartupAction::Launch;
            }

            let conflict = if let Some((hwnd, pid)) = find_event_window(FIND_WINDOW_WAIT) {
                let responded = forward_to_existing(hwnd, pid);
                if responded && let Some(vis) = wait_for_visible_window(pid, VISIBLE_WAIT) {
                    bring_window_to_front(vis);
                    return StartupAction::Exit;
                }
                Conflict::NotVisible { pid, responded }
            } else {
                if !mutex_exists() {
                    return StartupAction::Launch;
                }
                Conflict::Unreachable {
                    pids: find_other_instance_pids(),
                }
            };

            match prompt_user(&conflict) {
                PromptChoice::Replace => {
                    if terminate_and_wait(&conflict.pids()) {
                        return StartupAction::Launch;
                    }
                }
                PromptChoice::Retry => {}
                PromptChoice::Cancel => return StartupAction::Exit,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_matches_tauri_conf() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("valid tauri.conf.json");
        assert_eq!(conf["identifier"].as_str(), Some(APP_IDENTIFIER));
    }

    #[test]
    fn forward_payload_separates_cwd_and_args_with_nul() {
        assert_eq!(
            encode_forward_payload(r"C:\Users\me", &["apitorrent-desktop.exe", "magnet:?xt=1"]),
            "C:\\Users\\me\0apitorrent-desktop.exe\0magnet:?xt=1"
        );
    }

    #[test]
    fn prompt_copy_describes_unreachable_single_and_multiple_pids() {
        let single = prompt_copy(&Conflict::Unreachable { pids: vec![42552] });
        assert!(single.body.contains("PID 42552"));
        assert!(single.body.contains("another desktop"));
        assert!(single.replace_note.contains("PID 42552"));

        let many = prompt_copy(&Conflict::Unreachable {
            pids: vec![100, 200],
        });
        assert!(many.body.contains("PIDs 100, 200"));
        assert!(many.replace_note.contains("PIDs 100, 200"));

        let none = prompt_copy(&Conflict::Unreachable { pids: vec![] });
        assert!(none.body.contains("couldn't be reached"));
    }

    #[test]
    fn prompt_copy_distinguishes_responded_vs_timed_out_not_visible() {
        let ok = prompt_copy(&Conflict::NotVisible {
            pid: 9001,
            responded: true,
        });
        assert!(ok.body.contains("PID 9001"));
        assert!(ok.body.contains("didn't show a visible window"));

        let hung = prompt_copy(&Conflict::NotVisible {
            pid: 9001,
            responded: false,
        });
        assert!(hung.body.contains("PID 9001"));
        assert!(hung.body.contains("didn't respond"));
    }
}
