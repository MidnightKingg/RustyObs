//! What RustyObs needs of the system it runs on. Everything unsafe is in this crate.
//!
//! Where systems differ, each has a file of its own that offers the same: that of Windows is here, that of the others in
//! `unix`, or in `linux` if it is for Linux alone.
#![cfg(any(windows, target_os = "linux"))]

#[cfg_attr(unix, path = "unix/aac.rs")]
pub mod aac;
#[cfg_attr(unix, path = "linux/ask.rs")]
pub mod ask;
#[cfg_attr(unix, path = "linux/audio.rs")]
mod audio;
#[cfg_attr(unix, path = "linux/camera.rs")]
pub mod camera;
#[cfg_attr(unix, path = "linux/capture.rs")]
pub mod capture;
#[cfg(unix)]
#[path = "linux/cast.rs"]
mod cast;
#[cfg_attr(unix, path = "unix/clock.rs")]
pub mod clock;
#[cfg_attr(unix, path = "unix/compose.rs")]
pub mod compose;
#[cfg_attr(unix, path = "linux/crash.rs")]
pub mod crash;
#[cfg_attr(unix, path = "linux/desk.rs")]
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
#[cfg_attr(unix, path = "linux/keyboard.rs")]
mod keyboard;
pub mod keys;
mod known;
#[cfg(windows)]
mod media;
#[cfg_attr(unix, path = "unix/net.rs")]
mod net;
#[cfg_attr(unix, path = "linux/page.rs")]
pub mod page;
pub mod player;
mod pool;
#[cfg(unix)]
#[path = "linux/portal.rs"]
mod portal;
#[cfg_attr(unix, path = "linux/power.rs")]
pub mod power;
#[cfg(windows)]
pub mod registry;
#[cfg_attr(unix, path = "linux/secret.rs")]
pub mod secret;
#[cfg_attr(unix, path = "unix/show.rs")]
pub mod show;
mod site;
mod slide;
pub mod sound;
#[cfg(unix)]
#[path = "linux/v4l.rs"]
mod v4l;
#[cfg_attr(unix, path = "unix/video.rs")]
mod video;
pub mod web;
#[cfg_attr(unix, path = "linux/webcam.rs")]
pub mod webcam;
#[cfg(unix)]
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
