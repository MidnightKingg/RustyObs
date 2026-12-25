//! Hears the sounds of the project, mixes them, and gives the mix to whoever records or streams.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rusty_core::RATE;
use rusty_core::effects::Chain;
use rusty_core::filter::Filter;
use rusty_core::mix::{Frame, Gain, Line};
use rusty_core::project::{Id, Project, Source};
use rusty_core::transition::{Pace, Program};
use rusty_win::aac::Aac;
use rusty_win::clock::{moment, now, sample};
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
    /// How much of it before and after the transition that runs.
    heard: (f32, f32),
    filters: Vec<Filter>,
    chain: Chain,
    listener: Option<Listener>,
}

#[derive(Default)]
struct Shared {
    sounds: Mutex<Vec<Sound>>,
    /// How far the transition is, if one runs.
    pace: Mutex<Option<Pace>>,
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

    /// Takes over which sounds there are, how loud they are, and which are heard.
    pub fn follow(&self, project: &Project, program: &Program) {
        let mut sounds = self.shared.sounds.lock().unwrap();
        *self.shared.pace.lock().unwrap() = program.passing.as_ref().map(|p| p.pace);
        let mut old = std::mem::take(&mut *sounds);
        for input in project.sounds() {
            let device = match &input.source {
                Source::Desktop { device } => (Kind::Desktop, device.clone().unwrap_or_default()),
                Source::Microphone { device } => (Kind::Microphone, device.clone().unwrap_or_default()),
                _ => continue,
            };
            let volume = if input.muted { 0.0 } else { input.volume };
            let (heard, filters) = (program.heard(input), input.filters.clone());
            if let Some(at) = old.iter().position(|s| s.id == input.id && s.device == device) {
                sounds.push(Sound { volume, heard, filters, ..old.swap_remove(at) });
                continue;
            }
            let line: Arc<Mutex<Line>> = Arc::default();
            let into = line.clone();
            let listener = Listener::start(device.0, device.1.clone(), move |piece, at| into.lock().unwrap().feed(piece, at));
            sounds.push(Sound { id: input.id, device, line, gain: Gain::default(), volume, heard, filters, chain: Chain::default(), listener: Some(listener) });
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
        self.shared.sounds.lock().unwrap().push(Sound { id, device: (Kind::Microphone, String::new()), line: line.clone(), gain: Gain::default(), volume: 1.0, heard: (1.0, 1.0), filters: Vec::new(), chain: Chain::default(), listener: None });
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
        let mut mix = [[0.0; 2]; BLOCK];
        let mut sounds = self.sounds.lock().unwrap();
        // As they came: a filter can go by another sound than its own.
        let raw: Vec<(Id, [Frame; BLOCK])> = sounds.iter().map(|sound| {
            let mut block = [[0.0; 2]; BLOCK];
            sound.line.lock().unwrap().take(at, &mut block);
            (sound.id, block)
        }).collect();
        // Until the end of this piece.
        let along = self.pace.lock().unwrap().map_or(1.0, |p| p.along(moment(at + BLOCK as i64)));
        let mut levels = self.levels.lock().unwrap();
        for (sound, (_, block)) in sounds.iter_mut().zip(&raw) {
            let mut block = *block;
            sound.chain.run(&sound.filters, &mut block, |id| raw.iter().find(|(i, _)| *i == id).map(|(_, b)| &b[..]));
            let heard = sound.heard.0 + (sound.heard.1 - sound.heard.0) * along;
            let peak = sound.gain.add(&block, sound.volume * heard, &mut mix);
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

#[cfg(test)]
mod tests {
    use rusty_core::filter::Kind as Work;
    use rusty_win::clock::SECOND;

    use super::*;

    #[test]
    fn a_sound_fades_along_with_the_scenes_after_its_filters() {
        let mixer = Mixer { shared: Arc::default(), worker: None };
        let lines = [mixer.fake(1), mixer.fake(2)];
        let begun = 10 * SECOND;
        {
            let mut sounds = mixer.shared.sounds.lock().unwrap();
            // The first one goes and the second one comes, which is made half as loud. Of a third there is nothing.
            (sounds[0].heard, sounds[1].heard) = ((1.0, 0.0), (0.0, 1.0));
            sounds[1].filters = vec![Filter { id: 3, name: String::new(), on: true, kind: Work::Gain { db: -6.0206 } }];
            *mixer.shared.pace.lock().unwrap() = Some(Pace { begun, long: SECOND, hand: None });
        }
        let start = sample(begun) - 480;
        for (line, side) in lines.iter().zip([[0.4, 0.0], [0.0, 0.4]]) {
            line.lock().unwrap().feed(&[side; 48_000 + 960], start);
        }
        let ends: Vec<Frame> = (0..102).map(|n| mixer.shared.mix(start + n * 480)[479]).collect();
        let near = |at: usize, left: f32, right: f32| assert!((ends[at][0] - left).abs() < 0.005 && (ends[at][1] - right).abs() < 0.005, "{at}: {:?}", ends[at]);
        near(0, 0.4, 0.0);
        near(50, 0.2, 0.1);
        near(100, 0.0, 0.2);
        assert!(ends[..101].windows(2).all(|w| w[1][0] <= w[0][0] + 1e-4 && w[1][1] >= w[0][1] - 1e-4), "without steps back");
    }
}
