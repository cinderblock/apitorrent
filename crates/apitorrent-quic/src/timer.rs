//! Timers that are good enough for sending at a rate.
//!
//! Windows lets a program wait in steps of 15.6 ms unless it asks for shorter ones. The library
//! never sends more than what 2 ms have earned at once, so with such steps most of the time goes
//! by without anything being sent. The other systems wait a millisecond when told to.

/// While one of these is around, waits are a millisecond long at best.
#[derive(Debug)]
pub struct Precise(());

impl Precise {
    pub fn new() -> Self {
        #[cfg(windows)]
        period::begin();
        Self(())
    }
}

impl Drop for Precise {
    fn drop(&mut self) {
        #[cfg(windows)]
        period::end();
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod period {
    use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};

    /// The system counts how often it was asked for, and it is for this program only.
    pub fn begin() {
        // SAFETY: it takes a number, and any is allowed.
        unsafe { timeBeginPeriod(1) };
    }

    pub fn end() {
        // SAFETY: as above, and each comes after its `begin`.
        unsafe { timeEndPeriod(1) };
    }
}
