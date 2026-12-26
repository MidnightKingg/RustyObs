//! What Umbercast needs of Windows. Everything unsafe is in this crate.
#![cfg(windows)]

pub mod aac;
pub mod ask;
pub mod camera;
pub mod capture;
pub mod clock;
pub mod compose;
pub mod crash;
pub mod desk;
pub mod draw;
pub mod gpu;
pub mod encode;
pub mod ffmpeg;
pub mod filter;
pub mod install;
pub mod keys;
mod media;
pub mod page;
pub mod player;
pub mod power;
pub mod registry;
pub mod secret;
pub mod show;
pub mod sound;
mod video;
pub mod web;
pub mod webcam;

pub use windows::core::{Error, Result};

/// What went wrong, in Windows' own words.
pub fn say(e: &Error) -> String {
    let text = e.message();
    let text = text.trim().trim_end_matches('.');
    if text.is_empty() { format!("error 0x{:08X}", e.code().0) } else { text.to_owned() }
}

/// COM for the thread it is made on.
pub(crate) fn com() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx};
    // For as long as the program runs: once the last thread with COM has ended, Windows takes its libraries
    // out of memory, also the one for captures while a thread of its own is still in it.
    static KEPT: std::sync::Once = std::sync::Once::new();
    KEPT.call_once(|| _ = unsafe { CoIncrementMTAUsage() });
    // Already started in another way is as good.
    _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The text up to the first zero.
pub(crate) fn narrow(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())])
}
