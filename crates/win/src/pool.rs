//! Canvases for pictures that come one after another.

use std::sync::Arc;

use umbercast_core::project::Size;

use crate::Result;
use crate::gpu::{Canvas, Gpu};

/// Each is used again once nobody has its picture any more.
#[derive(Default)]
pub(crate) struct Pool(Vec<Canvas>);

impl Pool {
    pub fn canvas(&mut self, gpu: &Gpu, size: Size, opaque: bool) -> Result<Canvas> {
        self.0.retain(|c| (c.picture.size, c.picture.opaque) == (size, opaque));
        if let Some(free) = self.0.iter().find(|c| Arc::strong_count(&c.picture.used) == 1) {
            return Ok(free.clone());
        }
        let new = if opaque { gpu.canvas(size)? } else { gpu.sheet(size)? };
        self.0.push(new.clone());
        Ok(new)
    }
}
