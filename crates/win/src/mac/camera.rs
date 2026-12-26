//! The virtual camera. There is none for macOS: Apple only lets members of its paid programme add one to the system.

use std::sync::Arc;
use std::thread::JoinHandle;

pub use umbercast_camera::NAME;
pub use umbercast_camera::fit::fitted;
use umbercast_core::project::Size;

use crate::Result;
use crate::compose::Nv12;
use crate::gpu::Gpu;

/// Nobody can have one.
pub enum Camera {}

pub fn installed() -> bool {
    false
}

pub fn remove() -> Result<()> {
    Ok(())
}

pub fn prepare() -> Option<JoinHandle<std::result::Result<(), String>>> {
    None
}

impl Camera {
    pub fn start(_: &Gpu) -> std::result::Result<(Self, bool), String> {
        Err("Umbercast for the Mac has no virtual camera. Open a projector instead, and share its window in your call.".into())
    }

    pub fn trouble(&self) -> Option<String> {
        match *self {}
    }

    pub fn name(&self) -> &str {
        match *self {}
    }

    pub fn give(&self, _: Arc<Nv12>, _: Size, _: u32) {
        match *self {}
    }
}
