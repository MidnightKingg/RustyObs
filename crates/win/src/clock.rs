//! The one clock: Windows' performance counter, from the moment Umbercast first looked at it.

use std::sync::OnceLock;
use std::time::Duration;

use umbercast_core::RATE;
use umbercast_core::naming::{Date, USUAL, file_name};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

/// Units of a time: 100 nanoseconds, as Windows' media parts count.
pub const SECOND: i64 = 10_000_000;

fn counter() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 1;
        // It cannot fail since Windows XP.
        _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
        frequency
    });
    let mut count = 0;
    _ = unsafe { QueryPerformanceCounter(&mut count) };
    (i128::from(count) * i128::from(SECOND) / i128::from(frequency)) as i64
}

fn start() -> i64 {
    static START: OnceLock<i64> = OnceLock::new();
    // A second before, so that what was recorded just now is not before the beginning.
    *START.get_or_init(|| counter() - SECOND)
}

pub fn now() -> i64 {
    let start = start();
    counter() - start
}

/// Waits this long.
pub use std::thread::sleep as rest;

pub fn date() -> Date {
    let t = unsafe { GetLocalTime() };
    Date { year: t.wYear, month: t.wMonth, day: t.wDay, hour: t.wHour, minute: t.wMinute, second: t.wSecond }
}

/// The date and the time of day, as a file name: `2026-01-31 18-05-09`.
pub fn today() -> String {
    file_name(USUAL, date(), 0, (0, 0))
}

/// How long this program has kept processors busy, and how much memory it has for itself.
pub fn used() -> (Duration, u64) {
    let (mut begun, mut ended, mut system, mut own) = Default::default();
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let long = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // Both only fail for a process that is not there.
    unsafe {
        let me = GetCurrentProcess();
        _ = GetProcessTimes(me, &mut begun, &mut ended, &mut system, &mut own);
        _ = K32GetProcessMemoryInfo(me, (&raw mut memory).cast(), long);
    }
    let long = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) * 100;
    (Duration::from_nanos(long(system) + long(own)), memory.PrivateUsage as u64)
}

/// A time that Windows gives for a sound or a picture, on this clock.
pub fn from_counter(time: i64) -> i64 {
    time - start()
}

/// When a sample of sound is.
pub fn moment(sample: i64) -> i64 {
    (i128::from(sample) * i128::from(SECOND) / i128::from(RATE)) as i64
}

/// Which sample of sound belongs to a time.
pub fn sample(time: i64) -> i64 {
    (i128::from(time) * i128::from(RATE) / i128::from(SECOND)) as i64
}
