//! Keeps the computer awake.

use std::sync::mpsc::{Sender, channel};
use std::thread;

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
    to.call_method(Some("org.freedesktop.ScreenSaver"), "/org/freedesktop/ScreenSaver", Some("org.freedesktop.ScreenSaver"), "Inhibit", &("Umbercast", why))?;
    Ok(to)
}

/// The computer stays on: <https://systemd.io/INHIBITOR_LOCKS>
fn asleep(why: &str) -> zbus::Result<OwnedFd> {
    let to = Connection::system()?;
    to.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), "Inhibit", &("sleep:idle", "Umbercast", why, "block"))?.body().deserialize()
}
