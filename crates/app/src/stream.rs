//! A stream: a thread for each platform it goes to. One that is slow or gone does not disturb the others.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use native_tls::{HandshakeError, TlsConnector};
use umbercast_core::rtmp::{Address, Kind, Publisher};
use umbercast_core::{Codec, flv};
use umbercast_win::clock::now;
use umbercast_win::encode::Settings;
use umbercast_win::secret;

use crate::feed::{Cue, Feed, Item, millis, moment, since};
use crate::reel::{Kit, Phase, Reel, Told, tell};

/// How long a platform may take to answer or to take what it is sent.
const PATIENCE: Duration = Duration::from_secs(10);
/// How many milliseconds may wait to be sent before pictures are left out.
pub const BEHIND: u32 = 3000;
/// How long it may send before it looks at what is new.
const TURN: Duration = Duration::from_millis(500);
/// The longest between two tries.
const LONGEST: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// After so long without a stream a platform may have ended it, and has to be asked again.
const FORGOTTEN: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });

/// Finds out where a stream goes, if the platform has to be asked for that first.
pub trait Door: Send + Sync {
    /// The server, and the key.
    fn open(&self) -> Result<(Address, String), String>;
    /// The stream is over, or came to nothing.
    fn close(&self) {}
}

/// Where a stream goes, and how it is encoded for there. The key is in memory only while it is needed.
#[derive(Clone)]
pub struct Goal {
    pub id: u64,
    pub encoding: Settings,
    pub address: Address,
    pub key: String,
    /// What it says is taken instead of these two.
    pub door: Option<Arc<dyn Door>>,
    /// The track of sound that is heard there.
    pub track: usize,
    /// By how much viewers see everything later, when it begins.
    pub delay: Duration,
    /// It is encoded with less while the connection is too slow.
    pub adapt: bool,
}

impl Goal {
    /// What comes after the name of the application at the server. Some enter their key there.
    fn beside(&self) -> &str {
        self.address.app.split_once(['/', '?']).map_or("", |(_, rest)| rest)
    }

    /// Nothing of it may come into the log.
    fn remember(&self) {
        [&self.key, self.beside()].into_iter().for_each(secret::remember);
    }
}

/// The delay of a stream that runs, for all platforms alike. In milliseconds.
#[derive(Default)]
struct Later {
    /// What is wanted now.
    delay: AtomicU64,
    /// For how long what was sent is kept, so that a delay can be added.
    keep: AtomicU64,
    /// When what was filmed until then and still waited was given up, on the one clock. 0 for never.
    given_up: AtomicI64,
}

fn long(millis: &AtomicU64) -> Duration {
    Duration::from_millis(millis.load(Ordering::Acquire))
}

pub struct Channel {
    pub id: u64,
    pub status: Told,
    stop: Arc<AtomicBool>,
    leave: Arc<AtomicBool>,
    /// How far it can go back, in milliseconds.
    kept: Arc<AtomicU64>,
}

pub struct Broadcast {
    kit: Kit,
    pub channels: Vec<Channel>,
    pub since: Instant,
    /// Since when it only sends what viewers have not seen yet.
    pub leaving: Option<Instant>,
    later: Arc<Later>,
}

impl Broadcast {
    pub fn start(kit: Kit, goals: Vec<Goal>) -> Self {
        let mut this = Self { kit, channels: Vec::new(), since: Instant::now(), leaving: None, later: Arc::default() };
        this.set_delay(goals.iter().map(|g| g.delay).max().unwrap_or_default());
        goals.into_iter().for_each(|goal| this.add(goal));
        this
    }

    /// Goes to one more, or tries again one that had ended.
    pub fn add(&mut self, mut goal: Goal) {
        self.remove(goal.id);
        // Not what it began with: one that comes later would show what the others hold back.
        goal.delay = self.delay();
        let (status, stop, leave, kept): (Told, Arc<AtomicBool>, Arc<AtomicBool>, Arc<AtomicU64>) = Default::default();
        tell(&status, |s| s.phase = Phase::Starting);
        self.channels.push(Channel { id: goal.id, status: status.clone(), stop: stop.clone(), leave: leave.clone(), kept: kept.clone() });
        let (kit, later) = (self.kit.clone(), self.later.clone());
        thread::spawn(move || {
            let door = goal.door.clone();
            let ready = door.as_ref().map_or(Ok(None), |door| door.open().map(Some)).and_then(|way| {
                way.into_iter().for_each(|way| (goal.address, goal.key) = way);
                goal.remember();
                if stop.load(Ordering::Relaxed) { Err(String::new()) } else { kit.reel(&goal.encoding, 1 << goal.track) }
            });
            match ready {
                Ok((reel, items)) => Sender { items, feed: reel.feed.clone(), pace: reel.full().filter(|_| goal.adapt).map(|full| Pace::new(full, goal.delay)), reel: Some(reel), delay: goal.delay, goal, status, stop, leave, given_up: later.given_up.load(Ordering::Relaxed), later, kept, cue: Cue::default(), late: VecDeque::new(), at: 0, moved: false }.run(),
                Err(why) => tell(&status, |s| (s.phase, s.trouble) = (Phase::Off, Some(why).filter(|why| !why.is_empty()))),
            }
            door.iter().for_each(|door| door.close());
        });
    }

    /// By how much viewers see everything later.
    pub fn delay(&self) -> Duration {
        long(&self.later.delay)
    }

    /// Changes that. The stream goes back to what viewers have seen already, or on to what is new.
    pub fn set_delay(&self, delay: Duration) {
        // Whoever sees it also sees what was given up before.
        self.later.delay.store(delay.as_millis() as u64, Ordering::Release);
    }

    /// What viewers have not seen yet, they never will: it goes on with what is filmed from now on, without a delay.
    pub fn give_up(&self) {
        self.later.given_up.store(now(), Ordering::Relaxed);
        self.set_delay(Duration::ZERO);
    }

    /// Keeps what was sent for so long, so that such a delay can be added.
    pub fn keep(&self, long: Duration) {
        self.later.keep.store(long.as_millis() as u64, Ordering::Relaxed);
    }

    /// The longest delay that can be added now. One that has kept less would send nothing until it has enough.
    pub fn kept(&self) -> Duration {
        // Those who send may not know yet what was given up a moment ago.
        let since = Duration::from_millis((now() - self.later.given_up.load(Ordering::Relaxed)).max(0) as u64 / 10_000);
        self.channels.iter().filter(|c| c.status.lock().unwrap().phase != Phase::Off).map(|c| long(&c.kept).min(since)).min().unwrap_or_default()
    }

    /// Ends when viewers have seen everything up to now. Dropped, it ends at once.
    pub fn leave(&mut self) {
        self.leaving.get_or_insert_with(Instant::now);
        self.channels.iter().for_each(|c| c.leave.store(true, Ordering::Relaxed));
    }

    pub fn remove(&mut self, id: u64) {
        self.channels.retain(|c| {
            c.stop.store(c.id == id || c.stop.load(Ordering::Relaxed), Ordering::Relaxed);
            c.id != id
        });
    }
}

impl Drop for Broadcast {
    fn drop(&mut self) {
        self.channels.iter().for_each(|c| c.stop.store(true, Ordering::Relaxed));
        // A moment for each to say that it is over; the threads end by themselves.
        let until = Instant::now() + Duration::from_millis(1500);
        while self.channels.iter().any(|c| c.status.lock().unwrap().phase != Phase::Off) && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A connection that takes its time to write and none to read.
struct Wire {
    tcp: TcpStream,
    stop: Arc<AtomicBool>,
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(ErrorKind::ConnectionAborted, "stopped"));
        }
        self.tcp.read(buffer)
    }
}

impl Write for Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let until = Instant::now() + PATIENCE;
        loop {
            match self.tcp.write(data) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                other => return other,
            }
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::Error::new(ErrorKind::ConnectionAborted, "stopped"));
            }
            if Instant::now() > until {
                return Err(io::Error::new(ErrorKind::TimedOut, "the connection is too slow"));
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        // What was written still arrives.
        _ = self.tcp.shutdown(Shutdown::Write);
    }
}

trait Both: Read + Write {}
impl<T: Read + Write> Both for T {}

fn dial(to: &Address, stop: &Arc<AtomicBool>) -> io::Result<Box<dyn Both>> {
    let mut last = io::Error::new(ErrorKind::NotFound, "this server is not known");
    for address in (to.host.as_str(), to.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, PATIENCE / 2) {
            Ok(tcp) => {
                tcp.set_nodelay(true)?;
                tcp.set_nonblocking(true)?;
                let wire = Wire { tcp, stop: stop.clone() };
                return if to.encrypted { Ok(Box::new(seal(&to.host, wire)?)) } else { Ok(Box::new(wire)) };
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Encrypts a connection. Windows checks that the server is who it says it is.
fn seal(host: &str, wire: Wire) -> io::Result<native_tls::TlsStream<Wire>> {
    let until = Instant::now() + PATIENCE;
    let mut done = TlsConnector::new().map_err(io::Error::other)?.connect(host, wire);
    loop {
        done = match done {
            Ok(stream) => return Ok(stream),
            Err(HandshakeError::Failure(e)) => return Err(io::Error::other(e)),
            Err(HandshakeError::WouldBlock(_)) if Instant::now() > until => return Err(io::Error::new(ErrorKind::TimedOut, "the server does not answer")),
            Err(HandshakeError::WouldBlock(half)) => {
                thread::sleep(Duration::from_millis(5));
                half.handshake()
            }
        };
    }
}

/// What goes to one platform.
struct Sender {
    items: Receiver<Item>,
    /// Where they come from. It goes on for as long as the stream does.
    feed: Arc<Feed>,
    /// Nothing in tests.
    reel: Option<Arc<Reel>>,
    pace: Option<Pace>,
    goal: Goal,
    status: Told,
    stop: Arc<AtomicBool>,
    /// Nothing new is sent any more.
    leave: Arc<AtomicBool>,
    later: Arc<Later>,
    kept: Arc<AtomicU64>,
    cue: Cue,
    /// What has come, and when. What is before `at` was sent, and is kept to go back to.
    late: VecDeque<(Instant, Item)>,
    at: usize,
    /// How long everything waits. A little more than what is wanted, as it goes back to a key picture.
    delay: Duration,
    /// It went back, or on to what is new, and has not sent anything since.
    moved: bool,
    /// What it has given up already.
    given_up: i64,
}

enum End {
    /// It was meant to, or nothing more comes.
    Over,
    /// The encoder gave up: trying again is of no use.
    Failed(String),
    Lost(io::Error),
}

impl From<io::Error> for End {
    fn from(e: io::Error) -> Self {
        Self::Lost(e)
    }
}

struct Tag {
    time: u32,
    key: bool,
    body: Vec<u8>,
}

impl Sender {
    fn run(mut self) {
        let (mut pause, mut was_live) = (Duration::from_secs(1), false);
        let mut asked = Instant::now();
        self.gather();
        let trouble = loop {
            let end = match self.connect() {
                Ok(publisher) => {
                    was_live = true;
                    let begun = Instant::now();
                    let end = self.publish(publisher);
                    // One that takes a stream and ends it at once is not asked every second.
                    // Perhaps it no longer takes the key: then it has to be asked again soon.
                    if begun.elapsed() > LONGEST {
                        (pause, asked) = (Duration::from_secs(1), Instant::now());
                    }
                    end
                }
                Err(e) => End::Lost(e),
            };
            let why = match end {
                End::Over => break None,
                End::Failed(why) => break Some(why),
                End::Lost(_) if self.stopped() => break None,
                // Never live, and refused: the key or the address is wrong, and stays so.
                End::Lost(e) if e.kind() == ErrorKind::PermissionDenied && !was_live => break Some(self.say(&e)),
                End::Lost(e) => self.say(&e),
            };
            tell(&self.status, |s| (s.phase, s.since, s.trouble) = (Phase::Again, None, Some(why)));
            match self.rest(pause) {
                Ok(()) => pause = (pause * 2).min(LONGEST),
                Err(End::Failed(why)) => break Some(why),
                Err(_) => break None,
            }
            if asked.elapsed() > FORGOTTEN
                && let Some(door) = &self.goal.door
            {
                asked = Instant::now();
                // If it does not say, it goes on trying as before.
                door.open().into_iter().for_each(|way| (self.goal.address, self.goal.key) = way);
                self.goal.remember();
            }
        };
        // The others that have the encoder are not held back by it.
        self.reel.iter().for_each(|reel| _ = reel.carry(self.goal.id, None));
        tell(&self.status, |s| (s.phase, s.since, s.trouble, s.less) = (Phase::Off, None, trouble, None));
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Nothing more comes. If nobody wanted that, too much had waited for too long, and it listens anew.
    fn over(&mut self) -> Result<(), End> {
        if self.stopped() || self.leave.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.items = self.feed.listen(1 << self.goal.track);
        Err(End::Lost(io::Error::new(ErrorKind::TimedOut, "the connection is too slow")))
    }

    /// What went wrong, without the key: some servers repeat it.
    fn say(&self, e: &io::Error) -> String {
        // Some keys have options after a question mark, which a server may leave out.
        let secret = self.goal.key.split('?').next().unwrap_or_default();
        let parts = [self.goal.key.as_str(), secret, self.goal.beside()].into_iter().filter(|part| !part.is_empty());
        parts.fold(e.to_string(), |text, part| text.replace(part, "•••"))
    }

    fn connect(&self) -> io::Result<Publisher<Box<dyn Both>>> {
        Publisher::open(dial(&self.goal.address, &self.stop)?, &self.goal.address, &self.goal.key, self.goal.encoding.codec, PATIENCE)
    }

    /// The next that comes, when it is its time.
    fn receive(&mut self, patience: Duration) -> Result<Item, RecvTimeoutError> {
        let (until, mut idle) = (Instant::now() + patience, Duration::ZERO);
        loop {
            let ended = self.take_in(idle);
            let now = Instant::now();
            // Until there is a picture to go on with, nothing is sent.
            let waits = self.late.get(self.at).filter(|_| self.given_up == self.later.given_up.load(Ordering::Relaxed));
            idle = match waits.map(|(came, _)| (*came + self.delay).saturating_duration_since(now)) {
                Some(Duration::ZERO) => {
                    self.at += 1;
                    return Ok(self.late[self.at - 1].1.clone());
                }
                None if ended => return Err(RecvTimeoutError::Disconnected),
                _ if now >= until => return Err(RecvTimeoutError::Timeout),
                Some(wait) => {
                    thread::sleep(wait.min(until - now).min(Duration::from_millis(5)));
                    Duration::ZERO
                }
                None => until - now,
            }
        }
    }

    /// Takes what has come, and waits for it for a while if there is nothing. Returns whether nothing comes any more.
    fn take_in(&mut self, mut idle: Duration) -> bool {
        let known = self.late.len();
        let ended = loop {
            if self.leave.load(Ordering::Relaxed) {
                break true;
            }
            match self.items.recv_timeout(idle) {
                Ok(item) => self.late.push_back((Instant::now(), item)),
                Err(e) => break e == RecvTimeoutError::Disconnected,
            }
            idle = Duration::ZERO;
        };
        self.follow(known);
        self.forget();
        ended
    }

    /// Goes back, or on to what is new, if another delay is wanted now. What came before `known` is not new.
    fn follow(&mut self, known: usize) {
        let key = |(_, item): &(Instant, Item)| matches!(item, Item::Picture(p) if p.key);
        let given_up = self.later.given_up.load(Ordering::Relaxed);
        if given_up != self.given_up {
            // An encoder is a little behind: what comes now can be older than that.
            let new = |(_, item): &(Instant, Item)| matches!(item, Item::Picture(p) if p.key && moment(0, p.time) >= given_up);
            let Some(to) = self.late.range(self.at..).position(new) else { return };
            self.go_to(self.at + to);
            self.late.drain(..self.at);
            (self.at, self.delay, self.goal.delay, self.given_up) = (0, Duration::ZERO, Duration::ZERO, given_up);
        }
        let wanted = long(&self.later.delay);
        if wanted == self.goal.delay {
            return;
        }
        if wanted.is_zero() {
            // The last key picture is old already: the stream would stay behind by that much.
            let Some(to) = self.late.range(known..).rposition(key) else { return };
            self.go_to(known + to);
            // What waited is never shown, also not if a delay is added again.
            self.late.drain(..self.at);
            (self.at, self.delay) = (0, wanted);
        } else {
            let old = self.late.iter().rposition(|one| key(one) && one.0.elapsed() >= wanted);
            let to = old.or_else(|| self.late.iter().position(key)).unwrap_or(self.late.len());
            self.go_to(to);
            // One that is not old enough waits until it is.
            self.delay = self.late.get(to).map_or(wanted, |(came, _)| came.elapsed().max(wanted));
        }
        self.goal.delay = wanted;
    }

    fn go_to(&mut self, to: usize) {
        self.cue.again();
        // The sound of a picture comes before it, and what is skipped can say what the stream is made of.
        for (_, item) in self.late.range(..to).filter(|(_, item)| !matches!(item, Item::Picture(_))) {
            _ = self.cue.next(item.clone());
        }
        (self.at, self.moved) = (to, true);
    }

    /// Lets go of what was sent and is older than anyone can want to go back to.
    fn forget(&mut self) {
        let keep = long(&self.later.keep);
        // As far back as the key picture before.
        let most = keep + Duration::from_secs(u64::from(self.goal.encoding.key) + 2);
        while self.at > 0 && (keep.is_zero() || self.late[0].0.elapsed() > most) {
            self.late.pop_front();
            self.at -= 1;
        }
        // What is given up and still there is nothing to go back to.
        let counts = self.given_up == self.later.given_up.load(Ordering::Relaxed);
        let first = self.late.iter().find(|(_, item)| counts && matches!(item, Item::Picture(p) if p.key));
        self.kept.store(first.map_or(0, |(came, _)| came.elapsed().as_millis() as u64), Ordering::Relaxed);
    }

    /// With a delay there is nothing to send at first, and no platform waits for long. It connects a moment
    /// before.
    fn gather(&mut self) {
        let before = Duration::from_secs(2);
        while self.delay > before && !self.stopped() && !self.take_in(Duration::ZERO) && self.late.get(self.at).is_none_or(|(came, _)| came.elapsed() + before < self.delay) {
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits before the next try. What comes meanwhile is not sent.
    fn rest(&mut self, long: Duration) -> Result<(), End> {
        let until = Instant::now() + long;
        while Instant::now() < until {
            if self.stopped() {
                return Err(End::Over);
            }
            match self.receive(Duration::from_millis(50)) {
                Ok(item) => _ = self.cue.next(item).map_err(End::Failed)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) if self.over().is_ok() => return Err(End::Over),
                Err(RecvTimeoutError::Disconnected) => {}
            }
        }
        Ok(())
    }

    fn publish(&mut self, mut to: Publisher<Box<dyn Both>>) -> End {
        let mut end = self.send_all(&mut to).err().unwrap_or(End::Over);
        if self.stopped() {
            end = End::Over;
        }
        if let End::Over = end {
            _ = to.close(&self.goal.key);
        }
        end
    }

    /// Has it encoded with less if the connection is too slow. Returns with what, then.
    fn learn(&mut self, behind: Duration) -> Option<u32> {
        let (pace, reel) = (self.pace.as_mut()?, self.reel.as_ref()?);
        pace.learn(behind, Instant::now());
        // Each time: others can have come or gone.
        let less = reel.carry(self.goal.id, Some(pace.now).filter(|now| *now < pace.full));
        pace.made = less.unwrap_or(pace.full);
        less
    }

    fn send_all(&mut self, to: &mut Publisher<Box<dyn Both>>) -> Result<(), End> {
        // What came while it connected is old.
        while let Ok(item) = self.receive(Duration::ZERO) {
            self.cue.next(item).map_err(End::Failed)?;
        }
        self.cue.again();
        self.moved = false;
        // Where the times are counted from, and the last that was sent.
        let (mut base, mut last) = (0, 0);
        let (mut pictures, mut sounds): (VecDeque<Tag>, VecDeque<Tag>) = Default::default();
        let (mut introduced, mut skipping) = (false, false);
        while !self.stopped() {
            to.listen()?;
            let mut next = match self.receive(Duration::from_millis(20)) {
                Ok(item) => Some(item),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return self.over(),
            };
            while let Some(item) = next {
                if std::mem::take(&mut self.moved) {
                    // For viewers it goes on where it was, and what still waited here is not sent.
                    base = last + 1000 / self.goal.encoding.fps.max(1);
                    (pictures, sounds, skipping) = Default::default();
                }
                for (track, p) in self.cue.next(item).map_err(End::Failed)? {
                    let time = base + millis(track, since(track, p.time, self.cue.start.unwrap_or(p.time))) as u32;
                    if track > 0 {
                        sounds.push_back(Tag { time, key: true, body: flv::audio(&p.data) });
                        continue;
                    }
                    skipping &= !p.key;
                    if skipping {
                        tell(&self.status, |s| s.lost += 1);
                    } else {
                        pictures.push_back(Tag { time, key: p.key, body: flv::video(self.cue.formats.as_ref().map_or(Codec::H264, |(video, _)| video.codec), &p.data, p.key) });
                    }
                }
                next = self.receive(Duration::ZERO).ok();
            }
            if self.moved {
                // Nothing is due yet, and what still waited here is not sent either.
                (pictures, sounds) = Default::default();
            }
            if let (false, true, Some((video, audio))) = (introduced, self.cue.start.is_some(), &self.cue.formats)
                && let Some(audio) = audio.first()
            {
                to.send(Kind::Data, 0, &flv::describe(video, audio))?;
                if let Some(head) = flv::video_header(video) {
                    to.send(Kind::Video, 0, &head)?;
                }
                to.send(Kind::Audio, 0, &flv::audio_header(audio))?;
                introduced = true;
                tell(&self.status, |s| (s.phase, s.since, s.trouble) = (Phase::On, Some(Instant::now()), None));
            }
            let left_out = catch_up(&mut pictures, &mut skipping);
            if left_out > 0 {
                tell(&self.status, |s| s.lost += left_out);
            }
            let (begun, mut all) = (Instant::now(), false);
            while !all && begun.elapsed() < TURN && !self.stopped() {
                let Some((kind, tag)) = in_order(&mut pictures, &mut sounds) else {
                    all = true;
                    continue;
                };
                to.send(kind, tag.time, &tag.body)?;
                last = last.max(tag.time);
                tell(&self.status, |s| (s.bytes, s.sent) = (s.bytes + tag.body.len() as u64, s.sent + u64::from(kind == Kind::Video)));
            }
            // What could not be sent yet waits longer still.
            let waits = pictures.back().filter(|_| !all).map_or(0, |last| last.time - pictures[0].time);
            let behind = begun.elapsed() + Duration::from_millis(waits.into());
            let less = self.learn(behind);
            tell(&self.status, |s| (s.behind, s.less) = (s.behind.max(behind), less));
        }
        Ok(())
    }
}

/// If too many pictures wait, leaves out all before the last that needs no other; if there is none, all,
/// and those that come until there is one. Returns how many that were.
fn catch_up(pictures: &mut VecDeque<Tag>, skipping: &mut bool) -> u64 {
    let behind = pictures.back().map_or(0, |last| last.time - pictures[0].time);
    if behind < BEHIND {
        return 0;
    }
    let keep = pictures.iter().rposition(|p| p.key).filter(|at| *at > 0);
    *skipping = keep.is_none();
    pictures.drain(..keep.unwrap_or(pictures.len())).count() as u64
}

/// The next to be sent: the earlier one, once both are known. One that comes alone does not wait for long;
/// but sound is up to a second late if one of the sounds is put earlier.
fn in_order(pictures: &mut VecDeque<Tag>, sounds: &mut VecDeque<Tag>) -> Option<(Kind, Tag)> {
    let alone = |list: &VecDeque<Tag>| list.back().is_some_and(|last| last.time - list[0].time > 1500);
    let picture_first = match (pictures.front(), sounds.front()) {
        (Some(p), Some(s)) => p.time <= s.time,
        (Some(_), None) if alone(pictures) => true,
        (None, Some(_)) if alone(sounds) => false,
        _ => return None,
    };
    if picture_first { Some((Kind::Video, pictures.pop_front()?)) } else { Some((Kind::Audio, sounds.pop_front()?)) }
}

/// How many bits a second a connection can carry, learned from how far behind it is. Goes down fast, before pictures have to
/// be left out, and up slowly.
struct Pace {
    /// What is wanted of the encoder.
    full: u32,
    now: u32,
    /// What the encoder makes. That is more than it can carry here if others want more.
    made: u32,
    changed: Instant,
    /// How long it takes until a change can be seen.
    wait: Duration,
}

impl Pace {
    fn new(full: u32, delay: Duration) -> Self {
        Self { full, now: full, made: full, changed: Instant::now(), wait: Duration::from_secs(2) + delay }
    }

    fn learn(&mut self, behind: Duration, at: Instant) {
        let since = at.saturating_duration_since(self.changed);
        let better = if behind > Duration::from_millis(1000) && since >= self.wait {
            (self.made / 10 * 7).max(self.full / 8)
        } else if behind < Duration::from_millis(200) && since >= self.wait * 5 {
            (self.now + self.full / 10).min(self.full)
        } else {
            return;
        };
        (self.now, self.changed) = (better, at);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::feed::Feed;

    #[test]
    fn a_slow_connection_gets_less_before_pictures_are_left_out() {
        let mut pace = Pace::new(6_000_000, Duration::ZERO);
        let begun = pace.changed;
        // What it makes, and what a connection of 3 Mbit takes of it, ten times a second.
        let (mut behind, mut most, mut lowest) = (0.0f64, 0.0f64, u32::MAX);
        let mut run = |pace: &mut Pace, from: u64, to: u64, carries: f64| {
            (most, lowest) = (0.0, u32::MAX);
            for n in from * 10..to * 10 {
                behind = (behind + (f64::from(pace.now) - carries) / f64::from(pace.now) / 10.0).max(0.0);
                pace.learn(Duration::from_secs_f64(behind), begun + Duration::from_millis(n * 100));
                pace.made = pace.now;
                (most, lowest) = (most.max(behind), lowest.min(pace.now));
            }
            (most, lowest)
        };
        let (most, lowest) = run(&mut pace, 0, 120, 3e6);
        assert!(most * 1000.0 < f64::from(BEHIND), "{most} s behind");
        assert!((1_500_000..3_000_000).contains(&lowest), "{lowest}");
        run(&mut pace, 120, 300, 20e6);
        assert_eq!(pace.now, 6_000_000, "all of it, once it is well again");
        run(&mut pace, 300, 400, 1e5);
        assert_eq!(pace.now, 750_000, "less than that is no picture");
        let mut pace = Pace::new(6_000_000, Duration::ZERO);
        (1..60).for_each(|n| pace.learn(Duration::from_secs(3), pace.changed + Duration::from_secs(n)));
        assert_eq!(pace.now, 4_200_000, "one step, for as long as the encoder does not follow");
    }

    fn tags(times: impl IntoIterator<Item = u32>, keys: &[u32]) -> VecDeque<Tag> {
        times.into_iter().map(|time| Tag { time, key: keys.contains(&time), body: Vec::new() }).collect()
    }

    #[test]
    fn sound_and_picture_go_out_in_the_order_of_their_times() {
        let (mut pictures, mut sounds) = (tags([0, 33, 66], &[0]), tags([0, 21, 42], &[]));
        let sent: Vec<u32> = std::iter::from_fn(|| in_order(&mut pictures, &mut sounds)).map(|(_, tag)| tag.time).collect();
        assert_eq!(sent, [0, 0, 21, 33, 42], "the last picture waits for the sound before it");
        let mut many = tags((0..50).map(|n| n * 33), &[0]);
        assert!(in_order(&mut many, &mut VecDeque::new()).is_some(), "without any sound it goes on");
    }

    #[test]
    fn a_slow_connection_goes_on_at_a_picture_that_needs_no_other() {
        let mut skipping = false;
        assert_eq!(catch_up(&mut tags((0..60).map(|n| n * 33), &[0]), &mut skipping), 0);
        let mut pictures = tags((0..121).map(|n| n * 33), &[0, 33 * 60, 33 * 120]);
        assert_eq!((catch_up(&mut pictures, &mut skipping), pictures.len(), skipping), (120, 1, false));
        let mut pictures = tags((0..121).map(|n| n * 33), &[0]);
        assert_eq!((catch_up(&mut pictures, &mut skipping), pictures.len(), skipping), (121, 0, true));
    }

    /// A sender to a server at this computer, that does with the connection what `server` says.
    fn sender(feed: &Arc<Feed>, key: &str, server: impl FnOnce(TcpStream) + Send + 'static) -> Sender {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = Address { encrypted: false, host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), app: "live".into() };
        thread::spawn(move || server(listener.accept().unwrap().0));
        Sender { items: feed.listen(1), feed: feed.clone(), reel: None, pace: None, goal: Goal { id: 1, encoding: Settings::default(), address, key: key.into(), door: None, track: 0, delay: Duration::ZERO, adapt: false }, status: Told::default(), stop: Arc::default(), leave: Arc::default(), later: Arc::default(), kept: Arc::default(), cue: Cue::default(), late: VecDeque::new(), at: 0, delay: Duration::ZERO, moved: false, given_up: 0 }
    }

    /// Takes streams and does nothing with them. Returns where it is.
    pub fn taker() -> std::net::SocketAddr {
        taker_of(usize::MAX)
    }

    /// The same, for so many bytes in a tenth of a second.
    pub fn taker_of(bytes: usize) -> std::net::SocketAddr {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let place = listener.local_addr().unwrap();
        thread::spawn(move || {
            for client in listener.incoming() {
                thread::spawn(move || {
                    let mut client = client.unwrap();
                    greet(&mut client);
                    agree(&mut client);
                    while io::copy(&mut (&mut client).take(bytes as u64), &mut io::sink()).is_ok_and(|n| n > 0) {
                        thread::sleep(Duration::from_millis(100));
                    }
                });
            }
        });
        place
    }

    fn greet(client: &mut TcpStream) {
        let mut greeting = [0; 1537];
        client.read_exact(&mut greeting).unwrap();
        client.write_all(&[&greeting[..], &greeting[1..]].concat()).unwrap();
        client.read_exact(&mut greeting[1..]).unwrap();
    }

    /// All answers at once: it does not look at what is asked.
    fn agree(client: &mut TcpStream) {
        use umbercast_core::amf::{Value, write_all};
        let ok = |n: f64| vec![Value::text("_result"), Value::Number(n), Value::Null, Value::Number(1.0)];
        let start = Value::Object(vec![("code".into(), Value::text("NetStream.Publish.Start"))]);
        for values in [ok(1.0), ok(4.0), vec![Value::text("onStatus"), Value::Number(0.0), Value::Null, start]] {
            let body = write_all(&values);
            client.write_all(&[&[3, 0, 0, 0, 0, 0, body.len() as u8, 20, 0, 0, 0, 0], &body[..]].concat()).unwrap();
        }
    }

    #[test]
    fn one_that_fell_too_far_behind_tries_again_and_says_so() {
        let feed = Arc::new(Feed::default());
        let sender = sender(&feed, "key", |mut client| {
            greet(&mut client);
            agree(&mut client);
            _ = client.read_to_end(&mut Vec::new());
        });
        // More than waits for anyone.
        (0..10_000).for_each(|n| feed.sound(0, &umbercast_core::Packet { data: [].into(), time: n, key: true }));
        let (status, stop) = (sender.status.clone(), sender.stop.clone());
        let worker = thread::spawn(move || sender.run());
        let until = Instant::now() + Duration::from_secs(5);
        while status.lock().unwrap().phase != Phase::Again && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        let told = status.lock().unwrap().clone();
        assert_eq!((told.phase, told.trouble.as_deref()), (Phase::Again, Some("the connection is too slow")));
        assert!(feed.wants(0), "it listens again");
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }

    struct Porter(std::sync::Mutex<u32>);

    impl Door for Porter {
        fn open(&self) -> Result<(Address, String), String> {
            *self.0.lock().unwrap() += 1;
            Err("as before".into())
        }

    }

    #[test]
    fn a_platform_that_takes_a_stream_and_ends_it_is_asked_again_where_it_goes() {
        let feed = Arc::new(Feed::default());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut sender = sender(&feed, "old key", |_| {});
        sender.goal.address.port = listener.local_addr().unwrap().port();
        // As with a key that counts no more: it says yes, and hangs up.
        thread::spawn(move || {
            for client in listener.incoming() {
                let mut client = client.unwrap();
                greet(&mut client);
                agree(&mut client);
                thread::sleep(Duration::from_millis(50));
            }
        });
        let porter = Arc::new(Porter(std::sync::Mutex::default()));
        sender.goal.door = Some(porter.clone());
        let stop = sender.stop.clone();
        let worker = thread::spawn(move || sender.run());
        let until = Instant::now() + Duration::from_secs(8);
        while *porter.0.lock().unwrap() == 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        assert_eq!(*porter.0.lock().unwrap(), 1);
    }

    #[test]
    fn a_platform_that_is_too_slow_misses_pictures_instead_of_filling_the_memory() {
        use umbercast_core::{AudioFormat, Packet, VideoFormat};
        let feed = Arc::new(Feed::default());
        feed.video(VideoFormat { codec: Codec::H264, width: 2, height: 2, fps: 60, config: vec![1], bitrate: 0 });
        feed.audio(0, AudioFormat { name: String::new(), config: vec![1, 2], bitrate: 0 });
        let sender = sender(&feed, "key", |mut client| {
            greet(&mut client);
            agree(&mut client);
            // About 1 MB a second.
            while client.read(&mut [0; 10_000]).is_ok_and(|n| n > 0) {
                thread::sleep(Duration::from_millis(10));
            }
        });
        let (status, stop) = (sender.status.clone(), sender.stop.clone());
        let worker = thread::spawn(move || sender.run());
        // Ten seconds of film each second, 40 MB of it.
        for n in 0..3000i64 {
            feed.send(Item::Picture(Packet { data: vec![0; 70_000].into(), time: n * 1500, key: n % 120 == 0 }));
            feed.sound(0, &Packet { data: vec![0; 100].into(), time: n * 800, key: true });
            thread::sleep(Duration::from_micros(1500));
        }
        let told = status.lock().unwrap().clone();
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        assert!(told.phase == Phase::On && told.lost > 1000, "{told:?}");
        assert!(told.sent > 0 && told.behind > Duration::from_millis(1500), "{told:?}");
    }

    #[test]
    fn one_that_is_ended_while_it_connects_does_not_go_live() {
        let feed = Arc::new(Feed::default());
        let (tell, told) = std::sync::mpsc::channel();
        let sender = sender(&feed, "key", move |mut client| {
            greet(&mut client);
            tell.send(Vec::new()).unwrap();
            let mut said = Vec::new();
            _ = client.read_to_end(&mut said);
            tell.send(said).unwrap();
        });
        let (status, stop) = (sender.status.clone(), sender.stop.clone());
        let worker = thread::spawn(move || sender.run());
        told.recv().unwrap();
        let since = Instant::now();
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        assert!(since.elapsed() < Duration::from_secs(1) && status.lock().unwrap().phase == Phase::Off);
        assert!(!told.recv().unwrap().windows(7).any(|w| w == b"publish"));
    }

    #[test]
    fn with_a_delay_everything_comes_later_and_all_of_it() {
        let feed = Arc::new(Feed::default());
        let mut sender = sender(&feed, "key", |_| {});
        set(&sender.later.delay, 300);
        (sender.goal.delay, sender.delay) = (Duration::from_millis(300), Duration::from_millis(300));
        let begun = Instant::now();
        (0..3).for_each(|n| feed.send(Item::Picture(umbercast_core::Packet { data: [].into(), time: n, key: true })));
        assert!(sender.receive(Duration::from_millis(20)).is_err_and(|e| e == RecvTimeoutError::Timeout));
        assert!(matches!(sender.receive(Duration::from_secs(5)), Ok(Item::Picture(p)) if p.time == 0));
        assert!((300..600).contains(&begun.elapsed().as_millis()));
        // It should end: what waits still comes, but nothing new.
        sender.leave.store(true, Ordering::Relaxed);
        feed.send(Item::Failed(String::new()));
        let rest: Vec<Item> = std::iter::from_fn(|| sender.receive(Duration::from_secs(5)).ok()).collect();
        assert!(matches!(&rest[..], [Item::Picture(_), Item::Picture(_)]), "{rest:?}");
        assert_eq!(sender.receive(Duration::ZERO).err(), Some(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_key_is_not_shown_even_if_a_server_repeats_a_part_of_it() {
        let sender = sender(&Arc::default(), "live_1_secret?bandwidthtest=true", |_| {});
        for said in ["live_1_secret?bandwidthtest=true", "live_1_secret"] {
            assert_eq!(sender.say(&io::Error::other(format!("{said} is not allowed"))), "••• is not allowed");
        }
    }

    #[test]
    fn a_key_that_was_entered_with_the_server_is_not_shown_either() {
        let mut sender = sender(&Arc::default(), "stream", |_| {});
        for (app, said, shown) in [
            ("live2/abc-1", "live2/abc-1 is not there, nor abc-1", "live2/••• is not there, nor •••"),
            ("app?token=abc-1", "app is not there: token=abc-1", "app is not there: •••"),
            ("app", "app is not there", "app is not there"),
        ] {
            sender.goal.address.app = app.into();
            assert_eq!(sender.say(&io::Error::other(said)), shown);
        }
    }

    #[test]
    #[ignore = "needs the internet"]
    fn only_a_server_that_is_who_it_says_is_talked_to() {
        let dial = |host: &str| dial(&Address { encrypted: true, host: host.into(), port: 443, app: "app".into() }, &Arc::default()).map(|_| ());
        // Nothing is sent but the greeting that begins every encrypted connection.
        dial("ingest.global-contribute.live-video.net").unwrap();
        for host in ["expired.badssl.com", "wrong.host.badssl.com", "self-signed.badssl.com"] {
            println!("{host}: {}", dial(host).unwrap_err());
        }
    }

    /// What has come, each `ago` in milliseconds: a key picture (true), another one, or a sound. Their times are
    /// when they came.
    fn came(sender: &mut Sender, all: &[(u64, Option<bool>)]) {
        let now = Instant::now();
        for (ago, what) in all {
            let packet = |clock: i64, key| umbercast_core::Packet { data: [].into(), time: (100_000 - *ago as i64) * clock / 1000, key };
            let item = what.map_or_else(|| Item::Sound(0, packet(48_000, true)), |key| Item::Picture(packet(90_000, key)));
            sender.late.push_back((now - Duration::from_millis(*ago), item));
        }
    }

    /// How long ago what comes next came, in milliseconds. Those that come at once.
    fn next(sender: &mut Sender) -> Vec<i64> {
        let ago = |item| match item {
            Item::Picture(p) => 100_000 - p.time / 90,
            Item::Sound(_, p) => 100_000 - p.time / 48,
            _ => -1,
        };
        std::iter::from_fn(|| sender.receive(Duration::ZERO).ok()).map(ago).collect()
    }

    fn set(what: &AtomicU64, millis: u64) {
        what.store(millis, Ordering::Relaxed);
    }

    const KEY: Option<bool> = Some(true);
    const NOT: Option<bool> = Some(false);

    #[test]
    fn a_delay_that_is_added_goes_back_to_an_old_key_picture() {
        let feed = Arc::new(Feed::default());
        let mut sender = sender(&feed, "key", |_| {});
        set(&sender.later.keep, 5000);
        came(&mut sender, &[(6500, KEY), (5900, KEY), (5890, None), (4900, KEY), (4000, NOT), (50, NOT)]);
        assert_eq!(next(&mut sender), [6500, 5900, 5890, 4900, 4000, 50], "all of it is due");
        assert!((6500..6700).contains(&sender.kept.load(Ordering::Relaxed)));
        set(&sender.later.delay, 5000);
        // The youngest that is old enough, and nothing after it before its time.
        assert_eq!(next(&mut sender), [5900]);
        assert!(sender.moved && (5900..6100).contains(&sender.delay.as_millis()));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(next(&mut sender), [5890]);
        feed.send(Item::Picture(umbercast_core::Packet { data: [].into(), time: 9_000_000, key: true }));
        assert!(next(&mut sender).is_empty(), "what is new waits");
    }

    #[test]
    fn without_enough_kept_it_waits_rather_than_show_too_much() {
        let mut sender = sender(&Arc::default(), "key", |_| {});
        set(&sender.later.keep, 5000);
        came(&mut sender, &[(900, NOT), (800, KEY), (10, NOT)]);
        assert_eq!(next(&mut sender).len(), 3);
        set(&sender.later.delay, 1000);
        assert!(next(&mut sender).is_empty(), "the key picture is not old enough yet");
        thread::sleep(Duration::from_millis(250));
        assert_eq!(next(&mut sender), [800]);
        assert_eq!(sender.delay, Duration::from_secs(1));
    }

    #[test]
    fn back_to_live_goes_on_at_the_next_key_picture() {
        let feed = Arc::new(Feed::default());
        let mut sender = sender(&feed, "key", |_| {});
        set(&sender.later.keep, 5000);
        set(&sender.later.delay, 5000);
        (sender.goal.delay, sender.delay) = (Duration::from_secs(5), Duration::from_secs(5));
        came(&mut sender, &[(5010, KEY), (4000, KEY), (100, KEY), (90, NOT)]);
        assert_eq!(next(&mut sender), [5010]);
        set(&sender.later.delay, 0);
        assert!(next(&mut sender).is_empty(), "the last key picture is old already");
        assert!(!sender.moved);
        let picture = |time, key| Item::Picture(umbercast_core::Packet { data: [].into(), time, key });
        feed.sound(0, &umbercast_core::Packet { data: [].into(), time: 48 * 100_010, key: true });
        feed.send(picture(90 * 100_000, true));
        feed.send(picture(90 * 100_033, false));
        assert_eq!(next(&mut sender), [0, -33]);
        assert!(sender.moved && sender.delay.is_zero());
        // What waited is gone, also for one that goes back again.
        assert_eq!(sender.late.len(), 2);
    }

    #[test]
    fn what_is_given_up_is_never_sent_not_even_what_the_encoder_still_had() {
        let feed = Arc::new(Feed::default());
        let mut sender = sender(&feed, "key", |_| {});
        set(&sender.later.keep, 5000);
        set(&sender.later.delay, 5000);
        (sender.goal.delay, sender.delay) = (Duration::from_secs(5), Duration::from_secs(5));
        came(&mut sender, &[(5010, KEY), (4000, KEY), (100, KEY), (90, NOT)]);
        assert_eq!(next(&mut sender), [5010]);
        // Filmed until now, which is what `came` counts back from.
        sender.later.given_up.store(moment(0, 90 * 100_000), Ordering::Relaxed);
        set(&sender.later.delay, 0);
        let picture = |time: i64, key| Item::Picture(umbercast_core::Packet { data: [].into(), time: 90 * time, key });
        feed.send(picture(99_990, true));
        feed.send(picture(100_010, false));
        assert!(next(&mut sender).is_empty() && !sender.moved, "one was filmed before, and the other needs it");
        assert_eq!(sender.kept.load(Ordering::Relaxed), 0, "nobody can go back to what is given up");
        feed.send(picture(100_020, true));
        feed.send(picture(100_030, false));
        assert_eq!(next(&mut sender), [-20, -30]);
        assert!(sender.moved && sender.delay.is_zero());
        // The delay comes back, and goes back to nothing older.
        thread::sleep(Duration::from_millis(60));
        set(&sender.later.delay, 50);
        assert_eq!(next(&mut sender), [-20, -30]);
    }

    #[test]
    fn a_stream_that_should_end_ends_at_once_when_what_waits_is_given_up() {
        let mut sender = sender(&Arc::default(), "key", |_| {});
        set(&sender.later.delay, 5000);
        (sender.goal.delay, sender.delay) = (Duration::from_secs(5), Duration::from_secs(5));
        came(&mut sender, &[(4000, KEY), (100, NOT)]);
        sender.leave.store(true, Ordering::Relaxed);
        sender.later.given_up.store(i64::MAX, Ordering::Relaxed);
        set(&sender.later.delay, 0);
        assert_eq!(sender.receive(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn back_to_live_before_it_began_keeps_the_formats() {
        use umbercast_core::{AudioFormat, Packet, VideoFormat};
        let feed = Arc::new(Feed::default());
        let mut sender = sender(&feed, "key", |_| {});
        set(&sender.later.delay, 5000);
        (sender.goal.delay, sender.delay) = (Duration::from_secs(5), Duration::from_secs(5));
        feed.video(VideoFormat { codec: Codec::H264, width: 2, height: 2, fps: 60, config: vec![1], bitrate: 0 });
        feed.audio(0, AudioFormat { name: String::new(), config: vec![1, 2], bitrate: 0 });
        assert!(next(&mut sender).is_empty());
        set(&sender.later.delay, 0);
        feed.sound(0, &Packet { data: [].into(), time: 48 * 100_010, key: true });
        feed.send(Item::Picture(Packet { data: [].into(), time: 90 * 100_000, key: true }));
        let item = sender.receive(Duration::ZERO).unwrap();
        // The picture, and the sound that came before it.
        assert_eq!(sender.cue.next(item).unwrap().into_iter().map(|(track, _)| track).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn nothing_is_kept_unless_somebody_wants_to_go_back() {
        let mut sender = sender(&Arc::default(), "key", |_| {});
        came(&mut sender, &[(20, KEY), (10, NOT)]);
        assert_eq!(next(&mut sender).len(), 2);
        assert!(sender.late.is_empty());
        // And no longer than somebody may want it: with the key picture before.
        set(&sender.later.keep, 5000);
        came(&mut sender, &[(60_000, KEY), (30_000, KEY), (5500, KEY), (10, NOT)]);
        next(&mut sender);
        assert_eq!(sender.late.len(), 2);
    }

    #[test]
    fn what_a_slow_connection_still_waits_with_is_not_sent_once_a_delay_is_added() {
        use umbercast_core::{AudioFormat, Packet, VideoFormat};
        const LARGE: usize = 500_000;
        let feed = Arc::new(Feed::default());
        feed.video(VideoFormat { codec: Codec::H264, width: 2, height: 2, fps: 60, config: vec![1], bitrate: 0 });
        feed.audio(0, AudioFormat { name: String::new(), config: vec![1, 2], bitrate: 0 });
        let (tell, told) = std::sync::mpsc::channel();
        let sender = sender(&feed, "key", move |mut client| {
            greet(&mut client);
            agree(&mut client);
            let (mut some, mut all) = (vec![0; LARGE], 0);
            while let Ok(n @ 1..) = client.read(&mut some) {
                all += n;
                thread::sleep(Duration::from_millis(50) * n as u32 / LARGE as u32);
            }
            tell.send(all).unwrap();
        });
        let (later, status, stop) = (sender.later.clone(), sender.status.clone(), sender.stop.clone());
        set(&later.keep, 9000);
        let worker = thread::spawn(move || sender.run());
        let mut n = 0;
        let mut both = |long: usize| {
            feed.sound(0, &Packet { data: [1].into(), time: n * 960, key: true });
            feed.send(Item::Picture(Packet { data: vec![1; long].into(), time: n * 1800, key: long == 1 }));
            n += 1;
        };
        while status.lock().unwrap().phase != Phase::On {
            both(1);
            thread::sleep(Duration::from_millis(20));
        }
        (0..60).for_each(|_| both(LARGE));
        thread::sleep(Duration::from_millis(300));
        // More than there is: nothing is due for a long time.
        set(&later.delay, 9000);
        thread::sleep(Duration::from_millis(3500));
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        let sent = told.recv().unwrap() / LARGE;
        assert!((1..45).contains(&sent), "{sent} of 60");
    }

    #[test]
    fn over_both_jumps_the_times_only_go_forward() {
        use umbercast_core::{AudioFormat, Packet, VideoFormat};
        let feed = Arc::new(Feed::default());
        feed.video(VideoFormat { codec: Codec::H264, width: 2, height: 2, fps: 60, config: vec![1], bitrate: 0 });
        feed.audio(0, AudioFormat { name: String::new(), config: vec![1, 2], bitrate: 0 });
        let (tell, told) = std::sync::mpsc::channel();
        let mut sender = sender(&feed, "key", move |mut client| {
            greet(&mut client);
            agree(&mut client);
            let mut all = Vec::new();
            _ = client.read_to_end(&mut all);
            tell.send(all).unwrap();
        });
        // Or a jump would take a second, as long as what is left out.
        sender.goal.encoding.fps = 60;
        let (later, status, stop) = (sender.later.clone(), sender.status.clone(), sender.stop.clone());
        set(&later.keep, 1000);
        let worker = thread::spawn(move || sender.run());
        // A picture and a sound every 10 ms that carry their number, a key picture every 200.
        let begun = Instant::now();
        for n in 0..400u32 {
            match n {
                200 => set(&later.delay, 1000),
                320 => set(&later.delay, 0),
                _ => {}
            }
            feed.sound(0, &Packet { data: n.to_be_bytes().into(), time: i64::from(n) * 480, key: true });
            feed.send(Item::Picture(Packet { data: n.to_be_bytes().into(), time: i64::from(n) * 900, key: n % 20 == 0 }));
            thread::sleep((begun + Duration::from_millis(10) * (n + 1)).saturating_duration_since(Instant::now()));
        }
        assert_eq!(status.lock().unwrap().phase, Phase::On);
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        // Each message has a head of twelve bytes, and none is long enough for a second one.
        let (all, mut at) = (told.recv().unwrap(), 0);
        let mut sent: [Vec<(u32, u32)>; 2] = Default::default();
        while at + 12 <= all.len() {
            let number = |from: usize| u32::from_be_bytes([0, all[from], all[from + 1], all[from + 2]]);
            let (time, long, kind) = (number(at + 1), number(at + 4) as usize, all[at + 7]);
            let body = &all[at + 12..at + 12 + long];
            // Not what comes before the first of them, which says what they are.
            if let (8 | 9, 1) = (kind, body[1]) {
                sent[usize::from(kind == 8)].push((time, u32::from_be_bytes(*body.last_chunk().unwrap())));
            }
            at += 12 + long;
        }
        let jumps = |all: &[(u32, u32)]| all.windows(2).filter(|two| two[1].1 != two[0].1 + 1).map(|two| (two[0].1, two[1].1)).collect::<Vec<_>>();
        for all in &sent {
            assert!(all.windows(2).all(|two| two[1].0 > two[0].0), "{all:?}");
        }
        let [(live, back), (late, on)] = jumps(&sent[0])[..] else { panic!("{:?}", jumps(&sent[0])) };
        println!("{live} back to {back}, {late} on to {on}");
        assert!((195..215).contains(&live) && back % 20 == 0 && (live - 130..=live - 90).contains(&back));
        assert!(late < 240 && on % 20 == 0 && (320..=360).contains(&on));
        // Picture and sound stay together: both are moved by the same.
        let by = |all: &[(u32, u32)]| {
            let mut by: Vec<i64> = all.iter().map(|(time, n)| i64::from(*time) - i64::from(*n) * 10).collect();
            by.dedup();
            by
        };
        assert_eq!((by(&sent[0]).len(), by(&sent[0])), (3, by(&sent[1])));
    }
}
