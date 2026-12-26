//! Encoders that the system itself has: none here. FFmpeg knows those of the graphics cards.

use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, Sender};

use rusty_core::Codec;

use crate::Result;
use crate::encode::{Job, Out, Settings, Telling};
use crate::gpu::Gpu;

/// There is none, so there can be no value of this.
pub enum Found {}

pub enum Engine {}

pub fn start() -> Result<()> {
    Ok(())
}

pub fn enter() {}

pub fn find(_: Codec) -> Vec<Found> {
    Vec::new()
}

impl Found {
    pub fn name(&self) -> String {
        match *self {}
    }

    pub fn hardware(&self) -> bool {
        match *self {}
    }

    pub fn close(&self) {
        match *self {}
    }
}

impl Engine {
    pub fn open(_: &Gpu, found: &Found, _: &Settings, _: &Sender<Job>) -> Result<Self> {
        match *found {}
    }

    pub fn run<F: FnMut(Out)>(&mut self, _: &Receiver<Job>, _: &AtomicUsize, _: &mut Telling<F>) -> Result<()> {
        match *self {}
    }
}
