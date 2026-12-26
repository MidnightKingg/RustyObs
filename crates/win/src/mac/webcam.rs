//! Webcams and capture cards. shortcut: none are found here yet; a source with one says so.

use umbercast_core::project::Mode;

use crate::gpu::{Gpu, Picture};

#[derive(Clone, Debug)]
pub struct Device {
    /// Stays the same when it is plugged in again.
    pub id: String,
    pub name: String,
}

pub fn devices() -> Vec<Device> {
    Vec::new()
}

pub fn called(_: &str) -> Option<String> {
    None
}

pub struct Webcam;

impl Webcam {
    pub fn start(_: &Gpu, _: String, _: Option<Mode>) -> Self {
        Self
    }

    pub fn picture(&self) -> Option<Picture> {
        None
    }

    pub fn trouble(&self) -> Option<String> {
        Some("Umbercast for the Mac shows no webcams yet.".into())
    }

    pub fn modes(&self) -> Vec<Mode> {
        Vec::new()
    }
}
