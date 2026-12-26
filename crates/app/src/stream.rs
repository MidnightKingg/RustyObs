//! A stream: a thread for each platform it goes to. One that is slow or gone does not disturb the others.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use native_tls::{HandshakeError, TlsConnector};
use rusty_core::rtmp::{Address, Kind, Publisher};
use rusty_core::{Codec, flv};
use rusty_win::encode::Settings;

use crate::feed::{Cue, Feed, Item, millis, since};
use crate::reel::{Kit, Phase, Told, tell};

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
    /// By how much viewers see everything later.
    pub delay: Duration,
}

pub struct Channel {
    pub id: u64,
    pub status: Told,
    stop: Arc<AtomicBool>,
    leave: Arc<AtomicBool>,
}

pub struct Broadcast {
    kit: Kit,
    pub channels: Vec<Channel>,
    pub since: Instant,
    /// Since when it only sends what viewers have not seen yet.
    pub leaving: Option<Instant>,
    /// By how much viewers see everything later.
    pub delay: Duration,
}

impl Broadcast {
    pub fn start(kit: Kit, goals: Vec<Goal>) -> Self {
        let delay = goals.iter().map(|g| g.delay).max().unwrap_or_default();
        let mut this = Self { kit, channels: Vec::new(), since: Instant::now(), leaving: None, delay };
        goals.into_iter().for_each(|goal| this.add(goal));
        this
    }

    /// Goes to one more, or tries again one that had ended.
    pub fn add(&mut self, mut goal: Goal) {
        self.remove(goal.id);
        let (status, stop, leave): (Told, Arc<AtomicBool>, Arc<AtomicBool>) = Default::default();
        tell(&status, |s| s.phase = Phase::Starting);
        self.channels.push(Channel { id: goal.id, status: status.clone(), stop: stop.clone(), leave: leave.clone() });
        let kit = self.kit.clone();
        thread::spawn(move || {
            let door = goal.door.clone();
            let ready = door.as_ref().map_or(Ok(None), |door| door.open().map(Some)).and_then(|way| {
                way.into_iter().for_each(|way| (goal.address, goal.key) = way);
                if stop.load(Ordering::Relaxed) { Err(String::new()) } else { kit.reel(&goal.encoding, 1 << goal.track) }
            });
            match ready {
                Ok((reel, items)) => Sender { items, feed: reel.feed.clone(), goal, status, stop, leave, cue: Cue::default(), late: VecDeque::new() }.run(),
                Err(why) => tell(&status, |s| (s.phase, s.trouble) = (Phase::Off, Some(why).filter(|why| !why.is_empty()))),
            }
            door.iter().for_each(|door| door.close());
        });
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
    goal: Goal,
    status: Told,
    stop: Arc<AtomicBool>,
    /// Nothing new is sent any more.
    leave: Arc<AtomicBool>,
    cue: Cue,
    /// What waits because of the delay, and since when.
    late: VecDeque<(Instant, Item)>,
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
            }
        };
        tell(&self.status, |s| (s.phase, s.since, s.trouble) = (Phase::Off, None, trouble));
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
        let parts = [self.goal.key.as_str(), secret].into_iter().filter(|part| !part.is_empty());
        parts.fold(e.to_string(), |text, part| text.replace(part, "•••"))
    }

    fn connect(&self) -> io::Result<Publisher<Box<dyn Both>>> {
        Publisher::open(dial(&self.goal.address, &self.stop)?, &self.goal.address, &self.goal.key, self.goal.encoding.codec, PATIENCE)
    }

    /// The next that comes, when it is its time.
    fn receive(&mut self, patience: Duration) -> Result<Item, RecvTimeoutError> {
        let (until, delay) = (Instant::now() + patience, self.goal.delay);
        if delay.is_zero() {
            return if self.leave.load(Ordering::Relaxed) { Err(RecvTimeoutError::Disconnected) } else { self.items.recv_timeout(patience) };
        }
        loop {
            let ended = self.take_in();
            let now = Instant::now();
            let wait = self.late.front().map(|(came, _)| (*came + delay).saturating_duration_since(now));
            match wait {
                Some(Duration::ZERO) => return self.late.pop_front().map(|(_, item)| item).ok_or(RecvTimeoutError::Timeout),
                None if ended => return Err(RecvTimeoutError::Disconnected),
                _ if now >= until => return Err(RecvTimeoutError::Timeout),
                _ => thread::sleep(wait.unwrap_or(patience).min(until - now).min(Duration::from_millis(5))),
            }
        }
    }

    /// Lets what has come wait for its time. Returns whether nothing comes any more.
    fn take_in(&mut self) -> bool {
        loop {
            if self.leave.load(Ordering::Relaxed) {
                return true;
            }
            match self.items.try_recv() {
                Ok(item) => self.late.push_back((Instant::now(), item)),
                Err(e) => return e == TryRecvError::Disconnected,
            }
        }
    }

    /// With a delay there is nothing to send at first, and no platform waits for long. It connects a moment
    /// before.
    fn gather(&mut self) {
        let before = Duration::from_secs(2);
        while self.goal.delay > before && !self.stopped() && !self.take_in() && self.late.front().is_none_or(|(came, _)| came.elapsed() + before < self.goal.delay) {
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

    fn send_all(&mut self, to: &mut Publisher<Box<dyn Both>>) -> Result<(), End> {
        // What came while it connected is old.
        while let Ok(item) = self.receive(Duration::ZERO) {
            self.cue.next(item).map_err(End::Failed)?;
        }
        self.cue.again();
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
                for (track, p) in self.cue.next(item).map_err(End::Failed)? {
                    let time = millis(track, since(track, p.time, self.cue.start.unwrap_or(p.time))) as u32;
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
                tell(&self.status, |s| (s.bytes, s.sent) = (s.bytes + tag.body.len() as u64, s.sent + u64::from(kind == Kind::Video)));
            }
            // What could not be sent yet waits longer still.
            let waits = pictures.back().filter(|_| !all).map_or(0, |last| last.time - pictures[0].time);
            let behind = begun.elapsed() + Duration::from_millis(waits.into());
            tell(&self.status, |s| s.behind = s.behind.max(behind));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Feed;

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
        Sender { items: feed.listen(1), feed: feed.clone(), goal: Goal { id: 1, encoding: Settings::default(), address, key: key.into(), door: None, track: 0, delay: Duration::ZERO }, status: Told::default(), stop: Arc::default(), leave: Arc::default(), cue: Cue::default(), late: VecDeque::new() }
    }

    fn greet(client: &mut TcpStream) {
        let mut greeting = [0; 1537];
        client.read_exact(&mut greeting).unwrap();
        client.write_all(&[&greeting[..], &greeting[1..]].concat()).unwrap();
        client.read_exact(&mut greeting[1..]).unwrap();
    }

    /// All answers at once: it does not look at what is asked.
    fn agree(client: &mut TcpStream) {
        use rusty_core::amf::{Value, write_all};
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
        (0..10_000).for_each(|n| feed.sound(0, &rusty_core::Packet { data: [].into(), time: n, key: true }));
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
        use rusty_core::{AudioFormat, Packet, VideoFormat};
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
        sender.goal.delay = Duration::from_millis(300);
        let begun = Instant::now();
        (0..3).for_each(|n| feed.send(Item::Picture(rusty_core::Packet { data: [].into(), time: n, key: true })));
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
    #[ignore = "needs the internet"]
    fn only_a_server_that_is_who_it_says_is_talked_to() {
        let dial = |host: &str| dial(&Address { encrypted: true, host: host.into(), port: 443, app: "app".into() }, &Arc::default()).map(|_| ());
        // Nothing is sent but the greeting that begins every encrypted connection.
        dial("ingest.global-contribute.live-video.net").unwrap();
        for host in ["expired.badssl.com", "wrong.host.badssl.com", "self-signed.badssl.com"] {
            println!("{host}: {}", dial(host).unwrap_err());
        }
    }
}
