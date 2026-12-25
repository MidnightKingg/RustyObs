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
use rusty_win::h264::Settings;

use crate::feed::{Cue, Feed, Ready};
use crate::reel::{Kit, Phase, Reel, Told, tell};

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
    let feed = Arc::new(Feed::default());
    let items = feed.listen();
    let mut reel = match Reel::start(kit, settings, feed) {
        Ok(reel) => Some(reel),
        Err(why) => {
            drop(empty);
            _ = std::fs::remove_file(path);
            return Err(why);
        }
    };
    let lost = reel.as_ref().map(|r| r.lost.clone()).unwrap_or_default();
    let (mut cue, mut file): (Cue, Option<Mp4<Lasting>>) = Default::default();
    let mut ended = Ok(());
    loop {
        if stop.load(Ordering::Relaxed) && let Some(reel) = reel.take() {
            reel.stop();
        }
        let item = match items.recv_timeout(Duration::from_millis(100)) {
            Ok(item) => item,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                // Not because it was to stop: it could not write what waited.
                if reel.is_some() {
                    ended = Err("The recording ended: the disk is too slow for it.".into());
                }
                break;
            }
        };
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
            tell(status, |s| (s.bytes, s.lost) = (file.size(), lost.load(Ordering::Relaxed)));
        }
    }
    if let Some(reel) = reel {
        reel.stop();
    }
    match file {
        // Even after an error: what is there is worth its index.
        Some(file) => ended.and(file.finish().map(|_| ()).map_err(cannot)),
        None => {
            drop(empty);
            _ = std::fs::remove_file(path);
            ended.and(Err("Nothing was recorded.".into()))
        }
    }
}
