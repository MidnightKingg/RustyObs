//! When the computer goes to sleep, and when the user's session ends.

use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::zvariant::OwnedFd;

/// Keeps the computer and its displays awake, for as long as somebody has it.
pub struct Awake {
    _ends: Sender<()>,
}

impl Awake {
    /// The desktop shows `why` to those who ask what keeps it awake.
    pub fn new(why: &str) -> Self {
        let (ends, ended) = channel::<()>();
        let why = why.to_owned();
        // The answers may take a moment, which nobody has to wait for.
        thread::spawn(move || {
            // Both hold until their connections end.
            let _asked = (dark(&why), asleep(&why));
            _ = ended.recv();
        });
        Self { _ends: ends }
    }
}

/// The displays stay on: <https://specifications.freedesktop.org/idle-inhibit-spec>
fn dark(why: &str) -> zbus::Result<Connection> {
    let to = Connection::session()?;
    to.call_method(Some("org.freedesktop.ScreenSaver"), "/org/freedesktop/ScreenSaver", Some("org.freedesktop.ScreenSaver"), "Inhibit", &("RustyObs", why))?;
    Ok(to)
}

/// The computer stays on: <https://systemd.io/INHIBITOR_LOCKS>
fn asleep(why: &str) -> zbus::Result<OwnedFd> {
    let to = Connection::system()?;
    to.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), "Inhibit", &("sleep:idle", "RustyObs", why, "block"))?.body().deserialize()
}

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
