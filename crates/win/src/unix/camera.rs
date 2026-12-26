//! The virtual camera. shortcut: there is none here yet, and turning it on says so.

use std::sync::Arc;

use rusty_core::project::Size;

use crate::Result;
use crate::compose::Nv12;
use crate::gpu::Gpu;

pub const NAME: &str = "RustyObs Virtual Camera";

/// Nobody can have one.
pub enum Camera {}

pub fn installed() -> bool {
    false
}

pub fn remove() -> Result<()> {
    Ok(())
}

pub fn fitted(size: Size) -> Size {
    size
}

impl Camera {
    pub fn start(_: &Gpu) -> std::result::Result<(Self, bool), String> {
        Err("There is no virtual camera on this system yet.".into())
    }

    pub fn give(&self, _: Arc<Nv12>, _: Size, _: u32) {
        match *self {}
    }
}
