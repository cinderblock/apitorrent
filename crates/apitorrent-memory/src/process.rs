//! The process's memory as the system reports it. One backend per system, behind
//! [`process`]: Linux reads `/proc/self/status`, Windows asks `GetProcessMemoryInfo`, and
//! elsewhere only the total is known.

/// Physical memory the process uses, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemory {
    /// Resident set on Linux and macOS, working set on Windows.
    pub resident: u64,
    /// The part only this process uses: its heaps, stacks and other anonymous memory.
    /// `None` where the system doesn't split it.
    pub private: Option<u64>,
}

impl ProcessMemory {
    /// The part backed by files or shared with other processes: the program's code, its
    /// libraries and mapped files.
    pub fn shared(&self) -> Option<u64> {
        self.private.map(|p| self.resident.saturating_sub(p))
    }
}

/// The process's memory now, or `None` when the system doesn't say.
pub fn process() -> Option<ProcessMemory> {
    imp::process()
}

#[cfg(target_os = "linux")]
mod imp {
    use super::ProcessMemory;

    pub fn process() -> Option<ProcessMemory> {
        // The kernel's running counters: unlike smaps, reading them walks no page tables.
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        parse_status(&status)
    }

    /// `RssAnon` is private; `RssFile` and `RssShmem` are backed by files or shared.
    pub(super) fn parse_status(status: &str) -> Option<ProcessMemory> {
        let field = |name: &str| {
            status.lines().find_map(|l| {
                let rest = l.strip_prefix(name)?.strip_prefix(':')?;
                let kib: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
                Some(kib * 1024)
            })
        };
        Some(ProcessMemory {
            resident: field("VmRSS")?,
            private: field("RssAnon"),
        })
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code)]

    use super::ProcessMemory;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub fn process() -> Option<ProcessMemory> {
        // SAFETY: a plain C struct of integers, for which all zeroes is valid.
        let mut c: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { std::mem::zeroed() };
        let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX2>()).ok()?;
        c.cb = size;
        // SAFETY: the pseudo-handle of this process, and a buffer of the size we pass, which
        // the call fills in. `_EX2` starts with the plain counters, so it may be passed as
        // them.
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(),
                size,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(ProcessMemory {
            resident: c.WorkingSetSize as u64,
            // `PrivateWorkingSetSize` came with Windows 10 1809; before that it is left 0.
            private: (c.PrivateWorkingSetSize != 0).then_some(c.PrivateWorkingSetSize as u64),
        })
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::ProcessMemory;

    pub fn process() -> Option<ProcessMemory> {
        let m = memory_stats::memory_stats()?;
        Some(ProcessMemory {
            resident: u64::try_from(m.physical_mem).ok()?,
            private: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_has_memory() {
        let m = process().expect("the system reports this process's memory");
        assert!(m.resident > 0);
        #[cfg(any(target_os = "linux", windows))]
        {
            let private = m.private.expect("split on Linux and Windows");
            assert!(private > 0 && private <= m.resident, "{m:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn status_is_parsed() {
        let status = "Name:\tapitorrentd\nVmRSS:\t  1000 kB\nRssAnon:\t   600 kB\nRssFile:\t   390 kB\nRssShmem:\t    10 kB\n";
        let m = imp::parse_status(status).unwrap();
        assert_eq!(m.resident, 1000 * 1024);
        assert_eq!(m.private, Some(600 * 1024));
        assert_eq!(m.shared(), Some(400 * 1024));
    }
}
