//! Hears the sounds of the project, mixes them, and gives the mix to whoever records or streams.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use umbercast_core::effects::Chain;
use umbercast_core::filter::Filter;
use umbercast_core::mix::{Frame, Gain, Line, add, set_sides};
use umbercast_core::project::{Audio, Id, Monitor, Project, Push, Source};
use umbercast_core::transition::{Pace, Program, Way};
use umbercast_core::{AudioFormat, RATE, TRACKS};
use umbercast_win::aac::Aac;
use umbercast_win::clock::{moment, now, sample};
use umbercast_win::sound::{Listener, Player};

use crate::feed::{Feed, Item};
use crate::settings::Track;

/// What is mixed at once: 10 ms.
const BLOCK: usize = 480;
/// How long a sound may take from the device to here. What comes later is not heard.
const LATE: i64 = RATE as i64 * 60 / 1000;

type Block = [Frame; BLOCK];

/// The sounds that are not listened to but made here, by players and pages: whoever makes one and the mixer
/// each ask for its line.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<HashMap<By, Arc<Mutex<Line>>>>>);

/// Who makes a sound: an input, or the film of a stinger.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum By {
    Input(Id),
    Film(PathBuf),
}

impl Lines {
    pub fn line(&self, by: By) -> Arc<Mutex<Line>> {
        self.0.lock().unwrap().entry(by).or_default().clone()
    }
}

struct Sound {
    id: Id,
    source: Source,
    line: Arc<Mutex<Line>>,
    gain: Gain,
    volume: f32,
    /// How much of it before and after the transition that runs.
    heard: (f32, f32),
    filters: Vec<Filter>,
    audio: Audio,
    chain: Chain,
    listener: Option<Listener>,
}

/// What is set for all sounds.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Tuning {
    pub tracks: [Track; TRACKS],
    /// The device on which the user hears what is monitored; empty for the one that Windows uses.
    pub monitor: String,
}

/// A key that is held for a sound, or when it was let go.
#[derive(Clone, Copy)]
enum Key {
    Held,
    Free(i64),
}

#[derive(Default)]
struct Shared {
    lines: Lines,
    sounds: Mutex<Vec<Sound>>,
    tuning: Mutex<Tuning>,
    /// Plays what the user monitors, if that is anything, and on which device it should.
    player: Mutex<Option<(String, Player)>>,
    /// For push-to-talk, and for push-to-mute.
    keys: Mutex<HashMap<(Id, bool), Key>>,
    /// How far the transition is, if one runs.
    pace: Mutex<Option<Pace>>,
    feeds: Mutex<Vec<Arc<Feed>>>,
    /// The loudest of each sound since it was last asked.
    levels: Mutex<HashMap<Id, Frame>>,
    /// From which sample on others hear anything. Until then it is hidden.
    heard_from: AtomicI64,
    /// How much later than now it is mixed, beside `LATE`: some sounds are put earlier.
    more: AtomicI64,
    stop: AtomicBool,
}

pub struct Mixer {
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<()>>,
}

/// How many samples that is.
fn samples(millis: impl Into<i64>) -> i64 {
    millis.into() * i64::from(RATE) / 1000
}

impl Mixer {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let mine = shared.clone();
        Self { shared, worker: Some(thread::spawn(move || mine.run())) }
    }

    pub fn lines(&self) -> Lines {
        self.shared.lines.clone()
    }

    /// Takes over which sounds there are, how loud they are, and which are heard.
    pub fn follow(&self, project: &Project, program: &Program) {
        let mut sounds = self.shared.sounds.lock().unwrap();
        *self.shared.pace.lock().unwrap() = program.passing.as_ref().map(|p| p.pace);
        let mut old = std::mem::take(&mut *sounds);
        for input in project.sounds() {
            let volume = if input.muted { 0.0 } else { input.volume };
            let (heard, filters, audio) = (program.heard(input), input.filters.clone(), input.audio.clone());
            if let Some(at) = old.iter().position(|s| s.id == input.id && s.source == input.source) {
                sounds.push(Sound { volume, heard, filters, audio, ..old.swap_remove(at) });
                continue;
            }
            let listens = input.source.is_sound();
            let line = if listens { Arc::default() } else { self.shared.lines.line(By::Input(input.id)) };
            let into = line.clone();
            let listener = listens.then(|| Listener::start(input.source.clone(), move |piece, at| into.lock().unwrap().feed(piece, at)));
            sounds.push(Sound { id: input.id, source: input.source.clone(), line, gain: Gain::default(), volume, heard, filters, audio, chain: Chain::default(), listener });
        }
        self.shared.lines.0.lock().unwrap().retain(|by, _| match by {
            By::Input(id) => project.input(*id).is_some(),
            By::Film(film) => project.transitions.iter().any(|t| matches!(&t.way, Way::Stinger { file, .. } if file == film)),
        });
        let first = sounds.iter().map(|s| s.audio.offset).min().unwrap_or(0).min(0);
        self.shared.more.store(samples(-first), Ordering::Relaxed);
        let monitored = sounds.iter().any(|s| s.audio.monitor != Monitor::Off);
        drop(sounds);
        self.listen_to(monitored);
    }

    pub fn tune(&self, tuning: Tuning) {
        *self.shared.tuning.lock().unwrap() = tuning;
        let monitored = self.shared.player.lock().unwrap().is_some();
        self.listen_to(monitored);
    }

    /// Opens the device for what is monitored, or closes it.
    fn listen_to(&self, monitored: bool) {
        let device = self.shared.tuning.lock().unwrap().monitor.clone();
        let mut player = self.shared.player.lock().unwrap();
        if !monitored {
            *player = None;
        } else if player.as_ref().is_none_or(|(on, _)| *on != device) {
            *player = Some((device.clone(), Player::start(device)));
        }
    }

    /// A key for a sound is held, or let go. `mute`: it is the one that makes it silent.
    pub fn press(&self, id: Id, mute: bool, held: bool) {
        self.shared.keys.lock().unwrap().insert((id, mute), if held { Key::Held } else { Key::Free(sample(now())) });
    }

    /// Streams and recordings get silence until it is taken back. What the user monitors goes on.
    pub fn hide(&self, hide: bool) {
        // It is mixed a little later: what was said just before it is taken back stays hidden too.
        self.shared.heard_from.store(if hide { i64::MAX } else { sample(now()) }, Ordering::Relaxed);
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

    /// Why nothing that is monitored can be heard, if so.
    pub fn monitor_trouble(&self) -> Option<String> {
        self.shared.player.lock().unwrap().as_ref()?.1.trouble()
    }

    pub fn tap(&self) -> Tap {
        Tap(self.shared.clone())
    }

    /// A sound that a test makes.
    #[cfg(test)]
    pub fn fake(&self, id: Id) -> Arc<Mutex<Line>> {
        let line: Arc<Mutex<Line>> = Arc::default();
        self.shared.sounds.lock().unwrap().push(Sound { id, source: Source::Microphone { device: None }, line: line.clone(), gain: Gain::default(), volume: 1.0, heard: (1.0, 1.0), filters: Vec::new(), audio: Audio::default(), chain: Chain::default(), listener: None });
        line
    }

    #[cfg(test)]
    pub fn change(&self, id: Id, with: impl FnOnce(&mut Audio)) {
        if let Some(sound) = self.shared.sounds.lock().unwrap().iter_mut().find(|s| s.id == id) {
            with(&mut sound.audio);
        }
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

/// The encoder of a track, and the position its first sample had.
struct Encoding {
    aac: Aac,
    from: i64,
    feeds: Vec<Arc<Feed>>,
}

impl Shared {
    fn run(&self) {
        let mut at = sample(now()) - LATE;
        let mut encoders: [Option<Encoding>; TRACKS] = Default::default();
        while !self.stop.load(Ordering::Relaxed) {
            let late = LATE + self.more.load(Ordering::Relaxed);
            let due = sample(now()) - late;
            if at + BLOCK as i64 > due {
                thread::sleep(Duration::from_millis(4));
                continue;
            }
            if due - at > i64::from(RATE) * 2 {
                // The computer slept. What was missed is left out, as the pictures of that time are.
                at = due - BLOCK as i64;
                encoders = Default::default();
            }
            let feeds = self.feeds.lock().unwrap().clone();
            let wanted = (0..TRACKS).filter(|t| feeds.iter().any(|f| f.wants(*t))).fold(0, |all, t| all | 1 << t);
            let (mut mixes, own) = self.mix(at, wanted);
            if at < self.heard_from.load(Ordering::Relaxed) {
                mixes = [[[0.0; 2]; BLOCK]; TRACKS];
            }
            if let (Some((_, player)), Some(own)) = (&*self.player.lock().unwrap(), own) {
                player.play(&own, at + BLOCK as i64 + late);
            }
            for (track, encoding) in encoders.iter_mut().enumerate() {
                self.encode(track, encoding, at, &mixes[track], &feeds);
            }
            at += BLOCK as i64;
        }
    }

    /// What each of the tracks that are `wanted` has from `at` on, and what the user hears, if that is
    /// anything.
    fn mix(&self, at: i64, wanted: u8) -> ([Block; TRACKS], Option<Block>) {
        let (mut mixes, mut own) = ([[[0.0; 2]; BLOCK]; TRACKS], None);
        let mut sounds = self.sounds.lock().unwrap();
        // As they came: a filter can go by another sound than its own.
        let raw: Vec<(Id, Block)> = sounds.iter().map(|sound| {
            let mut block = [[0.0; 2]; BLOCK];
            sound.line.lock().unwrap().take(at - samples(sound.audio.offset), &mut block);
            (sound.id, block)
        }).collect();
        // Until the end of this piece.
        let (pace, time) = (*self.pace.lock().unwrap(), moment(at + BLOCK as i64));
        let playing = self.player.lock().unwrap().as_ref().and_then(|(_, p)| p.device());
        // What is played for the user comes back with all that this device plays.
        let comes_back = |s: &Sound| playing.is_some() && matches!(s.source, Source::Desktop { .. }) && s.listener.as_ref().and_then(Listener::device) == playing;
        let twice = sounds.iter().filter(|s| s.volume * s.heard.1 > 0.0 && comes_back(s)).fold(0, |all, s| all | s.audio.tracks);
        let mut levels = self.levels.lock().unwrap();
        for (sound, (_, block)) in sounds.iter_mut().zip(&raw) {
            let (mut block, audio) = (*block, &sound.audio);
            sound.chain.run(&sound.filters, &mut block, |id| raw.iter().find(|(i, _)| *i == id).map(|(_, b)| &b[..]));
            set_sides(&mut block, audio.balance, audio.mono);
            let heard = pace.map_or(sound.heard.1, |p| p.heard(sound.heard, time));
            let peak = sound.gain.apply(&mut block, if self.is_open(sound.id, audio, at) { sound.volume * heard } else { 0.0 });
            let level = levels.entry(sound.id).or_default();
            *level = [level[0].max(peak[0]), level[1].max(peak[1])];
            let mut tracks = audio.tracks & wanted;
            if audio.monitor != Monitor::Off && playing.is_some() && !comes_back(sound) {
                add(own.get_or_insert([[0.0; 2]; BLOCK]), &block);
                tracks &= !twice;
            }
            if audio.monitor != Monitor::Only {
                (0..TRACKS).filter(|t| tracks >> t & 1 == 1).for_each(|t| add(&mut mixes[t], &block));
            }
        }
        for line in self.lines.0.lock().unwrap().iter().filter_map(|(by, line)| matches!(by, By::Film(_)).then_some(line)) {
            let mut block = [[0.0; 2]; BLOCK];
            line.lock().unwrap().take(at, &mut block);
            (0..TRACKS).filter(|t| wanted >> t & 1 == 1).for_each(|t| add(&mut mixes[t], &block));
        }
        (mixes, own)
    }

    /// Whether a sound is let through at `at`, by the keys that are held for it.
    fn is_open(&self, id: Id, audio: &Audio, at: i64) -> bool {
        let keys = self.keys.lock().unwrap();
        let held = |mute, push: Push| match keys.get(&(id, mute)) {
            Some(Key::Held) => true,
            Some(Key::Free(since)) => at < since + samples(push.delay),
            None => false,
        };
        !(audio.talk.on && !held(false, audio.talk) || audio.hush.on && held(true, audio.hush))
    }

    fn encode(&self, track: usize, encoding: &mut Option<Encoding>, at: i64, mix: &[Frame], feeds: &[Arc<Feed>]) {
        let feeds: Vec<Arc<Feed>> = feeds.iter().filter(|f| f.wants(track)).cloned().collect();
        if feeds.is_empty() {
            *encoding = None;
            return;
        }
        let failed = |e| feeds.iter().for_each(|f| f.send(Item::Failed(format!("The sound cannot be encoded: {}", umbercast_win::say(&e)))));
        let set = self.tuning.lock().unwrap().tracks[track].clone();
        if encoding.is_none() {
            match Aac::new(set.rate * 1000) {
                Ok(aac) => *encoding = Some(Encoding { aac, from: at, feeds: Vec::new() }),
                Err(e) => return failed(e),
            }
        }
        let Some(Encoding { aac, from, feeds: known }) = encoding else { return };
        for feed in feeds.iter().filter(|f| !known.iter().any(|k| Arc::ptr_eq(k, f))) {
            feed.audio(track, AudioFormat { name: set.name.trim().into(), ..aac.format() });
        }
        known.clone_from(&feeds);
        match aac.encode(mix) {
            Ok(packets) => {
                for mut packet in packets {
                    packet.time += *from;
                    feeds.iter().for_each(|f| f.sound(track, &packet));
                }
            }
            Err(e) => {
                failed(e);
                *encoding = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use umbercast_core::filter::Kind as Work;
    use umbercast_win::clock::SECOND;

    use super::*;

    #[test]
    fn the_film_of_a_stinger_is_heard_on_all_tracks() {
        let mixer = Mixer { shared: Arc::default(), worker: None };
        mixer.lines().line(By::Film("a.webm".into())).lock().unwrap().feed(&[[0.25; 2]; 480], 0);
        // That of an input only if the input is mixed.
        mixer.lines().line(By::Input(3)).lock().unwrap().feed(&[[0.5; 2]; 480], 0);
        let (mixes, own) = mixer.shared.mix(0, 0b101);
        assert_eq!([0, 1, 2].map(|t| mixes[t][200]), [[0.25; 2], [0.0; 2], [0.25; 2]]);
        assert!(own.is_none());
    }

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
            *mixer.shared.pace.lock().unwrap() = Some(Pace { begun, long: SECOND, ..Pace::default() });
        }
        let start = sample(begun) - 480;
        for (line, side) in lines.iter().zip([[0.4, 0.0], [0.0, 0.4]]) {
            line.lock().unwrap().feed(&[side; 48_000 + 960], start);
        }
        let ends: Vec<Frame> = (0..102).map(|n| mixer.shared.mix(start + n * 480, 1).0[0][479]).collect();
        let near = |at: usize, left: f32, right: f32| assert!((ends[at][0] - left).abs() < 0.005 && (ends[at][1] - right).abs() < 0.005, "{at}: {:?}", ends[at]);
        near(0, 0.4, 0.0);
        near(50, 0.2, 0.1);
        near(100, 0.0, 0.2);
        assert!(ends[..101].windows(2).all(|w| w[1][0] <= w[0][0] + 1e-4 && w[1][1] >= w[0][1] - 1e-4), "without steps back");
    }

    #[test]
    fn each_sound_goes_where_it_should_and_when() {
        let mixer = Mixer { shared: Arc::default(), worker: None };
        let (voice, music) = (mixer.fake(1), mixer.fake(2));
        mixer.change(1, |a| (a.tracks, a.offset, a.talk) = (0b11, 100, Push { on: true, delay: 50 }));
        mixer.change(2, |a| (a.tracks, a.balance, a.hush) = (0b10, 0.0, Push { on: true, delay: 0 }));
        for (line, long) in [(&voice, 48_000), (&music, 48_000)] {
            line.lock().unwrap().feed(&vec![[0.25; 2]; long], 0);
        }
        // The last sample of 10 ms, in the first three tracks. The third is not wanted.
        let at = |n: i64| {
            let (mixes, own) = mixer.shared.mix(n * 480, 0b11);
            assert!(own.is_none(), "nothing is monitored");
            [0, 1, 2].map(|t: usize| mixes[t][479].map(|v| (v * 100.0).round() as i32))
        };
        assert_eq!(at(0), [[0, 0], [25, 0], [0, 0]], "nobody talks, and the music is on the left");
        mixer.press(1, false, true);
        assert_eq!(at(5), [[0, 0], [25, 0], [0, 0]], "it comes 100 ms later");
        assert_eq!(at(12), [[25, 25], [50, 25], [0, 0]]);
        mixer.press(2, true, true);
        assert_eq!(at(14), [[25, 25], [25, 25], [0, 0]], "the music is silent as long as its key is held");
        // Let go at 200 ms: the voice stays for 50 ms.
        mixer.shared.keys.lock().unwrap().extend([((1, false), Key::Free(20 * 480)), ((2, true), Key::Free(20 * 480))]);
        assert_eq!(at(22), [[25, 25], [50, 25], [0, 0]]);
        assert_eq!(at(26), [[0, 0], [25, 0], [0, 0]]);
        assert_eq!(mixer.levels()[&1], [0.25; 2]);
    }
}
