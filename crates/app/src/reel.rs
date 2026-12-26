//! Encoders at work: the stage gives them pictures, and a feed gets what each makes with the sound.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use umbercast_core::Quality;
use umbercast_win::encode::{Encoder, Out, Settings};
use umbercast_win::gpu::Gpu;
use umbercast_win::power::Awake;
use umbercast_win::say;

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

/// Which of those that have an encoder cannot carry all of its rate, and the rate that it was told last.
#[derive(Default)]
struct Rates(HashMap<u64, u32>, Option<u32>);

/// An encoder, for as long as somebody has it. Gone, it still makes everything up to then.
pub struct Reel {
    kit: Kit,
    id: u64,
    settings: Settings,
    pub feed: Arc<Feed>,
    pub lost: Arc<AtomicU64>,
    follows: bool,
    rates: Mutex<Rates>,
    /// Nobody touches the mouse for hours in a long stream.
    _awake: Awake,
}

impl Kit {
    /// An encoder that works like this, and what it makes from now on, with the sound of these tracks. If
    /// there is one already, it is that one: the same picture is not encoded twice. Takes a moment.
    pub fn reel(&self, settings: &Settings, tracks: u8) -> Result<(Arc<Reel>, Receiver<Item>), String> {
        let mut reels = self.stage.reels.lock().unwrap();
        reels.retain(|r| r.strong_count() > 0);
        if let Some(reel) = reels.iter().filter_map(Weak::upgrade).find(|r| r.settings == *settings && !r.feed.failed()) {
            let items = reel.feed.listen(tracks);
            // Whoever comes later does not wait for the next one that is due. But there may be new tracks.
            reel.feed.wait_for_audio(tracks);
            reel.key();
            return Ok((reel, items));
        }
        let (reel, items) = Reel::start(self.clone(), settings.clone(), tracks)?;
        let reel = Arc::new(reel);
        reels.push(Arc::downgrade(&reel));
        Ok((reel, items))
    }
}

impl Reel {
    fn start(kit: Kit, settings: Settings, tracks: u8) -> Result<(Self, Receiver<Item>), String> {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let (id, lost, feed) = (IDS.fetch_add(1, Ordering::Relaxed), Arc::new(AtomicU64::new(0)), Arc::new(Feed::default()));
        let items = feed.listen(tracks);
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
        feed.wait_for_audio(tracks);
        let follows = encoder.follows;
        let every = i64::from(kit.stage.fps() / settings.fps).max(1);
        kit.stage.outputs.lock().unwrap().push(Output { id, encoder, size: settings.size, every, lost: lost.clone() });
        Ok((Self { kit, id, settings, feed, lost, follows, rates: Mutex::default(), _awake: Awake::new("Umbercast streams or records") }, items))
    }

    /// The next picture is one that needs no other, if the encoder can do that.
    pub fn key(&self) {
        self.encoder(Encoder::key);
    }

    fn encoder(&self, what: impl Fn(&Encoder)) {
        self.kit.stage.outputs.lock().unwrap().iter().filter(|o| o.id == self.id).for_each(|o| what(&o.encoder));
    }

    /// The rate that it should have, if it has a steady one that can be changed.
    pub fn full(&self) -> Option<u32> {
        if let (Quality::Steady(rate), true) = (self.settings.quality, self.follows) { Some(rate) } else { None }
    }

    /// `who` has it, and can carry no more than that; or all again. It makes less only if all who have it want less: a slow
    /// platform takes nothing from another one, nor from a recording. Returns what it makes, if that is less than all.
    pub fn carry(self: &Arc<Self>, who: u64, rate: Option<u32>) -> Option<u32> {
        let mut rates = self.rates.lock().unwrap();
        match rate {
            Some(rate) => _ = rates.0.insert(who, rate),
            None => _ = rates.0.remove(&who),
        }
        let less = rates.0.values().max().copied().filter(|_| rates.0.len() >= Arc::strong_count(self));
        if rates.1 != less && let Some(rate) = less.or(self.full()) {
            self.encoder(|encoder| encoder.rate(rate));
        }
        rates.1 = less;
        less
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
    /// Since when it pauses. What it was paused before is not in the time since `since`.
    pub paused: Option<Instant>,
    pub bytes: u64,
    /// Pictures that are missing in it.
    pub lost: u64,
    /// Pictures that a platform got.
    pub sent: u64,
    /// By how much the connection was behind at most, since somebody looked last.
    pub behind: Duration,
    /// The bits a second that it is encoded with now, if they are fewer than usual because the connection is too slow.
    pub less: Option<u32>,
    pub trouble: Option<String>,
}

impl Status {
    pub fn long(&self) -> Duration {
        self.since.map_or(Duration::ZERO, |since| self.paused.unwrap_or_else(Instant::now).saturating_duration_since(since))
    }
}

pub type Told = Arc<Mutex<Status>>;

pub fn tell(status: &Told, change: impl FnOnce(&mut Status)) {
    change(&mut status.lock().unwrap());
}
