//! A recording: a thread that begins it, writes it, and ends it.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusty_core::{Container, PICTURE_CLOCK, RATE};
use rusty_win::clock::{SECOND, now};

use crate::feed::{Cue, Item, Ready};
use crate::film::{Film, Take};
use crate::reel::{Kit, Phase, Told, tell};

/// How long what was encoded before the end may take to come: from an encoder that is at work for others
/// too, and from one that has nothing else to do.
const PATIENCE: Duration = Duration::from_secs(2);
const ALONE: Duration = Duration::from_secs(30);

pub struct Recording {
    pub file: PathBuf,
    pub status: Told,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Recording {
    pub fn start(kit: Kit, take: Take, folder: &Path) -> Self {
        let (status, stop): (Told, Arc<AtomicBool>) = Default::default();
        tell(&status, |s| s.phase = Phase::Starting);
        let (file, made) = free_file(folder, &rusty_win::clock::today(), take.file);
        let (into, told, end) = (file.clone(), status.clone(), stop.clone());
        let worker = thread::spawn(move || {
            let ended = made.map_err(cannot).and_then(|empty| record(kit, &take, &into, empty, &told, &end));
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

/// A new file in `folder`. Made at once, so that nobody else takes the name.
fn free_file(folder: &Path, name: &str, kind: Container) -> (PathBuf, io::Result<File>) {
    let (ending, mut path) = (kind.ending(), folder.join(format!("{name}.{}", kind.ending())));
    let mut made = std::fs::create_dir_all(folder).and_then(|()| File::create_new(&path));
    for n in 2.. {
        if !made.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists) {
            break;
        }
        path = folder.join(format!("{name} ({n}).{ending}"));
        made = File::create_new(&path);
    }
    (path, made)
}

fn cannot(e: io::Error) -> String {
    format!("The recording cannot be written: {e}")
}

fn record(kit: Kit, take: &Take, path: &Path, empty: File, status: &Told, stop: &AtomicBool) -> Result<(), String> {
    let mut empty = Some(empty);
    let (reel, items) = match kit.reel(&take.encoding) {
        Ok(both) => both,
        Err(why) => {
            drop(empty);
            _ = std::fs::remove_file(path);
            return Err(why);
        }
    };
    // Of an encoder that was there before, only what is lost from now on.
    let (all_lost, before) = (reel.lost.clone(), reel.lost.load(Ordering::Relaxed));
    let (mut cue, mut film): (Cue, Option<Film>) = Default::default();
    let (mut ended, mut end) = (Ok(()), None);
    let (mut reel, mut leaving) = (Some(reel), None);
    loop {
        if stop.load(Ordering::Relaxed) && end.is_none() {
            end = Some(End { at: now(), since: Instant::now(), picture: false, sound: false });
        }
        if let Some(end) = &end {
            if end.picture && end.sound || end.since.elapsed() > PATIENCE + ALONE {
                break;
            }
            if (end.sound || end.since.elapsed() > PATIENCE)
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
        let written = cue.next(item).and_then(|ready| {
            for one in ready {
                if let (None, Some(new), Some((video, audio))) = (&film, empty.take_if(|_| cue.began()), &cue.formats) {
                    film = Some(Film::begin(take, new, path, video, audio).map_err(cannot)?);
                    tell(status, |s| {
                        s.since = Some(Instant::now());
                        s.phase = if s.phase == Phase::Starting { Phase::On } else { s.phase };
                    });
                }
                let Some(film) = &mut film else { continue };
                match one {
                    Ready::Picture(packet) => film.push(0, packet),
                    Ready::Sound(packet) => film.push(1, packet),
                }
                .map_err(cannot)?;
            }
            Ok(())
        });
        if written.is_err() {
            ended = written;
            break;
        }
        if let Some(film) = &mut film {
            let size = film.size();
            tell(status, |s| (s.bytes, s.lost) = (size, all_lost.load(Ordering::Relaxed) - before));
        }
    }
    // Nothing waits for it any more.
    drop(items);
    let done = match film {
        Some(film) => film.finish().and(ended),
        None => {
            drop(empty);
            _ = std::fs::remove_file(path);
            ended.and(Err("Nothing was recorded.".into()))
        }
    };
    if done.is_err() && std::fs::metadata(path).is_ok_and(|m| m.len() == 0) {
        _ = std::fs::remove_file(path);
    }
    // Last: the file is whole, and the encoder may take a moment.
    drop(reel);
    leaving.into_iter().for_each(|l| _ = l.join());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_that_begin_at_once_have_a_file_each() {
        let folder = std::env::temp_dir().join(format!("rustyobs-names-{}", std::process::id()));
        let names: Vec<PathBuf> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| free_file(&folder, "now", Container::Mkv))).collect();
            all.into_iter().map(|one| one.join().unwrap()).inspect(|(_, made)| assert!(made.is_ok())).map(|(path, _)| path).collect()
        });
        let apart: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(apart.len(), 8);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
