//! An encoder at work: the stage gives it pictures, and the feed gets what it makes with the sound.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rusty_win::clock::now;
use rusty_win::gpu::Gpu;
use rusty_win::h264::{Encoder, Out, Settings};
use rusty_win::say;

use crate::feed::{Feed, Item};
use crate::mixer::Tap;
use crate::stage::{Output, Shared, Studio};

/// What it takes to begin a recording or a stream.
#[derive(Clone)]
pub struct Kit {
    gpu: Gpu,
    stage: Arc<Shared>,
    tap: Tap,
}

impl Studio {
    pub fn kit(&self) -> Kit {
        Kit { gpu: self.gpu.clone(), stage: self.shared.clone(), tap: self.mixer.tap() }
    }
}

pub struct Reel {
    kit: Kit,
    id: u64,
    feed: Arc<Feed>,
    pub lost: Arc<AtomicU64>,
}

impl Reel {
    /// Takes a moment: the encoder has to start.
    pub fn start(kit: Kit, settings: Settings, feed: Arc<Feed>) -> Result<Self, String> {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let (id, lost) = (IDS.fetch_add(1, Ordering::Relaxed), Arc::new(AtomicU64::new(0)));
        // The sound first: a file or a stream cannot begin before both are there, and the picture would
        // have to wait for its next key.
        kit.tap.open(&feed);
        let into = feed.clone();
        let encoder = Encoder::start(&kit.gpu, settings, move |out| match out {
            Out::Format(format) => into.video(format),
            Out::Packet(packet) => into.send(Item::Picture(packet)),
            Out::Failed(why) => into.send(Item::Failed(format!("The picture cannot be encoded: {why}"))),
        });
        let encoder = encoder.map_err(|e| {
            kit.tap.close(&feed);
            format!("The picture cannot be encoded: {}", say(&e))
        })?;
        feed.wait_for_audio();
        kit.stage.outputs.lock().unwrap().push(Output { id, encoder, size: settings.size, lost: lost.clone() });
        Ok(Self { kit, id, feed, lost })
    }

    /// Everything up to now is still made, and then the feed ends.
    pub fn stop(self) {
        let mine = {
            let mut outputs = self.kit.stage.outputs.lock().unwrap();
            outputs.iter().position(|o| o.id == self.id).map(|at| outputs.remove(at))
        };
        let end = now();
        // Finishes the pictures it has. Not while the stage waits for the list.
        drop(mine);
        self.kit.tap.wait_for(end);
        self.kit.tap.close(&self.feed);
        self.feed.close();
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Phase {
    #[default]
    Off,
    Starting,
    On,
    /// The connection was lost, and is tried again.
    Again,
    Stopping,
}

/// How a recording or a stream is doing.
#[derive(Clone, Default, Debug)]
pub struct Status {
    pub phase: Phase,
    pub since: Option<Instant>,
    pub bytes: u64,
    /// Pictures that are missing in it.
    pub lost: u64,
    pub trouble: Option<String>,
}

pub type Told = Arc<Mutex<Status>>;

pub fn tell(status: &Told, change: impl FnOnce(&mut Status)) {
    change(&mut status.lock().unwrap());
}
