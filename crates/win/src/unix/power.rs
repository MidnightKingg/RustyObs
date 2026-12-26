//! When the computer goes to sleep, and when the user's session ends.

use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub use crate::awake::Awake;

/// Where a signal is written to.
static BELL: AtomicI32 = AtomicI32::new(-1);

/// Calls `finish` when the system wants the program to end, as when it shuts down. It ends as soon as that returns.
pub fn at_the_end(_: isize, finish: impl Fn() + Send + 'static) {
    extern "C" fn ring(_: libc::c_int) {
        // Next to nothing else is allowed here.
        unsafe { libc::write(BELL.load(Ordering::Relaxed), [1u8].as_ptr().cast(), 1) };
    }
    let Ok((mut heard, bell)) = UnixStream::pair() else { return };
    BELL.store(bell.into_raw_fd(), Ordering::Relaxed);
    let ring: extern "C" fn(libc::c_int) = ring;
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe { libc::signal(signal, ring as libc::sighandler_t) };
    }
    thread::spawn(move || {
        if std::io::Read::read_exact(&mut heard, &mut [0]).is_ok() {
            finish();
            std::process::exit(0);
        }
    });
}

/// Waits until it is `done`, or that takes `long`.
pub fn go_on(long: Duration, done: impl Fn() -> bool) {
    let until = Instant::now() + long;
    while !done() && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
}
