//! Hears the sounds of the project, mixes them, and gives the mix to whoever records or streams.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rusty_core::RATE;
use rusty_core::mix::{Frame, Gain, Line};
use rusty_core::project::{Id, Project, Source};
use rusty_win::aac::Aac;
use rusty_win::clock::{now, sample};
use rusty_win::sound::{Kind, Listener};

use crate::feed::{Feed, Item};

/// What is mixed at once: 10 ms.
const BLOCK: usize = 480;
/// How long a sound may take from the device to here. What comes later is not heard.
const LATE: i64 = RATE as i64 * 60 / 1000;
/// Of the sound, for streams and recordings alike.
const BITRATE: u32 = 160_000;

struct Sound {
    id: Id,
    device: (Kind, String),
    line: Arc<Mutex<Line>>,
    gain: Gain,
    volume: f32,
    listener: Option<Listener>,
}

#[derive(Default)]
struct Shared {
    sounds: Mutex<Vec<Sound>>,
    feeds: Mutex<Vec<Arc<Feed>>>,
    /// The loudest of each sound since it was last asked.
    levels: Mutex<HashMap<Id, Frame>>,
    /// Up to where it is mixed.
    at: AtomicI64,
    stop: AtomicBool,
}

pub struct Mixer {
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Mixer {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let mine = shared.clone();
        Self { shared, worker: Some(thread::spawn(move || mine.run())) }
    }

    /// Takes over which sounds there are, and how loud.
    pub fn follow(&self, project: &Project) {
        let mut sounds = self.shared.sounds.lock().unwrap();
        let mut old = std::mem::take(&mut *sounds);
        for input in project.sounds() {
            let device = match &input.source {
                Source::Desktop { device } => (Kind::Desktop, device.clone().unwrap_or_default()),
                Source::Microphone { device } => (Kind::Microphone, device.clone().unwrap_or_default()),
                _ => continue,
            };
            let volume = if input.muted || !project.is_heard(input) { 0.0 } else { input.volume };
            if let Some(at) = old.iter().position(|s| s.id == input.id && s.device == device) {
                sounds.push(Sound { volume, ..old.swap_remove(at) });
                continue;
            }
            let line: Arc<Mutex<Line>> = Arc::default();
            let into = line.clone();
            let listener = Listener::start(device.0, device.1.clone(), move |piece, at| into.lock().unwrap().feed(piece, at));
            sounds.push(Sound { id: input.id, device, line, gain: Gain::default(), volume, listener: Some(listener) });
        }
    }

    /// How loud each sound was since the last time, left and right.
    pub fn levels(&self) -> HashMap<Id, Frame> {
        std::mem::take(&mut self.shared.levels.lock().unwrap())
    }

    /// The sounds that cannot be heard, and why.
    pub fn troubles(&self) -> HashMap<Id, String> {
        let sounds = self.shared.sounds.lock().unwrap();
        sounds.iter().filter_map(|s| Some((s.id, s.listener.as_ref()?.trouble()?))).collect()
    }

    pub fn tap(&self) -> Tap {
        Tap(self.shared.clone())
    }

    /// A sound that a test makes.
    #[cfg(test)]
    pub fn fake(&self, id: Id) -> Arc<Mutex<Line>> {
        let line: Arc<Mutex<Line>> = Arc::default();
        self.shared.sounds.lock().unwrap().push(Sound { id, device: (Kind::Microphone, String::new()), line: line.clone(), gain: Gain::default(), volume: 1.0, listener: None });
        line
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

/// Where a recording or a stream gets its sound.
#[derive(Clone)]
pub struct Tap(Arc<Shared>);

impl Tap {
    pub fn open(&self, feed: &Arc<Feed>) {
        self.0.feeds.lock().unwrap().push(feed.clone());
    }

    pub fn close(&self, feed: &Arc<Feed>) {
        self.0.feeds.lock().unwrap().retain(|f| !Arc::ptr_eq(f, feed));
    }

    /// Waits until everything up to a time of Windows' is mixed and encoded; not for long.
    pub fn wait_for(&self, time: i64) {
        // What the encoder holds back is still to come.
        let wanted = sample(time) + 3 * rusty_win::aac::PACKET;
        for _ in 0..100 {
            if self.0.at.load(Ordering::Acquire) >= wanted {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The encoder, and the position its first sample had.
struct Encoding {
    aac: Aac,
    from: i64,
    feeds: Vec<Arc<Feed>>,
}

impl Shared {
    fn run(&self) {
        let mut at = sample(now()) - LATE;
        let mut encoding: Option<Encoding> = None;
        while !self.stop.load(Ordering::Relaxed) {
            let due = sample(now()) - LATE;
            if at + BLOCK as i64 > due {
                thread::sleep(Duration::from_millis(4));
                continue;
            }
            if due - at > i64::from(RATE) {
                // The computer slept. What was missed is left out, as the pictures of that time are.
                at = due - BLOCK as i64;
                encoding = None;
            }
            let mix = self.mix(at);
            self.encode(&mut encoding, at, &mix);
            at += BLOCK as i64;
            self.at.store(at, Ordering::Release);
        }
    }

    fn mix(&self, at: i64) -> [Frame; BLOCK] {
        let (mut mix, mut block) = ([[0.0; 2]; BLOCK], [[0.0; 2]; BLOCK]);
        let mut sounds = self.sounds.lock().unwrap();
        let mut levels = self.levels.lock().unwrap();
        for sound in sounds.iter_mut() {
            sound.line.lock().unwrap().take(at, &mut block);
            let peak = sound.gain.add(&block, sound.volume, &mut mix);
            let level = levels.entry(sound.id).or_default();
            *level = [level[0].max(peak[0]), level[1].max(peak[1])];
        }
        mix
    }

    fn encode(&self, encoding: &mut Option<Encoding>, at: i64, mix: &[Frame]) {
        let feeds = self.feeds.lock().unwrap().clone();
        if feeds.is_empty() {
            *encoding = None;
            return;
        }
        if encoding.is_none() {
            match Aac::new(BITRATE) {
                Ok(aac) => *encoding = Some(Encoding { aac, from: at, feeds: Vec::new() }),
                Err(e) => return feeds.iter().for_each(|f| f.send(Item::Failed(format!("The sound cannot be encoded: {}", rusty_win::say(&e))))),
            }
        }
        let Some(Encoding { aac, from, feeds: known }) = encoding else { return };
        for feed in feeds.iter().filter(|f| !known.iter().any(|k| Arc::ptr_eq(k, f))) {
            feed.audio(aac.format());
        }
        *known = feeds;
        match aac.encode(mix) {
            Ok(packets) => {
                for mut packet in packets {
                    packet.time += *from;
                    known.iter().for_each(|f| f.send(Item::Sound(packet.clone())));
                }
            }
            Err(e) => {
                known.iter().for_each(|f| f.send(Item::Failed(format!("The sound cannot be encoded: {}", rusty_win::say(&e)))));
                *encoding = None;
            }
        }
    }
}
