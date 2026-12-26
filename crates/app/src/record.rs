//! A recording: a thread that begins it, writes it, and ends it. And the replay buffer, which keeps the
//! last moments in memory and writes them when it is asked to.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use umbercast_core::{AudioFormat, Codec, PICTURE_CLOCK, Packet, TRACKS, VideoFormat};
use umbercast_win::aac::PACKET;
use umbercast_win::clock::{SECOND, now};

use crate::feed::{Cue, Item, Order, millis, moment, since};
use crate::film::{Film, Take};
use crate::reel::{Kit, Phase, Told, tell};
use crate::settings::{By, Naming, Replays};

/// How long what was encoded before the end may take to come: from an encoder that is at work for others
/// too, and from one that has nothing else to do.
const PATIENCE: Duration = Duration::from_secs(2);
const ALONE: Duration = Duration::from_secs(30);

type Formats = (VideoFormat, Vec<AudioFormat>);

/// A packet of sound in which all is silent: AAC-LC, left and right.
const SILENT: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];

pub struct Recording {
    pub status: Told,
    wishes: Arc<Wishes>,
    worker: Option<JoinHandle<()>>,
    /// Whether its files can have chapters.
    pub chapters: bool,
}

/// What the user wants of a recording that runs. Times are on the one clock.
#[derive(Default)]
struct Wishes {
    stop: AtomicBool,
    /// Another file, from the next key picture on.
    split: AtomicBool,
    /// There should be a key picture now.
    key: AtomicBool,
    /// From when to when nothing is recorded. The last may still go on.
    pauses: Mutex<VecDeque<(i64, Option<i64>)>>,
    marks: Mutex<VecDeque<i64>>,
    files: Mutex<Vec<PathBuf>>,
}

impl Recording {
    pub fn start(kit: Kit, take: Take, folder: &Path) -> Self {
        let (status, wishes): (Told, Arc<Wishes>) = Default::default();
        tell(&status, |s| s.phase = Phase::Starting);
        let (file, made) = free_file(folder, &take.name("", ""), take.file.ending(), &take.naming);
        wishes.files.lock().unwrap().push(file.clone());
        let chapters = take.through.is_none();
        let (folder, told, mine) = (folder.to_owned(), status.clone(), wishes.clone());
        let worker = thread::spawn(move || {
            let ended = made.map_err(cannot).and_then(|empty| record(&kit, &take, &folder, (file, empty), &told, &mine));
            tell(&told, |s| (s.phase, s.paused, s.trouble) = (Phase::Off, None, ended.err()));
        });
        Self { status, wishes, worker: Some(worker), chapters }
    }

    /// The one it writes, or wrote last.
    pub fn file(&self) -> PathBuf {
        self.files().pop().unwrap_or_default()
    }

    pub fn files(&self) -> Vec<PathBuf> {
        self.wishes.files.lock().unwrap().clone()
    }

    /// The file is whole when its phase is `Off`.
    pub fn stop(&self) {
        self.wishes.stop.store(true, Ordering::Relaxed);
        tell(&self.status, |s| s.phase = if s.phase == Phase::Off { Phase::Off } else { Phase::Stopping });
    }

    /// Leaves out what comes from now on, or goes on.
    pub fn pause(&self, pause: bool) {
        let mut pauses = self.wishes.pauses.lock().unwrap();
        tell(&self.status, |s| match s.paused {
            None if pause && s.phase == Phase::On => {
                s.paused = Some(Instant::now());
                pauses.push_back((now(), None));
            }
            Some(at) if !pause => {
                (s.paused, s.since) = (None, s.since.map(|since| since + at.elapsed()));
                // The key picture that is asked for may have a time a moment ago.
                pauses.iter_mut().rev().take(1).for_each(|(from, to)| *to = Some((*from).max(now() - SECOND / 10)));
                self.wishes.key.store(true, Ordering::Relaxed);
            }
            _ => {}
        });
    }

    pub fn phase(&self) -> Phase {
        self.status.lock().unwrap().phase
    }

    pub fn paused(&self) -> bool {
        self.status.lock().unwrap().paused.is_some()
    }

    /// Goes on in another file.
    pub fn split(&self) {
        self.wishes.split.store(true, Ordering::Relaxed);
        self.wishes.key.store(true, Ordering::Relaxed);
    }

    /// Sets a mark at this moment, which players can jump to.
    pub fn mark(&self) {
        self.wishes.marks.lock().unwrap().push_back(now());
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

/// A new file in `folder`. Made at once, so that nobody else takes the name.
pub fn free_file(folder: &Path, name: &str, ending: &str, naming: &Naming) -> (PathBuf, io::Result<File>) {
    let mut path = folder.join(format!("{name}.{ending}"));
    let mut made = std::fs::create_dir_all(folder).and_then(|()| File::create_new(&path));
    for n in 2.. {
        if !made.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists) {
            break;
        }
        path = folder.join(format!("{}.{ending}", naming.tidy(&format!("{name} ({n})"))));
        made = File::create_new(&path);
    }
    (path, made)
}

fn cannot(e: io::Error) -> String {
    format!("The recording cannot be written: {e}")
}

fn record(kit: &Kit, take: &Take, folder: &Path, first: (PathBuf, File), status: &Told, wishes: &Wishes) -> Result<(), String> {
    let (reel, items) = match kit.reel(&take.encoding, take.tracks) {
        Ok(both) => both,
        Err(why) => {
            let (path, empty) = first;
            drop(empty);
            _ = std::fs::remove_file(path);
            return Err(why);
        }
    };
    // Of an encoder that was there before, only what is lost from now on.
    let (all_lost, before) = (reel.lost.clone(), reel.lost.load(Ordering::Relaxed));
    let (mut cue, mut order) = (Cue::default(), Order::default());
    let mut writer = Writer { take, folder, status, wishes, first: Some(first), film: None, start: 0, end: 0, joins: Default::default(), asked: false, chapters: 0, closing: Vec::new(), written: 0 };
    let (mut ended, mut end) = (Ok(()), None);
    let (mut reel, mut leaving) = (Some(reel), None);
    loop {
        if wishes.stop.load(Ordering::Relaxed) && end.is_none() {
            end = Some(End { at: now(), since: Instant::now(), picture: false, sounds: 0 });
        }
        if wishes.key.swap(false, Ordering::Relaxed) {
            reel.iter().for_each(|r| r.key());
        }
        if let Some(end) = &end {
            let sounds = end.sounds.count_ones() == take.tracks.count_ones();
            if end.picture && sounds || end.since.elapsed() > PATIENCE + ALONE {
                break;
            }
            if (sounds || end.since.elapsed() > PATIENCE)
                && let Some(reel) = reel.take()
            {
                // An encoder that is here for nobody else hands out what it still has once it is let go. Not
                // here: it may have to wait until that is taken.
                leaving = Some(thread::spawn(move || drop(reel)));
            }
        }
        let item = match items.recv_timeout(Duration::from_millis(100)) {
            Ok(item) => item,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) if leaving.is_some() => break,
            Err(RecvTimeoutError::Disconnected) => {
                // It could not write what waited.
                ended = Err("The recording ended: the disk is too slow for it.".into());
                break;
            }
        };
        if end.as_mut().is_some_and(|end| end.is_over(&item)) {
            continue;
        }
        ended = cue.next(item).and_then(|ready| {
            let Some(formats) = &cue.formats else { return Ok(()) };
            ready.into_iter().for_each(|(track, packet)| order.push(formats.1.len() + 1, track, packet));
            while let Some((track, packet)) = order.next(false) {
                writer.write(track, packet, formats)?;
            }
            Ok(())
        });
        if ended.is_err() {
            break;
        }
        let bytes = writer.bytes();
        tell(status, |s| (s.bytes, s.lost) = (bytes, all_lost.load(Ordering::Relaxed) - before));
    }
    // Nothing waits for it any more.
    drop(items);
    while let (Ok(()), Some(formats), Some((track, packet))) = (&ended, &cue.formats, order.next(true)) {
        ended = writer.write(track, packet, formats);
    }
    let done = writer.finish(ended);
    // Last: the file is whole, and the encoder may take a moment.
    drop(reel);
    leaving.into_iter().for_each(|l| _ = l.join());
    done
}

/// Writes what comes, in the order of its times, into one file after the other.
struct Writer<'a> {
    take: &'a Take,
    folder: &'a Path,
    status: &'a Told,
    wishes: &'a Wishes,
    /// The file that was made before there was anything to write.
    first: Option<(PathBuf, File)>,
    film: Option<Film>,
    /// The time of the picture that the film begins with, later by all that was left out since.
    start: i64,
    /// Where the last picture ends.
    end: i64,
    joins: [Join; TRACKS],
    /// Another key picture is on its way, for the next file.
    asked: bool,
    chapters: usize,
    /// Those that are being ended.
    closing: Vec<JoinHandle<Result<(), String>>>,
    written: u64,
}

/// How a track of sound goes on after a pause. Its packets are not cut where the pictures are, and a hole in
/// it would put all that follows too early in files that do not say when a sound is, such as AVI.
#[derive(Clone, Copy, Default)]
struct Join {
    /// The next packet is the first after a pause.
    due: bool,
    /// Where the last ended, and by how much they are moved to be next to each other. In samples.
    end: i64,
    moved: i64,
}

impl Writer<'_> {
    fn write(&mut self, track: usize, packet: Packet, (video, audio): &Formats) -> Result<(), String> {
        let (at, picture) = (moment(track, packet.time), track == 0);
        let key = picture && packet.key;
        if self.pauses(at, key, packet.time) {
            return Ok(());
        }
        if picture && self.is_full(packet.time) {
            if key {
                self.close();
            } else if !std::mem::replace(&mut self.asked, true) {
                self.wishes.key.store(true, Ordering::Relaxed);
            }
        }
        if self.film.is_none() {
            // The first that comes is a key picture, and so is the one after a file was closed.
            let (path, new) = match self.first.take() {
                Some(first) => first,
                None => {
                    let (path, made) = free_file(self.folder, &self.take.name("", ""), self.take.file.ending(), &self.take.naming);
                    self.wishes.files.lock().unwrap().push(path.clone());
                    (path, made.map_err(cannot)?)
                }
            };
            self.film = Some(Film::begin(self.take, new, &path, video, audio).map_err(cannot)?);
            self.start = packet.time;
            self.joins = Default::default();
            tell(self.status, |s| {
                s.since.get_or_insert_with(Instant::now);
                s.phase = if s.phase == Phase::Starting { Phase::On } else { s.phase };
            });
        }
        if picture {
            self.end = packet.time + i64::from(PICTURE_CLOCK / video.fps.max(1));
        }
        let mut time = since(track, packet.time, self.start);
        let Some(film) = &mut self.film else { return Ok(()) };
        while self.wishes.marks.lock().unwrap().pop_front_if(|mark| *mark <= at).is_some() {
            if let Some(chapters) = film.chapters() {
                if chapters.is_empty() && time > 0 {
                    chapters.push((0, "Start".into()));
                }
                self.chapters += 1;
                chapters.push((millis(track, time).max(0), format!("Chapter {}", self.chapters)));
            }
        }
        if time < 0 {
            return Ok(());
        }
        if let Some(join) = track.checked_sub(1).and_then(|n| self.joins.get_mut(n)) {
            if join.due {
                if time < join.end - PACKET / 2 {
                    return Ok(());
                }
                while time > join.end + PACKET / 2 {
                    film.push(track, Packet { data: SILENT[..].into(), time: join.end, key: true }).map_err(cannot)?;
                    join.end += PACKET;
                }
                (join.due, join.moved) = (false, join.end - time);
            }
            time += join.moved;
            join.end = time + PACKET;
        }
        film.push(track, Packet { time, ..packet }).map_err(cannot)
    }

    /// Whether this is left out. What comes after goes on where the last picture ended.
    fn pauses(&mut self, at: i64, key: bool, time: i64) -> bool {
        let (mut pauses, mut resumed) = (self.wishes.pauses.lock().unwrap(), false);
        while let Some((from, to)) = pauses.front()
            && at >= *from
        {
            if !key || to.is_none_or(|to| at < to) {
                return true;
            }
            pauses.pop_front();
            resumed = true;
        }
        if resumed {
            self.start += time - self.end;
            self.joins.iter_mut().for_each(|j| j.due = true);
        }
        false
    }

    fn is_full(&mut self, time: i64) -> bool {
        let Some(film) = &mut self.film else { return false };
        let (split, clock) = (&self.take.split, i64::from(PICTURE_CLOCK));
        self.wishes.split.load(Ordering::Relaxed)
            || split.on
                && match split.by {
                    By::Time => time - self.start >= i64::from(split.minutes) * 60 * clock,
                    By::Size => film.size() >= u64::from(split.megabytes) * 1_000_000,
                    By::Hand => false,
                }
    }

    fn close(&mut self) {
        self.wishes.split.store(false, Ordering::Relaxed);
        self.asked = false;
        if let Some(mut film) = self.film.take() {
            self.written += film.size();
            self.closing.push(thread::spawn(move || film.finish()));
        }
    }

    fn bytes(&mut self) -> u64 {
        self.written + self.film.as_mut().map_or(0, Film::size)
    }

    fn finish(mut self, ended: Result<(), String>) -> Result<(), String> {
        let done = match (self.film.take(), self.first.take()) {
            (Some(film), _) => film.finish().and(ended),
            (None, Some((path, empty))) => {
                drop(empty);
                _ = std::fs::remove_file(path);
                ended.and(Err("Nothing was recorded.".into()))
            }
            _ => ended,
        };
        let others = self.closing.into_iter().map(|c| c.join().unwrap_or_else(|_| Err("A part of the recording was not ended well.".into())));
        let done = others.fold(done, |all, one| all.and(one));
        let mut files = self.wishes.files.lock().unwrap();
        if done.is_err() && files.last().is_some_and(|f| std::fs::metadata(f).is_ok_and(|m| m.len() == 0)) {
            files.pop().into_iter().for_each(|f| _ = std::fs::remove_file(f));
        }
        done
    }
}

/// Where a recording that was stopped ends. What was before it is still on its way from the encoder, which
/// may go on for others.
struct End {
    at: i64,
    since: Instant,
    picture: bool,
    /// A bit for each track of sound.
    sounds: u8,
}

impl End {
    /// Whether this comes after the end.
    fn is_over(&mut self, item: &Item) -> bool {
        match item {
            Item::Picture(p) if moment(0, p.time) >= self.at => self.picture = true,
            Item::Sound(track, p) if moment(track + 1, p.time) >= self.at => self.sounds |= 1 << track,
            _ => return false,
        }
        true
    }
}

/// Keeps the last moments, until they are wanted or it is stopped.
pub struct Replay {
    pub status: Told,
    asked: Arc<Asked>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Asked {
    stop: AtomicBool,
    /// Up to when a replay is wanted.
    save: Mutex<Option<i64>>,
    saved: Mutex<Vec<Result<PathBuf, String>>>,
}

impl Replay {
    pub fn start(kit: Kit, take: Take, replays: Replays, folder: &Path) -> Result<Self, String> {
        if take.encoding.codec == Codec::Raw {
            return Err("The replay buffer keeps what the encoder makes in memory, and what is recorded now is only made when the file is written. Choose H.264, H.265 or AV1 for recordings: Settings, Output.".into());
        }
        let (status, asked): (Told, Arc<Asked>) = Default::default();
        tell(&status, |s| s.phase = Phase::Starting);
        let (folder, told, mine) = (folder.to_owned(), status.clone(), asked.clone());
        let worker = thread::spawn(move || {
            let ended = keep(&kit, &Arc::new(take), &replays, &folder, &told, &mine);
            tell(&told, |s| (s.phase, s.trouble) = (Phase::Off, ended.err()));
        });
        Ok(Self { status, asked, worker: Some(worker) })
    }

    /// Writes what is kept. When it is done, it is in `saved`.
    pub fn save(&self) {
        *self.asked.save.lock().unwrap() = Some(now());
    }

    /// The files that were written since the last time, or why they were not.
    pub fn saved(&self) -> Vec<Result<PathBuf, String>> {
        std::mem::take(&mut self.asked.saved.lock().unwrap())
    }

    /// Ends it, and waits for what is still written.
    pub fn end(mut self) -> Vec<Result<PathBuf, String>> {
        self.stop();
        self.saved()
    }

    fn stop(&mut self) {
        self.asked.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a replay buffer has: from a key picture on.
#[derive(Default)]
struct Kept {
    packets: VecDeque<(usize, Packet)>,
    /// The times of the key pictures.
    keys: VecDeque<i64>,
    bytes: u64,
    /// The latest.
    at: i64,
}

impl Kept {
    /// Leaves out what is older than `long`, or what is more than `most` bytes. Times are in `PICTURE_CLOCK`.
    fn push(&mut self, track: usize, packet: Packet, long: i64, most: u64) {
        self.at = self.at.max(moment(track, packet.time));
        self.bytes += packet.data.len() as u64;
        if track == 0 {
            if packet.key {
                self.keys.push_back(packet.time);
            }
            while self.keys.get(1).is_some_and(|second| packet.time - second >= long || self.bytes > most) {
                self.keys.pop_front();
                while let Some((_, old)) = self.packets.pop_front_if(|(track, p)| (*track, p.time) != (0, self.keys[0])) {
                    self.bytes -= old.data.len() as u64;
                }
            }
        }
        self.packets.push_back((track, packet));
    }
}

fn keep(kit: &Kit, take: &Arc<Take>, replays: &Replays, folder: &Path, status: &Told, asked: &Arc<Asked>) -> Result<(), String> {
    let (reel, items) = kit.reel(&take.encoding, take.tracks)?;
    let (mut cue, mut order, mut kept) = (Cue::default(), Order::default(), Kept::default());
    let mut writing: Vec<JoinHandle<()>> = Vec::new();
    let (long, most) = (i64::from(replays.seconds) * i64::from(PICTURE_CLOCK), u64::from(replays.megabytes) * 1_000_000);
    let mut ended = Ok(());
    // One that is wanted is still written.
    while !asked.stop.load(Ordering::Relaxed) || asked.save.lock().unwrap().is_some() {
        match items.recv_timeout(Duration::from_millis(50)) {
            Ok(item) => {
                let ready = match cue.next(item) {
                    Ok(ready) => ready,
                    Err(why) => {
                        ended = Err(why);
                        break;
                    }
                };
                let tracks = cue.formats.as_ref().map_or(1, |(_, audio)| audio.len() + 1);
                ready.into_iter().for_each(|(track, packet)| order.push(tracks, track, packet));
                while let Some((track, packet)) = order.next(false) {
                    kept.push(track, packet, long, most);
                }
                if cue.start.is_some() {
                    tell(status, |s| (s.phase, s.bytes) = (Phase::On, kept.bytes));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                ended = Err("The replay buffer ended: this computer is too slow for it.".into());
                break;
            }
        }
        // What was seen at that moment is still with the encoder.
        let due = asked.save.lock().unwrap().take_if(|at| kept.at >= *at || now() - *at > SECOND * 3).is_some();
        if let (true, Some(formats)) = (due, &cue.formats) {
            let (packets, formats, take, folder, asked) = (kept.packets.clone(), formats.clone(), take.clone(), folder.to_owned(), asked.clone());
            let (before, after) = (replays.prefix.clone(), replays.suffix.clone());
            writing.push(thread::spawn(move || {
                let done = write_all(&take, &folder, (&before, &after), packets, &formats);
                asked.saved.lock().unwrap().push(done);
            }));
        }
        writing.retain(|w| !w.is_finished());
    }
    drop((items, reel));
    writing.into_iter().for_each(|w| _ = w.join());
    ended
}

fn write_all(take: &Take, folder: &Path, (before, after): (&str, &str), packets: VecDeque<(usize, Packet)>, (video, audio): &Formats) -> Result<PathBuf, String> {
    let start = packets.front().map(|(_, first)| first.time).ok_or("There is nothing to replay yet.")?;
    let (path, made) = free_file(folder, &take.name(before, after), take.file.ending(), &take.naming);
    let mut film = Film::begin(take, made.map_err(cannot)?, &path, video, audio).map_err(cannot)?;
    let written = packets.into_iter().try_for_each(|(track, packet)| {
        let time = since(track, packet.time, start);
        if time >= 0 { film.push(track, Packet { time, ..packet }) } else { Ok(()) }
    });
    film.finish().and(written.map_err(cannot)).map(|()| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbercast_core::Container;

    #[test]
    fn two_that_begin_at_once_have_a_file_each() {
        let folder = std::env::temp_dir().join(format!("umbercast-names-{}", std::process::id()));
        let names: Vec<PathBuf> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| free_file(&folder, "now", Container::Mkv.ending(), &Naming::default()))).collect();
            all.into_iter().map(|one| one.join().unwrap()).inspect(|(_, made)| assert!(made.is_ok())).map(|(path, _)| path).collect()
        });
        let apart: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(apart.len(), 8);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn packet(time: i64, key: bool) -> Packet {
        Packet { data: [0; 1000][..].into(), time, key }
    }

    #[test]
    fn a_replay_has_the_last_moments_from_a_key_picture_on() {
        let run = |long: i64, most: u64| {
            let mut kept = Kept::default();
            // Ten seconds, with a key picture in each.
            for n in 0..300i64 {
                kept.push(0, packet(n * 3000, n % 30 == 0), long * 90_000, most);
                kept.push(1, packet(n * 1600, true), long * 90_000, most);
            }
            assert_eq!(kept.bytes, kept.packets.len() as u64 * 1000);
            assert_eq!((kept.packets[0].0, kept.packets[0].1.key), (0, true));
            kept.packets[0].1.time / 90_000
        };
        // At 9.97 seconds: 3 before are at 6.97, so it begins at 6.
        assert_eq!((run(3, u64::MAX), run(100, u64::MAX)), (6, 0));
        // 60 in a second.
        assert_eq!(run(100, 130_000), 8, "or as much as fits");
    }

    /// Writes with `Writer` what `all` has, and says when each picture is, in each file, in hundredths.
    fn write(take: &Take, wishes: &Wishes, all: impl IntoIterator<Item = (usize, Packet)>) -> Vec<Vec<(usize, i64)>> {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!("umbercast-writer-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let formats = (VideoFormat { codec: Codec::H264, width: 64, height: 36, fps: 30, config: vec![1, 100, 0, 30], bitrate: 0 }, vec![AudioFormat { name: String::new(), config: vec![0x11, 0x90], bitrate: 0 }]);
        let (status, (path, made)) = (Told::default(), free_file(&folder, "first", "mkv", &take.naming));
        wishes.files.lock().unwrap().push(path.clone());
        let mut writer = Writer { take, folder: &folder, status: &status, wishes, first: Some((path, made.unwrap())), film: None, start: 0, end: 0, joins: Default::default(), asked: false, chapters: 0, closing: Vec::new(), written: 0 };
        all.into_iter().for_each(|(track, packet)| writer.write(track, packet, &formats).unwrap());
        writer.finish(Ok(())).unwrap();
        let files = wishes.files.lock().unwrap().iter().map(|f| times(&std::fs::read(f).unwrap())).collect();
        std::fs::remove_dir_all(folder).unwrap();
        files
    }

    /// The tracks and times in an MKV file: each piece says when it begins, and each block when it is after.
    fn times(file: &[u8]) -> Vec<(usize, i64)> {
        let number = |at: usize| file[at..at + 8].iter().fold(0i64, |v, b| v << 8 | i64::from(*b));
        let (mut from, mut found) = (0, Vec::new());
        for at in 0..file.len() - 12 {
            // A length has eight bytes here, the first of them 1.
            if file[at..].starts_with(&[0xE7, 1]) {
                from = number(at + 9);
            } else if file[at..].starts_with(&[0xA3, 1, 0, 0, 0, 0, 0, 0x03]) {
                found.push((usize::from(file[at + 9] & 0x7F) - 1, from + i64::from(i16::from_be_bytes([file[at + 10], file[at + 11]]))));
            }
        }
        found
    }

    /// 30 pictures a second with a key picture in each second, and a sound with each.
    fn film(seconds: i64) -> impl Iterator<Item = (usize, Packet)> {
        (0..seconds * 30).flat_map(|n| [(0, packet(n * 3000, n % 30 == 0)), (1, packet(n * 1600, true))])
    }

    fn mkv() -> Take {
        Take { file: Container::Mkv, ..Take::default() }
    }

    #[test]
    fn what_is_paused_is_left_out_and_the_rest_goes_on_without_a_hole() {
        let wishes = Wishes::default();
        // From 1.5 s to 2.2 s, twice in a row before the next key picture; and one that never ends.
        *wishes.pauses.lock().unwrap() = [(15, Some(18)), (20, Some(22)), (45, None)].map(|(from, to)| (from * SECOND / 10, to.map(|to| to * SECOND / 10))).into();
        // Six seconds, with sounds as they come: 1024 samples in each.
        let mut all: Vec<_> = (0..180).map(|n| (0, packet(n * 3000, n % 30 == 0))).chain((0..281).map(|n| (1, packet(n * PACKET, true)))).collect();
        all.sort_by_key(|(track, p)| moment(*track, p.time));
        let files = write(&mkv(), &wishes, all);
        assert_eq!(files.len(), 1);
        // 1.5 s before, and 1.5 s from the key picture at 3 on.
        for (track, count, step) in [(0, 90..91, 33..35), (1, 140..143, 21..23)] {
            let all: Vec<i64> = files[0].iter().filter(|(t, _)| *t == track).map(|(_, at)| *at).collect();
            assert!(count.contains(&all.len()), "{}", all.len());
            assert!(all.windows(2).all(|two| step.contains(&(two[1] - two[0]))), "{all:?}");
        }
    }

    #[test]
    fn a_file_is_split_at_a_key_picture_and_nothing_is_lost() {
        let mut take = mkv();
        (take.split.on, take.split.by, take.split.minutes) = (true, By::Time, 1);
        let wishes = Wishes::default();
        let files = write(&take, &wishes, film(130));
        assert_eq!(files.iter().map(Vec::len).collect::<Vec<_>>(), [3600, 3600, 600]);
        assert!(files.iter().all(|f| f[0] == (0, 0) && f[1] == (1, 0)), "each begins at 0");
        assert!(!wishes.key.load(Ordering::Relaxed), "the key picture was there already");
        // By hand, and by size: 1 MB is 500 pictures and sounds.
        let wishes = Wishes { split: true.into(), ..Wishes::default() };
        assert_eq!(write(&mkv(), &wishes, film(3)).iter().map(Vec::len).collect::<Vec<_>>(), [60, 120]);
        (take.split.by, take.split.megabytes) = (By::Size, 1);
        let files = write(&take, &Wishes::default(), film(50));
        assert!(files.len() == 3 && files[..2].iter().all(|f| (1000..1200).contains(&f.len())), "{:?}", files.iter().map(Vec::len).collect::<Vec<_>>());
    }
}
