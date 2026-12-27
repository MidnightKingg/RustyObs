//! The one clock: that of the system which never jumps, from the moment Umbercast first looked at it.

use std::mem::zeroed;
use std::sync::OnceLock;
use std::time::Duration;

use umbercast_core::RATE;
use umbercast_core::naming::{Date, USUAL, file_name};

/// Units of a time: 100 nanoseconds.
pub const SECOND: i64 = 10_000_000;

#[cfg(target_os = "linux")]
const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
/// The one that macOS gives sounds and pictures their times by.
#[cfg(target_os = "macos")]
const CLOCK: libc::clockid_t = libc::CLOCK_UPTIME_RAW;

fn counter() -> i64 {
    let mut time: libc::timespec = unsafe { zeroed() };
    // It cannot fail for this clock.
    _ = unsafe { libc::clock_gettime(CLOCK, &mut time) };
    time.tv_sec * SECOND + time.tv_nsec / 100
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

/// Waits this long. A Mac bundles usual waits to save energy, and wakes a thread up to 10 ms late: pictures would not come evenly.
#[cfg(target_os = "macos")]
pub fn rest(long: Duration) {
    let wish = libc::kevent64_s { ident: 0, filter: libc::EVFILT_TIMER, flags: libc::EV_ADD | libc::EV_ONESHOT, fflags: libc::NOTE_NSECONDS | libc::NOTE_CRITICAL, data: long.as_nanos() as i64, udata: 0, ext: [0; 2] };
    let mut said = wish;
    let count = unsafe {
        let queue = libc::kqueue();
        let count = libc::kevent64(queue, &wish, 1, &mut said, 1, 0, std::ptr::null());
        libc::close(queue);
        count
    };
    if count != 1 || said.flags & libc::EV_ERROR != 0 {
        std::thread::sleep(long);
    }
}

#[cfg(not(target_os = "macos"))]
pub use std::thread::sleep as rest;

pub fn date() -> Date {
    let t = unsafe {
        let (now, mut t) = (libc::time(std::ptr::null_mut()), zeroed::<libc::tm>());
        _ = libc::localtime_r(&now, &mut t);
        t
    };
    let small = |n: i32| n as u16;
    Date { year: small(t.tm_year + 1900), month: small(t.tm_mon + 1), day: small(t.tm_mday), hour: small(t.tm_hour), minute: small(t.tm_min), second: small(t.tm_sec) }
}

/// The date and the time of day, as a file name: `2026-01-31 18-05-09`.
pub fn today() -> String {
    file_name(USUAL, date(), 0, (0, 0))
}

/// How long this program has kept processors busy, and how much memory it has for itself.
pub fn used() -> (Duration, u64) {
    let busy = unsafe {
        let mut usage: libc::rusage = zeroed();
        _ = libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        let long = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
        long(usage.ru_utime) + long(usage.ru_stime)
    };
    (busy, memory())
}

#[cfg(target_os = "linux")]
fn memory() -> u64 {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
    // How many pages there are, are in memory, and are shared with others.
    let pages: Vec<u64> = std::fs::read_to_string("/proc/self/statm").unwrap_or_default().split(' ').filter_map(|n| n.parse().ok()).collect();
    pages.get(1).zip(pages.get(2)).map_or(0, |(here, shared)| here.saturating_sub(*shared) * page)
}

/// As the Activity Monitor counts it.
#[cfg(target_os = "macos")]
fn memory() -> u64 {
    let mut about: libc::rusage_info_v2 = unsafe { zeroed() };
    let asked = unsafe { libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, (&raw mut about).cast()) };
    if asked == 0 { about.ri_phys_footprint } else { 0 }
}

/// A time that the system gives for a sound or a picture, on this clock.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_as_long_as_it_should_be() {
        crate::again(|| {
            let mut late: Vec<i64> = (0..31).map(|_| {
                let due = now() + SECOND * 3 / 100;
                rest(Duration::from_millis(30));
                now() - due
            }).collect();
            late.sort_unstable();
            // Most of them: any can be late on a busy computer.
            assert!(late[0] > -SECOND / 1000 && late[15] < SECOND / 400, "{late:?}");
        });
    }

    #[test]
    fn time_goes_on_and_the_program_uses_some() {
        let before = now();
        assert!(before >= SECOND);
        std::thread::sleep(Duration::from_millis(20));
        assert!((SECOND / 50..SECOND).contains(&(now() - before)));
        assert_eq!((from_counter(start() + 5), moment(48_000), sample(SECOND / 2)), (5, SECOND, 24_000));
        let (date, (busy, memory)) = (date(), used());
        assert!(date.year >= 2026 && (1..13).contains(&date.month) && (1..32).contains(&date.day));
        assert!(!busy.is_zero() && memory > 100_000, "{busy:?} {memory}");
    }
}
