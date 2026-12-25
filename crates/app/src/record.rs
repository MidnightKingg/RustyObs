//! A recording: a thread that begins it, writes it, and ends it.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusty_core::mp4::{Mp4, Track};
use rusty_core::{PICTURE_CLOCK, RATE};
use rusty_win::clock::{SECOND, now};
use rusty_win::encode::Settings;

use crate::feed::{Cue, Item, Ready};
use crate::reel::{Kit, Phase, Told, tell};

/// How long what was encoded before the end may take to come.
const PATIENCE: Duration = Duration::from_secs(2);

/// A file that is on the disk, and not only on its way there, after each piece: it has to be there after a
/// power cut too.
struct Lasting(File);

impl Write for Lasting {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.sync_data()
    }
}

impl Seek for Lasting {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

pub struct Recording {
    pub file: PathBuf,
    pub status: Told,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Recording {
    pub fn start(kit: Kit, settings: Settings, folder: &Path) -> Self {
        let (status, stop): (Told, Arc<AtomicBool>) = Default::default();
        tell(&status, |s| s.phase = Phase::Starting);
        let file = free_file(folder, &rusty_win::clock::today());
        let (into, told, end) = (file.clone(), status.clone(), stop.clone());
        let worker = thread::spawn(move || {
            let ended = record(kit, settings, &into, &told, &end);
            tell(&told, |s| (s.phase, s.trouble) = (Phase::Off, ended.err()));
        });
        Self { file, status, stop, worker: Some(worker) }
    }

    /// The file is whole when its phase is `Off`.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        tell(&self.status, |s| s.phase = if s.phase == Phase::Off { Phase::Off } else { Phase::Stopping });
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

/// A file in `folder` that is not there yet.
fn free_file(folder: &Path, name: &str) -> PathBuf {
    let numbered = (2..).map(|n| folder.join(format!("{name} ({n}).mp4")));
    std::iter::once(folder.join(format!("{name}.mp4"))).chain(numbered).find(|f| !f.exists()).expect("numbers do not end")
}

fn record(kit: Kit, settings: Settings, path: &Path, status: &Told, stop: &AtomicBool) -> Result<(), String> {
    let cannot = |e: io::Error| format!("The recording cannot be written: {e}");
    path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(cannot)?;
    // First of all: without a file there is nothing to encode for.
    let mut empty = Some(File::create_new(path).map_err(cannot)?);
    let (reel, items) = match kit.reel(&settings) {
        Ok(both) => both,
        Err(why) => {
            drop(empty);
            _ = std::fs::remove_file(path);
            return Err(why);
        }
    };
    // Of an encoder that was there before, only what is lost from now on.
    let before = reel.lost.load(Ordering::Relaxed);
    let (mut cue, mut file): (Cue, Option<Mp4<Lasting>>) = Default::default();
    let (mut ended, mut end) = (Ok(()), None);
    loop {
        if stop.load(Ordering::Relaxed) && end.is_none() {
            end = Some(End { at: now(), since: Instant::now(), picture: false, sound: false });
        }
        if end.as_ref().is_some_and(|end| end.picture && end.sound || end.since.elapsed() > PATIENCE) {
            break;
        }
        let item = match items.recv_timeout(Duration::from_millis(100)) {
            Ok(item) => item,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                // It could not write what waited.
                ended = Err("The recording ended: the disk is too slow for it.".into());
                break;
            }
        };
        if end.as_mut().is_some_and(|end| end.is_over(&item)) {
            continue;
        }
        let written = cue.next(item).and_then(|ready| {
            for one in ready {
                if let (None, Some(new), Some((video, audio))) = (&file, empty.take_if(|_| cue.began()), &cue.formats) {
                    file = Some(Mp4::new(Lasting(new), vec![Track::Video(video.clone()), Track::Audio(audio.clone())]).map_err(cannot)?);
                    tell(status, |s| {
                        s.since = Some(Instant::now());
                        s.phase = if s.phase == Phase::Starting { Phase::On } else { s.phase };
                    });
                }
                let Some(file) = &mut file else { continue };
                match one {
                    Ready::Picture(packet) => file.push(0, packet),
                    Ready::Sound(packet) => file.push(1, packet),
                }
                .map_err(cannot)?;
            }
            Ok(())
        });
        if written.is_err() {
            ended = written;
            break;
        }
        if let Some(file) = &file {
            tell(status, |s| (s.bytes, s.lost) = (file.size(), reel.lost.load(Ordering::Relaxed) - before));
        }
    }
    let done = match file {
        // Even after an error: what is there is worth its index.
        Some(file) => ended.and(file.finish().map(|_| ()).map_err(cannot)),
        None => {
            drop(empty);
            _ = std::fs::remove_file(path);
            ended.and(Err("Nothing was recorded.".into()))
        }
    };
    // Last: the file is whole, and the encoder may take a moment.
    drop(reel);
    done
}

/// Where a recording that was stopped ends. What was before it is still on its way from the encoder, which
/// may go on for others.
struct End {
    at: i64,
    since: Instant,
    picture: bool,
    sound: bool,
}

impl End {
    /// Whether this comes after the end.
    fn is_over(&mut self, item: &Item) -> bool {
        let after = |time: i64, clock: u32| time >= self.at / 1000 * i64::from(clock) / (SECOND / 1000);
        match item {
            Item::Picture(p) if after(p.time, PICTURE_CLOCK) => self.picture = true,
            Item::Sound(p) if after(p.time, RATE) => self.sound = true,
            _ => return false,
        }
        true
    }
}
