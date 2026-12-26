//! Plays files one after another, or as a slide show: the pictures at the times the stage asks for, the sound
//! into a line of the mixer, both on the one clock. A thread of its own reads ahead.
//!
//! Its own time, `T` below, runs on over all rounds and files, so that there is no gap between them.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use umbercast_core::RATE;
use umbercast_core::mix::{Frame, Line};
use umbercast_core::project::{Size, Source};

use crate::clock::{SECOND, moment, now, sample};
use crate::{Result, draw};
use crate::gpu::Picture;
use crate::pool::Pool;
pub use crate::slide::Tools;
use crate::slide::{Shown, Slide};
use crate::video::{Film, Voice, explain, not_known};

/// What is played, and how.
#[derive(Clone, PartialEq, Debug)]
pub struct List {
    pub files: Vec<PathBuf>,
    pub looped: bool,
    pub shuffled: bool,
    /// From the beginning each time it is seen again.
    pub restart: bool,
    /// At the end, nothing is shown instead of the last picture.
    pub vanish: bool,
    /// In percent.
    pub speed: u32,
    /// As a slide show: how long each is shown, and how long the way to the next one is.
    pub slides: Option<(i64, i64)>,
}

impl List {
    pub fn of(source: &Source) -> Option<Self> {
        let time = |millis: u32| i64::from(millis) * SECOND / 1000;
        Some(match source {
            Source::Media(m) => Self { files: m.files.clone(), looped: m.looped, shuffled: false, restart: m.restart, vanish: m.vanish, speed: m.speed, slides: None },
            Source::Slides(s) => Self { files: s.files.clone(), looped: s.looped, shuffled: s.shuffled, restart: s.restart, vanish: false, speed: 100, slides: Some((time(s.every), time(s.fade))) },
            _ => return None,
        })
    }

    /// With the pictures of folders instead of the folders.
    fn all(&self) -> Vec<PathBuf> {
        let mut all = Vec::new();
        for file in &self.files {
            if self.slides.is_none() || !file.is_dir() {
                all.push(file.clone());
                continue;
            }
            let is_picture = |f: &PathBuf| f.extension().is_some_and(|e| ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"].iter().any(|p| e.eq_ignore_ascii_case(p)));
            let mut there: Vec<PathBuf> = std::fs::read_dir(file).into_iter().flatten().flatten().map(|e| e.path()).filter(is_picture).collect();
            there.sort();
            all.append(&mut there);
        }
        if self.shuffled {
            let mut random = now() as u64 | 1;
            for n in (1..all.len()).rev() {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                all.swap(n, random as usize % (n + 1));
            }
        }
        all
    }
}

/// Large enough for the widest and the highest of some pictures, but not larger than a screen.
fn largest(files: &[PathBuf]) -> Size {
    let all = files.iter().filter_map(|f| draw::picture_size(f).ok()).fold((0, 0), |all, one| (all.0.max(one.0), all.1.max(one.1)));
    let scale = (3840.0 / f64::from(all.0.max(1))).min(2160.0 / f64::from(all.1.max(1))).min(1.0);
    ((f64::from(all.0) * scale).round().max(1.0) as u32, (f64::from(all.1) * scale).round().max(1.0) as u32)
}

/// How large the pictures of a source that plays files will be, if it can be told.
pub fn size(source: &Source) -> Option<Size> {
    let list = List::of(source)?;
    if list.slides.is_some() { Some(largest(&list.all())).filter(|s| *s != (1, 1)) } else { list.files.iter().find_map(|f| crate::video::size(f).ok()?) }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Order {
    Play,
    Pause,
    Restart,
    Stop,
    /// To this time of the file that is played.
    Seek(i64),
    Next,
    Previous,
    /// Waits at the beginning until it is restarted: nobody sees it.
    Rewind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    /// Waits at its beginning.
    #[default]
    Ready,
    Playing,
    Paused,
    /// Shows nothing.
    Stopped,
    Ended,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    /// The time in the file, and how long that is: 0 if that is not known.
    pub at: i64,
    pub long: i64,
    /// Which one of how many.
    pub file: usize,
    pub of: usize,
}

/// A file, from when to when it is played.
struct Round {
    /// At this `T` it is at the time `from` of the file.
    begins: i64,
    from: i64,
    file: usize,
    long: i64,
}

struct State {
    orders: Vec<Order>,
    gone: bool,
    phase: Phase,
    /// `T` if it stands still; otherwise it began at `since`.
    held: Option<i64>,
    since: i64,
    /// What is shown from which `T` on.
    queue: VecDeque<(i64, Option<Picture>)>,
    showing: Option<Picture>,
    /// The one that is played, and those that come after it as far as they are read.
    rounds: VecDeque<Round>,
    /// The end of all.
    ends: Option<i64>,
    of: usize,
    trouble: Option<String>,
    /// Whether anybody sees it, and whether viewers do.
    seen: (bool, bool),
    /// There is sound in one of the files that were played.
    sounds: bool,
}

impl State {
    fn at(&self, now: i64) -> i64 {
        self.held.unwrap_or(now - self.since)
    }

    fn advance(&mut self, now: i64) {
        let t = self.at(now);
        while let Some((_, picture)) = self.queue.pop_front_if(|(at, _)| *at <= t) {
            self.showing = picture;
        }
        while self.rounds.get(1).is_some_and(|next| next.begins <= t) {
            self.rounds.pop_front();
        }
        if let Some(end) = self.ends.take_if(|end| *end <= t) {
            (self.phase, self.held) = (Phase::Ended, Some(end));
        }
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    list: List,
    line: Arc<Mutex<Line>>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Stands still, with the sound cut off where it is.
    fn hold(&self, state: &mut State, now: i64) {
        if state.held.is_none() {
            state.held = Some(state.at(now));
            self.line.lock().unwrap().cut(sample(now));
        }
    }
}

/// Plays until it is dropped.
pub struct Player(Arc<Shared>);

impl Player {
    /// The sound goes into `line`.
    pub fn start(tools: &Tools, list: List, line: Arc<Mutex<Line>>) -> Self {
        let phase = if list.restart { Phase::Ready } else { Phase::Playing };
        let state = State { orders: Vec::new(), gone: false, phase, held: Some(0), since: 0, queue: VecDeque::new(), showing: None, rounds: VecDeque::new(), ends: None, of: 0, trouble: None, seen: (false, false), sounds: false };
        let shared = Arc::new(Shared { state: state.into(), wake: Condvar::new(), list, line });
        let (tools, mine) = (tools.clone(), shared.clone());
        thread::spawn(move || Worker { tools, shared: mine, pool: Pool::default(), files: Vec::new(), size: (0, 0), reel: None, before: None, next: 0, failed: 0, ring: Ring::default(), fed: 0 }.run());
        Self(shared)
    }

    pub fn order(&self, order: Order) {
        let mut state = self.0.state();
        // While somebody drags along the time, only the latest counts.
        if let (Some(Order::Seek(before)), Order::Seek(to)) = (state.orders.last_mut(), order) {
            *before = to;
        } else {
            state.orders.push(order);
        }
        self.0.wake.notify_one();
    }

    /// What is to be seen at this time.
    pub fn picture(&self, time: i64) -> Option<Picture> {
        let mut state = self.0.state();
        state.advance(time);
        state.showing.clone()
    }

    pub fn status(&self) -> Status {
        let state = self.0.state();
        let base = Status { phase: state.phase, of: state.of, ..Status::default() };
        let Some(round) = state.rounds.front().filter(|_| state.phase != Phase::Stopped) else { return base };
        let at = round.from + (state.at(now()) - round.begins).max(0) * i64::from(self.0.list.speed) / 100;
        Status { at: if round.long > 0 { at.min(round.long) } else { at }, long: round.long, file: round.file, ..base }
    }

    pub fn trouble(&self) -> Option<String> {
        self.0.state().trouble.clone()
    }

    /// Whether there is anything to hear of it, as far as that is known.
    pub fn sounds(&self) -> bool {
        self.0.state().sounds
    }

    /// Tells whether anybody sees it now, and whether viewers do.
    pub fn seen(&self, shown: bool, on_air: bool) {
        let was = std::mem::replace(&mut self.0.state().seen, (shown, on_air));
        if !self.0.list.restart || was == (shown, on_air) {
            return;
        }
        if shown && !was.0 || on_air && !was.1 {
            self.order(Order::Restart);
        } else if !shown {
            self.order(Order::Rewind);
        }
    }

    /// Ends it, and what it had said: another one uses its line.
    pub fn hush(&self) {
        let mut state = self.0.state();
        state.gone = true;
        self.0.line.lock().unwrap().cut(sample(now()));
        self.0.wake.notify_one();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Not waited for: the stage may be the last to have it.
        self.0.state().gone = true;
        self.0.wake.notify_one();
    }
}

/// How far pictures are read ahead, and how far sound is given to the mixer ahead.
const AHEAD: i64 = SECOND / 4;
const FEED: i64 = RATE as i64 / 5;
/// How much memory pictures that wait may take.
const ROOM: u64 = 96 << 20;
/// Further behind than this, it does not try to catch up: the computer slept, or the file is too much for it.
const LOST: i64 = SECOND;
/// Sound that is longer than the pictures by less than this is cut off: its last piece is seldom full.
const MORE: i64 = SECOND / 2;
/// The least a file takes.
const LEAST: i64 = SECOND / 50;
/// How long it waits for time to pass.
const NAP: Duration = Duration::from_millis(15);
/// How long until a file that was not there is looked for again.
const AGAIN: Duration = Duration::from_secs(1);

/// Sound that was read. It stays for a while: after a pause it is needed again.
#[derive(Default)]
struct Ring {
    /// Each with the sample of `T` at which it begins. Between them it is silent.
    pieces: VecDeque<(i64, Vec<Frame>)>,
    end: i64,
}

impl Ring {
    /// Up to exactly here.
    fn finish(&mut self, at: i64) {
        while let Some((start, piece)) = self.pieces.back_mut() {
            piece.truncate((at - *start).max(0) as usize);
            if !piece.is_empty() {
                break;
            }
            self.pieces.pop_back();
        }
        self.end = at;
    }

    fn put(&mut self, mut piece: Vec<Frame>, at: i64) {
        let off = at - self.end;
        // Times in files are rounded: a small step is none.
        if off.abs() > i64::from(RATE) / 100 {
            piece.drain(..(-off).clamp(0, piece.len() as i64) as usize);
            self.end += off.max(0);
        }
        let start = self.end;
        self.end += piece.len() as i64;
        self.pieces.push_back((start, piece));
    }

    /// Gives what is between two samples to `line`, on which `T` began at `zero`.
    fn feed(&self, line: &Mutex<Line>, zero: i64, from: i64, to: i64) {
        let (mut line, mut given) = (line.lock().unwrap(), from);
        for (start, piece) in &self.pieces {
            let place = |at: i64| (at - start).clamp(0, piece.len() as i64);
            let (a, b) = (place(from), place(to));
            if a < b {
                if start + a > given {
                    line.cut(zero + start + a);
                }
                line.feed(&piece[a as usize..b as usize], zero + start + a);
                given = start + b;
            }
        }
    }

    fn forget(&mut self, before: i64) {
        while self.pieces.pop_front_if(|(start, piece)| *start + piece.len() as i64 <= before).is_some() {}
    }
}

/// A file that is read.
struct Reel {
    file: usize,
    film: Option<Film>,
    voice: Option<Voice>,
    /// At this `T` it is at the time `from` of the file.
    begins: i64,
    from: i64,
    /// A picture before `from`: shown if there is none exactly there.
    first: Option<Picture>,
    /// There is a picture. The `T` of the last one, and how long that is shown.
    came: bool,
    last: i64,
    gap: i64,
    /// Where the pictures end, once that is known, and whether there is no more sound.
    over: Option<i64>,
    silent: bool,
}

struct Worker {
    tools: Tools,
    shared: Arc<Shared>,
    pool: Pool,
    files: Vec<PathBuf>,
    /// Of a slide show.
    size: Size,
    reel: Option<Reel>,
    /// The slide before.
    before: Option<Picture>,
    /// The file that comes after the one that is read.
    next: usize,
    /// How many files could not be opened, one after another.
    failed: usize,
    ring: Ring,
    /// Up to here the line has it.
    fed: i64,
}

impl Worker {
    fn run(mut self) {
        let shared = self.shared.clone();
        self.fill();
        loop {
            let orders = std::mem::take(&mut shared.state().orders);
            for order in orders {
                self.obey(order);
            }
            let wait = self.work();
            let state = shared.state();
            if state.gone {
                return;
            }
            if state.orders.is_empty() && wait > Duration::ZERO {
                drop(shared.wake.wait_timeout(state, wait));
            }
        }
    }

    /// Finds out which files there are.
    fn fill(&mut self) {
        self.files = self.shared.list.all();
        if self.shared.list.slides.is_some() {
            self.size = largest(&self.files);
        }
        self.shared.state().of = self.files.len();
    }

    fn obey(&mut self, order: Order) {
        let shared = self.shared.clone();
        let mut state = shared.state();
        let now = now();
        state.advance(now);
        let phase = state.phase;
        let idle = matches!(phase, Phase::Stopped | Phase::Ended);
        let file = state.rounds.front().map_or(0, |r| r.file);
        let count = self.files.len().max(1);
        match order {
            Order::Play if phase == Phase::Paused => state.phase = Phase::Playing,
            Order::Pause if phase == Phase::Playing => {
                state.phase = Phase::Paused;
                shared.hold(&mut state, now);
            }
            // It is at its beginning, and has the first picture.
            Order::Restart | Order::Play if phase == Phase::Ready => state.phase = Phase::Playing,
            Order::Restart => self.begin(state, Phase::Playing, 0, 0),
            Order::Play if idle => self.begin(state, Phase::Playing, 0, 0),
            Order::Rewind if phase != Phase::Ready => self.begin(state, Phase::Ready, 0, 0),
            Order::Stop => {
                shared.hold(&mut state, now);
                (state.phase, state.showing, state.ends) = (Phase::Stopped, None, None);
                state.queue.clear();
                state.rounds.clear();
                self.reel = None;
            }
            Order::Seek(to) if !idle => self.begin(state, if phase == Phase::Ready { Phase::Paused } else { phase }, file, to.max(0)),
            Order::Next | Order::Previous => {
                let to = if order == Order::Next { file + 1 } else { file + count - 1 };
                self.begin(state, if phase == Phase::Paused { phase } else { Phase::Playing }, to % count, 0);
            }
            _ => {}
        }
    }

    /// Goes on from `t`. What was not heard yet of what comes then is given to the line again.
    fn go(&mut self, state: &mut State, now: i64, t: i64) {
        (state.held, state.since) = (None, now - t);
        self.shared.line.lock().unwrap().cut(sample(now));
        self.fed = sample(t);
    }

    /// Goes to a place in a file. What was shown stays until its first picture is there.
    fn begin(&mut self, mut state: MutexGuard<State>, phase: Phase, file: usize, from: i64) {
        self.shared.hold(&mut state, now());
        (state.phase, state.held, state.ends) = (phase, Some(0), None);
        state.queue.clear();
        state.rounds.clear();
        drop(state);
        if (file, from) == (0, 0) && (self.shared.list.slides.is_some() || self.failed > 0) {
            self.before = None;
            self.fill();
        }
        (self.ring, self.failed) = (Ring::default(), 0);
        self.open(file, 0, from);
    }

    /// Reads this file from its time `from` on, for what comes at `begins`.
    fn open(&mut self, file: usize, begins: i64, from: i64) {
        self.next = file + 1;
        let old = self.reel.take().filter(|old| old.file == file);
        let Some(path) = self.files.get(file).cloned() else {
            self.failed = self.files.len().max(1);
            let what = if self.shared.list.slides.is_some() { "image" } else { "file" };
            self.shared.state().trouble = Some(format!("No {what} is chosen yet."));
            return;
        };
        // The same once more is not opened again: that is faster, and leaves no gap.
        let to = if old.is_some() || from > 0 { Some(from) } else { None };
        match old.map_or_else(|| self.load(file, &path), Ok).and_then(|reel| if let Some(to) = to { again(reel, to) } else { Ok(reel) }) {
            Ok(reel) => {
                let long = reel.film.as_ref().map_or(0, Film::long).max(reel.voice.as_ref().map_or(0, Voice::long));
                self.ring.finish(sample(begins));
                self.reel = Some(Reel { begins, from, first: None, came: false, last: begins, gap: SECOND / 30, over: None, silent: reel.voice.is_none(), ..reel });
                let silent = self.reel.as_ref().is_some_and(|r| r.silent);
                let mut state = self.shared.state();
                (state.trouble, state.sounds) = (None, state.sounds || !silent);
                state.rounds.push_back(Round { begins, from, file, long });
            }
            Err(e) => {
                self.failed += 1;
                self.shared.state().trouble = Some(explain(&path, &e));
            }
        }
    }

    fn load(&mut self, file: usize, path: &Path) -> Result<Reel> {
        let list = &self.shared.list;
        let (film, voice) = if let Some((every, fade)) = list.slides {
            let slide = Slide::open(&self.tools, &mut self.pool, path, self.size, self.before.take(), every, fade)?;
            self.before = Some(slide.whole());
            (Some(Film::Slide(slide)), None)
        } else {
            let film = Film::open(&self.tools, &mut self.pool, path)?;
            // Pictures whose sound cannot be read are still shown.
            let voice = Voice::open(path, list.speed).or_else(|e| if film.is_some() { Ok(None) } else { Err(e) })?;
            if film.is_none() && voice.is_none() {
                return Err(not_known());
            }
            (film, voice)
        };
        Ok(Reel { file, film, voice, begins: 0, from: 0, first: None, came: false, last: 0, gap: 0, over: None, silent: false })
    }

    /// Opens what comes after the file that was read, at `begins`, or ends there.
    fn follow(&mut self, begins: i64) {
        let list = &self.shared.list;
        if self.next >= self.files.len() {
            if !list.looped {
                let mut state = self.shared.state();
                state.ends = Some(begins);
                if list.vanish {
                    state.queue.push_back((begins, None));
                }
                self.reel = None;
                return;
            }
            // There may be others by now, and shuffled they come in another order.
            if list.slides.is_some() && self.files.len() > 1 {
                self.fill();
            }
            self.next = 0;
        }
        self.open(self.next, begins, 0);
        // It took longer than there was time: it is played from its beginning, only later.
        let mut state = self.shared.state();
        let now = now();
        if state.held.is_none() && state.at(now) > begins {
            self.shared.hold(&mut state, now);
            state.held = Some(begins);
        }
    }

    /// Does the next thing that is to be done, and says how long there is nothing more.
    fn work(&mut self) -> Duration {
        let shared = self.shared.clone();
        let mut state = shared.state();
        let now = now();
        // The stage asks for what was due a moment ago.
        state.advance(now - SECOND / 20);
        if matches!(state.phase, Phase::Stopped | Phase::Ended) {
            return Duration::MAX;
        }
        if state.held.is_none() {
            let to = (sample(state.at(now)) + FEED).min(self.sure(state.at(now)));
            if to > self.fed && !state.gone {
                self.ring.feed(&shared.line, sample(state.since), self.fed, to);
                self.fed = to;
            }
            self.ring.forget(self.fed - sample(LOST) * 2);
        }
        let t = state.at(now);
        let Some(reel) = &self.reel else {
            if state.ends.is_some() {
                return NAP;
            }
            let begins = state.rounds.back().map_or(0, |_| moment(self.ring.end));
            let none = self.failed >= self.files.len().max(1);
            if none {
                shared.hold(&mut state, now);
                state = shared.wake.wait_timeout_while(state, AGAIN, |s| s.orders.is_empty() && !s.gone).unwrap().0;
            }
            drop(state);
            if none {
                self.fill();
                (self.failed, self.next) = (0, 0);
            }
            self.follow(begins);
            return Duration::ZERO;
        };
        // How far it is read.
        let heard = moment(self.ring.end);
        let filming = reel.film.is_some() && reel.over.is_none();
        let front = if filming { reel.last } else { heard.max(reel.over.unwrap_or(0)) };
        if state.held.is_none() && t - front > LOST {
            self.go(&mut state, now, front);
            return Duration::ZERO;
        }
        let ready = (!filming || reel.came) && (reel.silent || self.ring.end >= sample(t) + FEED);
        if state.held.is_some() && state.phase == Phase::Playing && ready {
            self.go(&mut state, now, t);
            return Duration::ZERO;
        }
        let waiting = state.queue.len();
        let most = state.showing.as_ref().map_or(3, |p| (ROOM / (u64::from(p.size.0) * u64::from(p.size.1) * 4).max(1)).clamp(3, 16) as usize);
        let enough = if state.phase == Phase::Ready { reel.came } else { waiting >= 3 && (reel.last - t > AHEAD || waiting >= most) };
        let still = state.held.is_some();
        drop(state);
        // Once the pictures are over, it has to be known soon whether there is more sound than that.
        let hear = !reel.silent && (heard - t < SECOND || reel.over.is_some_and(|over| over - t < SECOND && heard <= over + MORE));
        let see = filming && !enough;
        if hear {
            self.hear();
        }
        if see {
            self.see();
        }
        self.finish();
        match (hear || see, still) {
            (true, _) => Duration::ZERO,
            (_, true) => Duration::MAX,
            _ => NAP,
        }
    }

    /// Up to which sample the sound is as it will be: where the pictures end, it may be cut off.
    fn sure(&self, t: i64) -> i64 {
        match &self.reel {
            Some(Reel { film: Some(_), over: None, last, .. }) if *last > t => sample(*last),
            Some(Reel { over: Some(over), .. }) if moment(self.ring.end) <= over + MORE => sample(*over),
            _ => self.ring.end,
        }
    }

    /// Reads the next piece of sound.
    fn hear(&mut self) {
        let Some(reel) = &mut self.reel else { return };
        match reel.voice.as_mut().map(Voice::next) {
            Some(Ok(Some((at, piece)))) => {
                let since = i128::from(at - reel.from) * i128::from(RATE) * 100 / i128::from(self.shared.list.speed) / i128::from(SECOND);
                self.ring.put(piece, sample(reel.begins) + since as i64);
            }
            // What is damaged ends where it is.
            _ => reel.silent = true,
        }
    }

    /// Reads the next picture.
    fn see(&mut self) {
        let Some(Reel { file, film: Some(film), begins, from, first, came, last, gap, over, .. }) = &mut self.reel else { return };
        let speed = i64::from(self.shared.list.speed);
        let time = |at: i64| *begins + (at - *from) * 100 / speed;
        let shown = film.next(&self.tools, &mut self.pool);
        let mut state = self.shared.state();
        match shown {
            // Before the place that it should begin at. Times in files are rounded.
            Ok(Some(Shown { at, long, picture })) if at < *from && (long == 0 || at + long <= *from + SECOND / 1000) => *first = Some(picture),
            Ok(Some(Shown { at, long, picture })) => {
                let due = time(at).max(*begins);
                if let Some(first) = first.take().filter(|_| due > *begins) {
                    state.queue.push_back((*begins, Some(first)));
                }
                if long > 0 || due > *last {
                    *gap = if long > 0 { (time(at + long) - due).max(1) } else { due - *last };
                }
                (*came, *last) = (true, due);
                state.queue.push_back((due, Some(picture)));
            }
            Err(e) if !*came => {
                self.failed += 1;
                state.trouble = Some(explain(&self.files[*file], &e));
                state.rounds.pop_back();
                self.reel = None;
            }
            // What is damaged ends where it is.
            _ => {
                if let Some(first) = first.take() {
                    state.queue.push_back((*begins, Some(first)));
                }
                let said = time(film.long());
                *over = Some(if said > *last && said - *last < SECOND { said } else { *last + *gap }.max(*begins + LEAST));
            }
        }
    }

    /// Goes on to the next file once it is known where this one ends.
    fn finish(&mut self) {
        let Some(reel) = self.reel.as_ref().filter(|r| r.silent && (r.film.is_none() || r.over.is_some())) else { return };
        let heard = moment(self.ring.end);
        let ends = match reel.over {
            Some(over) if heard <= over + MORE => over,
            // A long sound under a short film is played to its end.
            _ => heard.max(reel.begins + LEAST),
        };
        self.ring.finish(sample(ends));
        self.failed = 0;
        self.follow(ends);
    }
}

/// The same file from its time `from` on.
fn again(mut reel: Reel, from: i64) -> Result<Reel> {
    if let Some(film) = &mut reel.film {
        film.seek(from)?;
    }
    if let Some(voice) = &mut reel.voice {
        voice.seek(from)?;
    }
    Ok(reel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Gpu;
    use std::process::Command;
    use std::time::Instant;

    /// A file made by FFmpeg, which is deleted afterwards.
    struct Made(PathBuf);

    impl Made {
        fn new(name: &str, args: &str) -> Self {
            let file = std::env::temp_dir().join(format!("umbercast-win-{}-{name}", std::process::id()));
            let made = Command::new("ffmpeg").args(["-y", "-v", "error"]).args(args.split(' ')).arg(&file).output().expect("these tests need FFmpeg");
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            Self(file)
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            _ = std::fs::remove_file(&self.0);
        }
    }

    /// Thirty pictures a second, each a little brighter than the one before.
    const STEPS: &str = "-f lavfi -i nullsrc=s=64x64:r=30:d=1,geq=lum='16+N*7':cb=128:cr=128,format=yuv420p";
    const TONE: &str = "-f lavfi -i sine=f=1000:r=48000:d=1,volume=8";

    fn list(files: &[&Made]) -> List {
        List { files: files.iter().map(|f| f.0.clone()).collect(), looped: false, shuffled: false, restart: false, vanish: true, speed: 100, slides: None }
    }

    /// A player, and all that a stage and a mixer would have got from it.
    struct Test {
        gpu: Gpu,
        line: Arc<Mutex<Line>>,
        player: Player,
        /// When each picture was seen first, and one of its pixels.
        seen: Vec<(i64, Option<[u8; 4]>)>,
        sound: Vec<Frame>,
        from: i64,
    }

    impl Test {
        fn new(list: List) -> Self {
            let gpu = Gpu::new().unwrap();
            let line: Arc<Mutex<Line>> = Arc::default();
            let player = Player::start(&Tools::new(&gpu).unwrap(), list, line.clone());
            Self { gpu, line, player, seen: Vec::new(), sound: Vec::new(), from: sample(now()) - 2880 }
        }

        fn look(&self) -> Option<[u8; 4]> {
            let picture = self.player.picture(now())?;
            let (wide, high) = picture.size;
            let pixels = self.gpu.pixels(&picture).unwrap();
            Some(pixels[(high / 2 * wide + wide / 4 * 3) as usize * 4..][..4].try_into().unwrap())
        }

        /// Watches and hears it for so many milliseconds, or until this is so.
        fn watch(&mut self, millis: u64, until: impl Fn(&Self) -> bool) -> &mut Self {
            let end = Instant::now() + Duration::from_millis(millis);
            while Instant::now() < end && !until(self) {
                let look = self.look();
                if self.seen.last().is_none_or(|(_, before)| *before != look) {
                    self.seen.push((now(), look));
                }
                let to = sample(now()) - 2880;
                let mut piece = vec![[0.0; 2]; (to - self.from).max(0) as usize];
                self.line.lock().unwrap().take(self.from, &mut piece);
                self.from += piece.len() as i64;
                self.sound.extend(piece);
                thread::sleep(Duration::from_millis(3));
            }
            self
        }

        fn is(&mut self, phase: Phase) -> &mut Self {
            self.watch(5000, |s| s.player.status().phase == phase);
            assert_eq!(self.player.status().phase, phase, "{:?}", self.player.trouble());
            self
        }

        fn plays(&mut self) -> &mut Self {
            self.watch(5000, |s| !s.seen.is_empty() && s.seen.last().unwrap().1.is_some());
            assert!(self.look().is_some(), "{:?} {:?}", self.player.trouble(), self.player.status());
            self.seen.drain(..self.seen.len() - 1);
            self
        }

        /// How bright the pictures were that were seen, one after another.
        fn steps(&self) -> Vec<i32> {
            self.seen.iter().filter_map(|(_, look)| look.map(|[_, g, ..]| (f64::from(g) * 219.0 / 255.0 / 7.0).round() as i32)).collect()
        }

        /// The parts of the sound that are not silent, in milliseconds.
        fn heard(&self) -> Vec<(i64, i64)> {
            let mut parts: Vec<(i64, i64)> = Vec::new();
            for (n, piece) in self.sound.chunks(96).enumerate() {
                if piece.iter().any(|f| f[0].abs() > 0.1) {
                    let at = n as i64 * 2;
                    match parts.last_mut() {
                        Some(part) if part.1 == at => part.1 += 2,
                        _ => parts.push((at, at + 2)),
                    }
                }
            }
            parts
        }
    }

    #[test]
    fn a_film_goes_round_without_a_gap_in_its_pictures_or_its_sound() {
        let film = Made::new("round.mp4", &format!("{STEPS} {TONE} -c:v libx264 -crf 10 -c:a aac"));
        let mut test = Test::new(List { looped: true, ..list(&[&film]) });
        test.plays().watch(3300, |_| false);
        let steps = test.steps();
        assert!(steps.len() > 85, "{steps:?}");
        let odd = steps.windows(2).filter(|w| !matches!((w[1] - w[0]).rem_euclid(30), 1 | 2)).count();
        assert!(odd == 0, "{steps:?}");
        let longest = test.seen[1..].windows(2).map(|w| w[1].0 - w[0].0).max().unwrap() / 10_000;
        assert!(longest < 90, "a picture stood for {longest} ms");
        // AAC of FFmpeg begins with a moment of silence that Windows does not cut off, and FFmpeg itself does.
        let heard = test.heard();
        if cfg!(unix) {
            assert!(heard.len() == 1 && heard[0].1 - heard[0].0 > 3000, "{heard:?}");
            return;
        }
        let holes: Vec<i64> = heard.windows(2).map(|w| w[1].0 - w[0].1).collect();
        assert!(heard.len() >= 3 && holes.iter().all(|hole| *hole < 30), "{heard:?}");
        let rounds: Vec<i64> = heard.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(rounds[1..].iter().all(|r| (r - 1000).abs() <= 6), "{rounds:?}");
    }

    #[test]
    fn a_list_is_played_to_its_end() {
        let one = Made::new("one.mp4", &format!("{STEPS} -t 0.5 -c:v libx264 -crf 10"));
        let two = Made::new("two.webm", &format!("{STEPS} {TONE} -t 0.5 -c:v libvpx -crf 10 -b:v 1M -c:a libopus"));
        let mut test = Test::new(list(&[&one, &two]));
        test.plays().is(Phase::Ended);
        test.watch(200, |_| false);
        let steps = test.steps();
        // Of thirty. A busy computer leaves out some: that none is missing has a test of its own, this is about their order.
        assert!(steps.len() > 20 && steps.windows(2).filter(|w| w[1] < w[0]).count() == 1, "{steps:?} {:?} {:?}", test.player.trouble(), test.seen.iter().map(|s| (s.0 - test.seen[0].0) / 10_000).collect::<Vec<_>>());
        assert_eq!(test.look(), None);
        let heard = test.heard();
        assert!(heard.len() == 1 && (heard[0].1 - heard[0].0 - 500).abs() < 20, "{heard:?}");
        assert_eq!((test.player.status().file, test.player.status().of), (1, 2));
        // And from the first one again, without the end taking its last picture.
        let mut test = Test::new(List { vanish: false, ..list(&[&one]) });
        test.plays().is(Phase::Ended).watch(100, |_| false);
        assert_eq!(test.steps().last(), Some(&14));
        test.player.order(Order::Play);
        test.seen.clear();
        test.is(Phase::Playing).is(Phase::Ended);
        assert!(test.steps().len() > 12, "{:?}", test.steps());
    }

    #[test]
    fn it_is_paused_moved_and_stopped() {
        let film = Made::new("moved.mp4", &format!("{STEPS} {TONE} -c:v libx264 -crf 10 -g 100 -c:a aac"));
        let mut test = Test::new(list(&[&film]));
        test.plays().watch(300, |_| false);
        test.player.order(Order::Pause);
        test.is(Phase::Paused).watch(150, |_| false);
        let (at, count) = (test.player.status().at, test.seen.len());
        test.watch(300, |_| false);
        assert_eq!((test.player.status().at, test.seen.len()), (at, count));
        assert!(test.player.status().long / 10_000 >= 1000);
        // What is dragged to is seen although it stands still.
        test.player.order(Order::Seek(SECOND / 10));
        test.player.order(Order::Seek(SECOND * 7 / 10));
        test.watch(2000, |s| s.steps().last() == Some(&21));
        assert_eq!(test.steps().last(), Some(&21), "{:?}", test.steps());
        let quiet = test.sound.len();
        assert!(test.sound[quiet - 9600..].iter().all(|f| f[0] == 0.0));
        test.player.order(Order::Play);
        test.is(Phase::Ended).watch(200, |_| false);
        let steps = test.steps();
        assert!(steps[steps.len() - 7..].windows(2).all(|w| w[1] > w[0]), "{steps:?}");
        let loud = test.sound[quiet..].iter().filter(|f| f[0].abs() > 0.1).count() / 48;
        assert!((200..330).contains(&loud), "{loud} ms");
        test.player.order(Order::Restart);
        test.is(Phase::Playing).watch(200, |_| false);
        test.player.order(Order::Stop);
        test.is(Phase::Stopped);
        assert_eq!((test.look(), test.player.status().at), (None, 0));
    }

    #[test]
    fn a_webm_is_seen_through_where_it_should_be() {
        // Red, and from left to right more of it.
        let clear = "-f lavfi -i color=red:s=64x64:r=30:d=1,format=yuva420p,geq=lum='lum(X,Y)':cb='cb(X,Y)':cr='cr(X,Y)':a='if(lt(N,15),X*4,0)'";
        for codec in ["libvpx", "libvpx-vp9"] {
            let film = Made::new(&format!("{codec}.webm"), &format!("{clear} -c:v {codec} -pix_fmt yuva420p -auto-alt-ref 0 -crf 4 -b:v 2M"));
            let mut test = Test::new(List { looped: true, ..list(&[&film]) });
            let picture = |test: &Test| test.player.picture(now()).map(|p| test.gpu.pixels(&p).unwrap()[32 * 256..][..256].as_chunks::<4>().0.to_vec());
            test.plays();
            let row = picture(&test).unwrap();
            for x in [4, 20, 40, 60] {
                let [b, _, r, a] = row[x].map(i32::from);
                // Red of BT.601, which is what FFmpeg made it in, looks a little different as BT.709.
                assert!((a - x as i32 * 4).abs() < 10 && r <= a && r > a * 8 / 10 && b < 40, "{codec} at {x}: {:?}", row[x]);
            }
            // The second half of it is not there at all, and then it begins again.
            test.watch(2600, |_| false);
            let changes: Vec<bool> = test.seen.iter().map(|(_, look)| look.is_some_and(|l| l[3] > 100)).collect::<Vec<_>>().chunk_by(|a, b| a == b).map(|c| c[0]).collect();
            assert!(changes.len() >= 5 && !test.seen.iter().any(|(_, look)| look.is_none()), "{codec}: {changes:?}");
        }
    }

    #[test]
    fn a_gif_moves_at_its_own_pace() {
        let gif = Made::new("pace.gif", "-f lavfi -i color=red:s=32x32:r=5:d=0.4 -f lavfi -i color=blue:s=32x32:r=5:d=0.4 -filter_complex concat");
        let mut test = Test::new(List { looped: true, ..list(&[&gif]) });
        test.plays().watch(2000, |_| false);
        let blue: Vec<(i64, bool)> = test.seen.iter().map(|(at, look)| (*at, look.unwrap()[0] > 128)).collect::<Vec<_>>().chunk_by(|a, b| a.1 == b.1).map(|c| c[0]).collect();
        assert!(blue.len() >= 5, "{blue:?}");
        assert!(blue[1..].windows(2).all(|w| (w[1].0 - w[0].0 - SECOND * 2 / 5).abs() < SECOND / 20), "{blue:?}");
    }

    #[test]
    fn slides_fade_into_each_other() {
        let one = Made::new("one.png", "-f lavfi -i color=red:s=64x32 -frames:v 1");
        let two = Made::new("two.png", "-f lavfi -i color=blue:s=32x64 -frames:v 1");
        let mut test = Test::new(List { looped: true, slides: Some((SECOND * 6 / 10, SECOND * 3 / 10)), ..list(&[&one, &two]) });
        test.plays();
        // As wide as the widest and as high as the highest, with nothing beside a picture.
        assert_eq!(test.player.picture(now()).unwrap().size, (64, 64));
        test.watch(2300, |_| false);
        let reds: Vec<u8> = test.seen.iter().map(|(_, look)| look.unwrap()[2]).collect();
        assert!(reds.iter().filter(|r| (30..220).contains(*r)).count() > 20, "{reds:?}");
        let ends: Vec<bool> = reds.iter().filter(|r| **r < 3 || **r > 250).map(|r| *r > 100).collect::<Vec<_>>().chunk_by(|a, b| a == b).map(|c| c[0]).collect();
        assert!(ends.len() >= 4 && ends[0], "{ends:?}");
        test.player.order(Order::Pause);
        test.is(Phase::Paused);
        let file = test.player.status().file;
        test.player.order(Order::Next);
        test.watch(2000, |s| s.player.status().file != file);
        assert_eq!((test.player.status().file, test.player.status().phase), (1 - file, Phase::Paused));
    }

    #[test]
    fn a_file_that_is_not_there_is_played_once_it_is() {
        let made = Made::new("later.mp4", &format!("{STEPS} -c:v libx264"));
        let later = Made(made.0.with_file_name(format!("umbercast-win-{}-really later.mp4", std::process::id())));
        let mut test = Test::new(list(&[&later]));
        test.watch(5000, |s| s.player.trouble().is_some());
        assert!(test.player.trouble().unwrap().contains("not there"), "{:?}", test.player.trouble());
        std::fs::copy(&made.0, &later.0).unwrap();
        test.plays();
        assert_eq!(test.player.trouble(), None);
        // One of several that is not there is left out.
        let gone = Made(made.0.with_extension("gone"));
        let mut test = Test::new(list(&[&gone, &made, &gone]));
        test.plays().is(Phase::Ended);
        assert!(test.steps().len() > 25);
        // A file that is something else altogether.
        std::fs::write(&gone.0, b"This is a text and no film at all, however long one looks at it.").unwrap();
        let mut test = Test::new(list(&[&gone]));
        test.watch(5000, |s| s.player.trouble().is_some());
        assert!(test.player.trouble().unwrap().contains(" cannot read this kind of file"), "{:?}", test.player.trouble());
    }

    #[test]
    fn a_song_shows_nothing_and_a_very_short_one_goes_round() {
        let song = Made::new("song.mp3", TONE);
        let mut test = Test::new(list(&[&song]));
        test.is(Phase::Ended).watch(150, |_| false);
        assert_eq!(test.look(), None);
        let long: i64 = test.heard().iter().map(|(a, b)| b - a).sum();
        assert!((950..1080).contains(&long), "{:?}", test.heard());
        let click = Made::new("click.wav", "-f lavfi -i sine=f=1000:r=48000:d=0.004,volume=8");
        let mut test = Test::new(List { looped: true, ..list(&[&click]) });
        test.watch(1500, |_| false);
        let heard = test.heard();
        assert!((60..=75).contains(&heard.len()), "{heard:?}");
        let shared = Arc::downgrade(&test.player.0);
        drop(test);
        for _ in 0..200 {
            thread::sleep(Duration::from_millis(5));
            if shared.upgrade().is_none() {
                return;
            }
        }
        panic!("its thread goes on");
    }

    #[test]
    fn it_begins_again_each_time_it_is_seen() {
        let film = Made::new("again.mp4", &format!("{STEPS} -c:v libx264 -crf 10"));
        let mut test = Test::new(List { restart: true, looped: true, speed: 200, ..list(&[&film]) });
        test.plays().watch(300, |_| false);
        assert_eq!((test.steps(), test.player.status().phase), (vec![0], Phase::Ready));
        test.player.seen(true, false);
        test.watch(250, |_| false);
        // Twice as fast as it is.
        assert!((10..=17).contains(test.steps().last().unwrap()), "{:?}", test.steps());
        test.player.seen(true, true);
        test.watch(200, |_| false);
        let back = test.steps().iter().rposition(|s| *s <= 1).unwrap();
        assert!(back > 5 && test.steps().len() > back + 2, "{:?}", test.steps());
        test.player.seen(false, false);
        test.watch(300, |_| false);
        assert_eq!((test.steps().last(), test.player.status().phase), (Some(&0), Phase::Ready));
    }
}
