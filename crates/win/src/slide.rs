//! What films and slides have in common, and the pictures of a slide show.

use std::path::Path;
use std::sync::Arc;

use umbercast_core::geometry::{Rect, Turned};
use umbercast_core::project::Size;
use umbercast_core::transition::Way;

use crate::clock::SECOND;
use crate::compose::{Composer, Fill};
use crate::gpu::{Gpu, Picture};
use crate::pool::Pool;
use crate::{Result, draw};

/// What is needed to make pictures. A clone draws with the same.
#[derive(Clone)]
pub struct Tools {
    pub gpu: Gpu,
    pub composer: Arc<Composer>,
}

impl Tools {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self { gpu: gpu.clone(), composer: Arc::new(Composer::new(gpu)?) })
    }
}

/// A picture, and when it is shown. Times count from the beginning of the file, as `clock` does.
pub(crate) struct Shown {
    pub at: i64,
    /// Until the next one; 0 if the file does not say.
    pub long: i64,
    pub picture: Picture,
}

/// One picture of a slide show, and the way to it from the one before.
pub(crate) struct Slide {
    before: Option<Picture>,
    picture: Picture,
    /// How long it stays.
    pub every: i64,
    fade: i64,
    /// Which of its pictures is next.
    pub n: i64,
}

impl Slide {
    /// Pictures a second while one goes over to the next.
    const RATE: i64 = 60;

    /// `size` is that of the slide show: the picture is in the middle of it, as large as it can be.
    pub fn open(tools: &Tools, pool: &mut Pool, file: &Path, size: Size, before: Option<Picture>, every: i64, fade: i64) -> Result<Self> {
        let picture = draw::picture(&tools.gpu, file)?;
        let canvas = pool.canvas(&tools.gpu, size, false)?;
        let rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32).fitting(picture.size.0 as f32, picture.size.1 as f32);
        tools.composer.paint(&canvas, size, std::iter::once((Fill::Picture(&picture, Rect::new(0.0, 0.0, 1.0, 1.0)), Turned { rect, degrees: 0.0 }, 1.0)))?;
        Ok(Self { fade: if before.is_some() { fade } else { 0 }, before, picture: canvas.picture, every, n: 0 })
    }

    /// What it is in the end.
    pub fn whole(&self) -> Picture {
        self.picture.clone()
    }

    pub fn next(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Option<Shown>> {
        let at = (self.n * SECOND / Self::RATE).min(self.fade);
        if self.n > 0 && (self.n - 1) * SECOND / Self::RATE >= self.fade {
            return Ok(None);
        }
        self.n += 1;
        let picture = match &self.before {
            Some(before) if at < self.fade => {
                let canvas = pool.canvas(&tools.gpu, self.picture.size, false)?;
                tools.composer.cross(&Way::Fade, at as f32 / self.fade as f32, before, &self.picture, &canvas)?;
                canvas.picture
            }
            _ => self.picture.clone(),
        };
        Ok(Some(Shown { at, long: if at < self.fade { 0 } else { self.every - at }, picture }))
    }
}
