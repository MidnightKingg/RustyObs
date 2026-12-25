//! Encoders at work: the stage gives them pictures, and a feed gets what each makes with the sound.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use rusty_win::encode::{Encoder, Out, Settings};
use rusty_win::gpu::Gpu;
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

/// An encoder, for as long as somebody has it. Gone, it still makes everything up to then.
pub struct Reel {
    kit: Kit,
    id: u64,
    settings: Settings,
    feed: Arc<Feed>,
    pub lost: Arc<AtomicU64>,
}

impl Kit {
    /// An encoder that works like this, and what it makes from now on. If there is one already, it is that
    /// one: the same picture is not encoded twice. Takes a moment.
    pub fn reel(&self, settings: &Settings) -> Result<(Arc<Reel>, Receiver<Item>), String> {
        let mut reels = self.stage.reels.lock().unwrap();
        reels.retain(|r| r.strong_count() > 0);
        if let Some(reel) = reels.iter().filter_map(Weak::upgrade).find(|r| r.settings == *settings && !r.feed.failed()) {
            let items = reel.feed.listen();
            // Whoever comes later does not wait for the next one that is due.
            self.stage.outputs.lock().unwrap().iter().filter(|o| o.id == reel.id).for_each(|o| o.encoder.key());
            return Ok((reel, items));
        }
        let (reel, items) = Reel::start(self.clone(), settings.clone())?;
        let reel = Arc::new(reel);
        reels.push(Arc::downgrade(&reel));
        Ok((reel, items))
    }
}

impl Reel {
    fn start(kit: Kit, settings: Settings) -> Result<(Self, Receiver<Item>), String> {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let (id, lost, feed) = (IDS.fetch_add(1, Ordering::Relaxed), Arc::new(AtomicU64::new(0)), Arc::new(Feed::default()));
        let items = feed.listen();
        // The sound first: a file or a stream cannot begin before both are there, and the picture would
        // have to wait for its next key.
        kit.tap.open(&feed);
        let into = feed.clone();
        let encoder = Encoder::start(&kit.gpu, settings.clone(), move |out| match out {
            Out::Format(format) => into.video(format),
            Out::Packet(packet) => into.send(Item::Picture(packet)),
            Out::Failed(why) => into.send(Item::Failed(format!("The picture cannot be encoded: {why}"))),
        });
        let encoder = encoder.map_err(|e| {
            kit.tap.close(&feed);
            format!("The picture cannot be encoded: {}", say(&e))
        })?;
        feed.wait_for_audio();
        let every = i64::from(kit.stage.fps() / settings.fps).max(1);
        kit.stage.outputs.lock().unwrap().push(Output { id, encoder, size: settings.size, every, lost: lost.clone() });
        Ok((Self { kit, id, settings, feed, lost }, items))
    }
}

impl Drop for Reel {
    fn drop(&mut self) {
        let mine = {
            let mut outputs = self.kit.stage.outputs.lock().unwrap();
            outputs.iter().position(|o| o.id == self.id).map(|at| outputs.remove(at))
        };
        // Finishes the pictures it has. Not while the stage waits for the list.
        drop(mine);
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
