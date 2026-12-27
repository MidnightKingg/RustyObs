//! What Umbercast needs of the system it runs on. Everything unsafe is in this crate.
//!
//! Where systems differ, each has a file of its own that offers the same: that of Windows is here, that of the others in
//! `unix`, or in `linux` or `mac` if it is for one of them alone.

#[cfg_attr(unix, path = "unix/aac.rs")]
pub mod aac;
#[cfg_attr(target_os = "linux", path = "linux/ask.rs")]
#[cfg_attr(target_os = "macos", path = "mac/ask.rs")]
pub mod ask;
#[cfg_attr(target_os = "linux", path = "linux/audio.rs")]
#[cfg_attr(target_os = "macos", path = "mac/audio.rs")]
mod audio;
#[cfg(unix)]
#[cfg_attr(target_os = "linux", path = "linux/awake.rs")]
#[cfg_attr(target_os = "macos", path = "mac/awake.rs")]
mod awake;
#[cfg_attr(target_os = "linux", path = "linux/camera.rs")]
#[cfg_attr(target_os = "macos", path = "mac/camera.rs")]
pub mod camera;
#[cfg_attr(target_os = "linux", path = "linux/capture.rs")]
#[cfg_attr(target_os = "macos", path = "mac/capture.rs")]
pub mod capture;
#[cfg(target_os = "linux")]
#[path = "linux/cast.rs"]
mod cast;
#[cfg_attr(unix, path = "unix/clock.rs")]
pub mod clock;
#[cfg_attr(unix, path = "unix/compose.rs")]
pub mod compose;
#[cfg_attr(unix, path = "unix/crash.rs")]
pub mod crash;
#[cfg_attr(target_os = "linux", path = "linux/desk.rs")]
#[cfg_attr(target_os = "macos", path = "mac/desk.rs")]
pub mod desk;
#[cfg_attr(unix, path = "unix/draw.rs")]
pub mod draw;
#[cfg_attr(unix, path = "unix/gpu.rs")]
pub mod gpu;
pub mod encode;
#[cfg_attr(unix, path = "unix/engine.rs")]
mod engine;
pub mod ffmpeg;
pub mod filter;
#[cfg(windows)]
pub mod install;
#[cfg_attr(target_os = "linux", path = "linux/keyboard.rs")]
#[cfg_attr(target_os = "macos", path = "mac/keyboard.rs")]
mod keyboard;
pub mod keys;
#[cfg(target_os = "macos")]
#[path = "mac/kit.rs"]
mod kit;
mod known;
#[cfg(windows)]
mod media;
#[cfg_attr(unix, path = "unix/net.rs")]
mod net;
#[cfg(unix)]
#[path = "unix/open.rs"]
mod open;
#[cfg_attr(target_os = "linux", path = "linux/page.rs")]
#[cfg_attr(target_os = "macos", path = "mac/page.rs")]
pub mod page;
pub mod player;
mod pool;
#[cfg(target_os = "linux")]
#[path = "linux/portal.rs"]
mod portal;
#[cfg_attr(unix, path = "unix/power.rs")]
pub mod power;
#[cfg(windows)]
pub mod registry;
#[cfg(unix)]
#[cfg_attr(target_os = "linux", path = "linux/ring.rs")]
#[cfg_attr(target_os = "macos", path = "mac/ring.rs")]
mod ring;
#[cfg_attr(unix, path = "unix/secret.rs")]
pub mod secret;
#[cfg_attr(unix, path = "unix/show.rs")]
pub mod show;
#[cfg(unix)]
#[path = "unix/signs.rs"]
mod signs;
mod site;
mod slide;
pub mod sound;
#[cfg(target_os = "linux")]
#[path = "linux/v4l.rs"]
mod v4l;
#[cfg(windows)]
pub mod tray;
#[cfg_attr(unix, path = "unix/video.rs")]
mod video;
pub mod web;
#[cfg_attr(target_os = "linux", path = "linux/webcam.rs")]
#[cfg_attr(target_os = "macos", path = "mac/webcam.rs")]
pub mod webcam;
#[cfg(target_os = "linux")]
#[path = "linux/webkit.rs"]
mod webkit;

#[cfg(unix)]
#[path = "unix/error.rs"]
mod error;
#[cfg(unix)]
pub(crate) use error::wrong;
#[cfg(unix)]
pub use error::{Error, Result, say};
#[cfg(windows)]
pub use windows::core::{Error, Result};

/// What went wrong, in Windows' own words.
#[cfg(windows)]
pub fn say(e: &Error) -> String {
    let text = e.message();
    let text = text.trim().trim_end_matches('.');
    if text.is_empty() { format!("error 0x{:08X}", e.code().0) } else { text.to_owned() }
}

/// Something that went wrong here, in words of our own.
#[cfg(windows)]
pub(crate) fn wrong(why: impl AsRef<str>) -> Error {
    Error::new(windows::Win32::Foundation::E_FAIL, why.as_ref())
}

/// COM for the thread it is made on.
#[cfg(windows)]
pub(crate) fn com() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx};
    // For as long as the program runs: once the last thread with COM has ended, Windows takes its libraries
    // out of memory, also the one for captures while a thread of its own is still in it.
    static KEPT: std::sync::Once = std::sync::Once::new();
    KEPT.call_once(|| _ = unsafe { CoIncrementMTAUsage() });
    // Already started in another way is as good.
    _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

#[cfg(windows)]
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The text up to the first zero.
#[cfg(windows)]
pub(crate) fn narrow(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())])
}

/// For a test that measures time. The Macs of GitHub are shared and stand still now and then, so it may measure three times.
/// What is wrong with Umbercast is wrong each time.
#[cfg(test)]
fn again(test: fn()) {
    let fails = || {
        let fails = std::panic::catch_unwind(test).is_err();
        if fails {
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
        fails
    };
    if fails() && fails() {
        test();
    }
}
