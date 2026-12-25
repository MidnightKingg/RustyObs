//! What an encoder makes, handed to everyone who wants it.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use rusty_core::{AudioFormat, PICTURE_CLOCK, Packet, RATE, VideoFormat};

/// How many wait for a listener at most: a good minute. One that is slower would fill the memory.
const MOST: usize = 8192;

/// Times are on the one clock: a picture's in `PICTURE_CLOCK`, a sound's in samples.
#[derive(Clone, Debug)]
pub enum Item {
    Formats(VideoFormat, AudioFormat),
    Picture(Packet),
    Sound(Packet),
    /// An encoder gave up, and why.
    Failed(String),
}

#[derive(Default)]
struct Inner {
    video: Option<VideoFormat>,
    audio: Option<AudioFormat>,
    told: bool,
    failed: bool,
    listeners: Vec<SyncSender<Item>>,
}

/// One encoder's pictures, and the sound that goes with them.
#[derive(Default)]
pub struct Feed(Mutex<Inner>);

impl Feed {
    /// What comes from now on. It ends early for one that takes nothing for too long.
    pub fn listen(&self) -> Receiver<Item> {
        let (tell, told) = sync_channel(MOST);
        let mut inner = self.0.lock().unwrap();
        if let (Some(video), Some(audio)) = (&inner.video, &inner.audio) {
            _ = tell.try_send(Item::Formats(video.clone(), audio.clone()));
        }
        inner.listeners.push(tell);
        told
    }

    pub fn video(&self, format: VideoFormat) {
        let mut inner = self.0.lock().unwrap();
        inner.video = Some(format);
        inner.tell_formats();
    }

    pub fn audio(&self, format: AudioFormat) {
        let mut inner = self.0.lock().unwrap();
        inner.audio = Some(format);
        inner.tell_formats();
    }

    /// Not for long: if it does not come, whoever listens hears why.
    pub fn wait_for_audio(&self) {
        for _ in 0..400 {
            if self.0.lock().unwrap().audio.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn send(&self, item: Item) {
        let mut inner = self.0.lock().unwrap();
        inner.failed |= matches!(item, Item::Failed(_));
        inner.tell(&item);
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
    fn tell(&mut self, item: &Item) {
        self.listeners.retain(|l| l.try_send(item.clone()).is_ok());
    }

    /// Both are told together, once: nobody can begin with one alone.
    fn tell_formats(&mut self) {
        if let (false, Some(video), Some(audio)) = (self.told, &self.video, &self.audio) {
            self.told = true;
            let item = Item::Formats(video.clone(), audio.clone());
            self.tell(&item);
        }
    }
}

/// Where a recording or a stream began: at its first picture. Counts the times from there.
#[derive(Clone, Copy)]
pub struct Start(i64);

impl Start {
    pub fn at(picture: &Packet) -> Self {
        Self(picture.time)
    }

    pub fn picture(self, packet: Packet) -> Packet {
        Packet { time: packet.time - self.0, ..packet }
    }

    /// Nothing if it was over before the first picture.
    pub fn sound(self, packet: Packet) -> Option<Packet> {
        let time = packet.time - self.0 * i64::from(RATE) / i64::from(PICTURE_CLOCK);
        (time >= 0).then_some(Packet { time, ..packet })
    }
}

/// Turns what comes from a feed into what a file or a stream begins with: nothing before the first picture
/// that needs no other, and times that count from it.
#[derive(Default)]
pub struct Cue {
    pub formats: Option<(VideoFormat, AudioFormat)>,
    start: Option<Start>,
    /// Sound that came before the picture it belongs to.
    early: Vec<Packet>,
}

pub enum Ready {
    Picture(Packet),
    Sound(Packet),
}

impl Cue {
    pub fn began(&self) -> bool {
        self.start.is_some()
    }

    /// Begins anew, at a later picture.
    pub fn again(&mut self) {
        (self.start, self.early) = (None, Vec::new());
    }

    pub fn next(&mut self, item: Item) -> std::result::Result<Vec<Ready>, String> {
        Ok(match item {
            Item::Failed(why) => return Err(why),
            Item::Formats(video, audio) => {
                self.formats = Some((video, audio));
                Vec::new()
            }
            Item::Sound(packet) => match self.start {
                Some(start) => start.sound(packet).into_iter().map(Ready::Sound).collect(),
                None => {
                    // Four seconds are more than any encoder needs for its first picture.
                    if self.early.len() > 200 {
                        self.early.remove(0);
                    }
                    self.early.push(packet);
                    Vec::new()
                }
            },
            Item::Picture(packet) => {
                if self.start.is_none() && (!packet.key || self.formats.is_none()) {
                    return Ok(Vec::new());
                }
                let start = *self.start.get_or_insert(Start::at(&packet));
                let sounds = self.early.drain(..).filter_map(|s| start.sound(s)).map(Ready::Sound);
                std::iter::once(Ready::Picture(start.picture(packet))).chain(sounds).collect()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_core::Codec;

    fn packet(time: i64, key: bool) -> Packet {
        Packet { data: [].into(), time, key }
    }

    #[test]
    fn one_that_takes_nothing_does_not_fill_the_memory() {
        let feed = Feed::default();
        let (idle, busy) = (feed.listen(), feed.listen());
        for time in 0..MOST as i64 + 10 {
            feed.send(Item::Sound(packet(time, true)));
            assert!(busy.try_recv().is_ok());
        }
        assert_eq!(idle.iter().count(), MOST, "it gets what it was sent up to then, and then the end");
    }

    #[test]
    fn it_begins_with_a_picture_that_needs_no_other() {
        let video = VideoFormat { codec: Codec::H264, width: 2, height: 2, fps: 30, config: vec![], bitrate: 0 };
        let audio = AudioFormat { config: vec![], bitrate: 0 };
        let feed = Feed::default();
        feed.video(video);
        let early = feed.listen();
        feed.audio(audio);
        for item in [
            Item::Sound(packet(47_000, true)),
            Item::Sound(packet(48_100, true)),
            Item::Picture(packet(87_000, false)),
            Item::Picture(packet(90_000, true)),
            Item::Sound(packet(49_124, true)),
            Item::Picture(packet(93_000, false)),
        ] {
            feed.send(item);
        }
        feed.close();
        let mut cue = Cue::default();
        let ready: Vec<(char, i64)> = early
            .iter()
            .flat_map(|item| cue.next(item).unwrap())
            .map(|r| match r {
                Ready::Picture(p) => ('p', p.time),
                Ready::Sound(p) => ('s', p.time),
            })
            .collect();
        assert_eq!(ready, [('p', 0), ('s', 100), ('s', 1124), ('p', 3000)]);
    }
}
