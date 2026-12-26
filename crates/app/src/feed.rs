//! What an encoder makes, handed to everyone who wants it.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use umbercast_core::{AudioFormat, PICTURE_CLOCK, Packet, RATE, TRACKS, VideoFormat};
use umbercast_win::clock::SECOND;

/// How many wait for a listener at most: a good minute, less with many tracks. One that is slower would
/// fill the memory.
const MOST: usize = 8192;
/// How long sound waits for the first picture: longer than any encoder needs for it.
const EARLY: i64 = RATE as i64 * 5;
/// How long a picture or a sound waits for the others that belong before it.
const LONGEST: i64 = SECOND * 5;

/// Times are on the one clock: a picture's in `PICTURE_CLOCK`, a sound's in samples.
#[derive(Clone, Debug)]
pub enum Item {
    /// Of the pictures, and of the tracks that were asked for.
    Formats(VideoFormat, Vec<AudioFormat>),
    Picture(Packet),
    /// Which of the tracks that were asked for, and a piece of it.
    Sound(usize, Packet),
    /// An encoder gave up, and why.
    Failed(String),
}

struct Listener {
    /// A bit for each track that it wants.
    tracks: u8,
    told: bool,
    tell: SyncSender<Item>,
}

#[derive(Default)]
struct Inner {
    video: Option<VideoFormat>,
    audio: [Option<AudioFormat>; TRACKS],
    failed: bool,
    listeners: Vec<Listener>,
}

/// One encoder's pictures, and the sounds that go with them.
#[derive(Default)]
pub struct Feed(Mutex<Inner>);

impl Feed {
    /// What comes from now on, with the sound of these tracks. It ends early for one that takes nothing for
    /// too long.
    pub fn listen(&self, tracks: u8) -> Receiver<Item> {
        let (tell, told) = sync_channel(MOST);
        let mut inner = self.0.lock().unwrap();
        inner.listeners.push(Listener { tracks, told: false, tell });
        inner.tell_formats();
        told
    }

    pub fn wants(&self, track: usize) -> bool {
        self.0.lock().unwrap().listeners.iter().any(|l| l.tracks >> track & 1 == 1)
    }

    pub fn video(&self, format: VideoFormat) {
        let mut inner = self.0.lock().unwrap();
        inner.video = Some(format);
        inner.tell_formats();
    }

    pub fn audio(&self, track: usize, format: AudioFormat) {
        let mut inner = self.0.lock().unwrap();
        inner.audio[track] = Some(format);
        inner.tell_formats();
    }

    /// Not for long: if it does not come, whoever listens hears why.
    pub fn wait_for_audio(&self, tracks: u8) {
        for _ in 0..400 {
            if self.0.lock().unwrap().formats(tracks).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn send(&self, item: Item) {
        let mut inner = self.0.lock().unwrap();
        inner.failed |= matches!(item, Item::Failed(_));
        inner.listeners.retain(|l| l.tell.try_send(item.clone()).is_ok());
    }

    pub fn sound(&self, track: usize, packet: &Packet) {
        self.0.lock().unwrap().listeners.retain(|l| {
            let before = l.tracks & ((1 << track) - 1);
            l.tracks >> track & 1 == 0 || l.tell.try_send(Item::Sound(before.count_ones() as usize, packet.clone())).is_ok()
        });
    }

    /// Nothing comes any more, though somebody waits.
    pub fn failed(&self) -> bool {
        self.0.lock().unwrap().failed
    }

    /// Nothing more comes: whoever listens hears that it is over.
    pub fn close(&self) {
        self.0.lock().unwrap().listeners.clear();
    }
}

impl Inner {
    /// Of these tracks, if all are known.
    fn formats(&self, tracks: u8) -> Option<Vec<AudioFormat>> {
        (0..TRACKS).filter(|t| tracks >> t & 1 == 1).map(|t| self.audio[t].clone()).collect()
    }

    /// All are told together, once: nobody can begin with some of them.
    fn tell_formats(&mut self) {
        let Some(video) = self.video.clone() else { return };
        let mut listeners = std::mem::take(&mut self.listeners);
        listeners.retain_mut(|l| {
            let Some(audio) = self.formats(l.tracks).filter(|_| !l.told) else { return true };
            l.told = true;
            l.tell.try_send(Item::Formats(video.clone(), audio)).is_ok()
        });
        self.listeners = listeners;
    }
}

/// How many units a second the times of a track have. Track 0 has the pictures, those after it the sounds.
fn clock(track: usize) -> i64 {
    i64::from(if track == 0 { PICTURE_CLOCK } else { RATE })
}

/// When something in a track is, on the one clock.
pub fn moment(track: usize, time: i64) -> i64 {
    time * SECOND / clock(track)
}

/// The time of something in a track, counted from the picture at `start`. Less than 0 is before it.
pub fn since(track: usize, time: i64, start: i64) -> i64 {
    time - start * clock(track) / clock(0)
}

/// The same in milliseconds.
pub fn millis(track: usize, time: i64) -> i64 {
    time * 1000 / clock(track)
}

/// Turns what comes from a feed into what a file or a stream begins with: nothing before the first picture
/// that needs no other.
#[derive(Default)]
pub struct Cue {
    pub formats: Option<(VideoFormat, Vec<AudioFormat>)>,
    /// The time of the picture it began with.
    pub start: Option<i64>,
    /// Sound that came before the picture it belongs to.
    early: VecDeque<(usize, Packet)>,
}

impl Cue {
    /// Begins anew, at a later picture.
    pub fn again(&mut self) {
        (self.start, self.early) = (None, VecDeque::new());
    }

    /// Of which tracks what is.
    pub fn next(&mut self, item: Item) -> Result<Vec<(usize, Packet)>, String> {
        let fits = |start: i64, (track, packet): &(usize, Packet)| since(*track, packet.time, start) >= 0;
        Ok(match item {
            Item::Failed(why) => return Err(why),
            Item::Formats(video, audio) => {
                self.formats = Some((video, audio));
                Vec::new()
            }
            Item::Sound(track, packet) => {
                let one = (track + 1, packet);
                let Some(start) = self.start else {
                    while self.early.front().is_some_and(|(_, first)| one.1.time - first.time > EARLY) {
                        self.early.pop_front();
                    }
                    self.early.push_back(one);
                    return Ok(Vec::new());
                };
                Some(one).filter(|one| fits(start, one)).into_iter().collect()
            }
            Item::Picture(packet) => {
                if self.start.is_none() && (!packet.key || self.formats.is_none()) {
                    return Ok(Vec::new());
                }
                let start = *self.start.get_or_insert(packet.time);
                std::iter::once((0, packet)).chain(self.early.drain(..).filter(|one| fits(start, one))).collect()
            }
        })
    }
}

/// Puts what is in several tracks into the order of its times. The encoders take different times for it.
#[derive(Default)]
pub struct Order(Vec<VecDeque<Packet>>);

impl Order {
    pub fn push(&mut self, tracks: usize, track: usize, packet: Packet) {
        self.0.resize_with(tracks.max(track + 1), VecDeque::new);
        self.0[track].push_back(packet);
    }

    /// The next, once nothing before it can come, or if the others are far too late. With `last`, no others
    /// come.
    pub fn next(&mut self, last: bool) -> Option<(usize, Packet)> {
        let ends = |end: fn(&VecDeque<Packet>) -> Option<&Packet>| self.0.iter().enumerate().filter_map(move |(track, all)| Some((moment(track, end(all)?.time), track)));
        let (first, track) = ends(VecDeque::front).min()?;
        let (latest, _) = ends(VecDeque::back).max()?;
        if !last && latest - first <= LONGEST && self.0.iter().any(VecDeque::is_empty) {
            return None;
        }
        Some((track, self.0[track].pop_front()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbercast_core::Codec;

    fn packet(time: i64, key: bool) -> Packet {
        Packet { data: [].into(), time, key }
    }

    fn audio(name: &str) -> AudioFormat {
        AudioFormat { name: name.into(), config: vec![], bitrate: 0 }
    }

    fn video() -> VideoFormat {
        VideoFormat { codec: Codec::H264, width: 2, height: 2, fps: 30, config: vec![], bitrate: 0 }
    }

    #[test]
    fn one_that_takes_nothing_does_not_fill_the_memory() {
        let feed = Feed::default();
        let (idle, busy) = (feed.listen(1), feed.listen(1));
        for time in 0..MOST as i64 + 10 {
            feed.sound(0, &packet(time, true));
            assert!(busy.try_recv().is_ok());
        }
        assert_eq!(idle.iter().count(), MOST, "it gets what it was sent up to then, and then the end");
    }

    #[test]
    fn it_begins_with_a_picture_that_needs_no_other() {
        let feed = Feed::default();
        feed.video(video());
        let early = feed.listen(1);
        feed.audio(0, audio(""));
        feed.sound(0, &packet(47_000, true));
        feed.sound(0, &packet(48_100, true));
        feed.send(Item::Picture(packet(87_000, false)));
        feed.send(Item::Picture(packet(90_000, true)));
        feed.sound(0, &packet(49_124, true));
        feed.send(Item::Picture(packet(93_000, false)));
        feed.close();
        let mut cue = Cue::default();
        let ready: Vec<(usize, i64)> = early.iter().flat_map(|item| cue.next(item).unwrap()).map(|(track, p)| (track, since(track, p.time, 90_000))).collect();
        assert_eq!((ready, cue.start), (vec![(0, 0), (1, 100), (1, 1124), (0, 3000)], Some(90_000)));
    }

    #[test]
    fn each_gets_the_tracks_it_asked_for() {
        let feed = Feed::default();
        let (two, one) = (feed.listen(0b100_010), feed.listen(0b10));
        assert_eq!((0..TRACKS).filter(|t| feed.wants(*t)).collect::<Vec<_>>(), [1, 5]);
        feed.video(video());
        feed.audio(1, audio("Voice"));
        // The second has all it wants, the first does not yet.
        assert!(matches!(one.try_recv(), Ok(Item::Formats(..))) && two.try_recv().is_err());
        feed.audio(5, audio("Music"));
        let Ok(Item::Formats(_, formats)) = two.try_recv() else { panic!("no formats") };
        assert_eq!(formats.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Voice", "Music"]);
        assert!(one.try_recv().is_err(), "said once");
        for track in [0, 1, 5] {
            feed.sound(track, &packet(0, true));
        }
        let got = |from: &Receiver<Item>| from.try_iter().map(|i| if let Item::Sound(track, _) = i { track } else { 9 }).collect::<Vec<_>>();
        assert_eq!((got(&two), got(&one)), (vec![0, 1], vec![0]));
        // Who comes later is told at once.
        assert!(matches!(feed.listen(0b10).try_recv(), Ok(Item::Formats(..))));
    }

    #[test]
    fn all_tracks_come_in_the_order_of_their_times() {
        let mut order = Order::default();
        let next = |order: &mut Order, last| std::iter::from_fn(|| order.next(last)).map(|(track, p)| (track, p.time)).collect::<Vec<_>>();
        for (track, time) in [(1, 0), (1, 1024), (1, 2048), (0, 0), (0, 3000)] {
            order.push(3, track, packet(time, true));
        }
        assert!(next(&mut order, false).is_empty(), "nobody knows about the third yet");
        order.push(3, 2, packet(0, true));
        order.push(3, 2, packet(1024, true));
        assert_eq!(next(&mut order, false), [(0, 0), (1, 0), (2, 0), (1, 1024), (2, 1024)]);
        assert_eq!(next(&mut order, true), [(0, 3000), (1, 2048)]);
        // One that says nothing does not hold the others for ever.
        (0..400).for_each(|n| order.push(3, 0, packet(n * 3000, true)));
        assert_eq!(next(&mut order, false).len(), 400 - 151);
    }
}
