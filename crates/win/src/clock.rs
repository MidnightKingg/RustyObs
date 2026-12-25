//! The one clock: Windows' performance counter, from the moment RustyObs first looked at it.

use std::sync::OnceLock;

use rusty_core::RATE;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetLocalTime;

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

/// The date and the time of day, as a file name: `2026-01-31 18-05-09`.
pub fn today() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// A time that Windows gives for a sound or a picture, on this clock.
pub fn from_counter(time: i64) -> i64 {
    time - start()
}

/// Which sample of sound belongs to a time.
pub fn sample(time: i64) -> i64 {
    (i128::from(time) * i128::from(RATE) / i128::from(SECOND)) as i64
}
