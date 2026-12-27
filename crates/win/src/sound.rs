//! What plays on the computer, and what microphones hear.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use umbercast_core::RATE;
use umbercast_core::mix::{Frame, Line};
use umbercast_core::project::Source;

pub use crate::audio::{devices, programs};
use crate::audio::{listen, play};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// What a speaker or headphone plays.
    Desktop,
    Microphone,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Listens to a source until it is dropped. If that goes away, waits until it is back.
pub struct Listener {
    stop: Arc<AtomicBool>,
    trouble: Arc<Mutex<Option<String>>>,
    device: Arc<Mutex<Option<String>>>,
}

impl Listener {
    /// `source`: a device or a program; anything else is silent. `hear` gets each piece, and the position its
    /// first sample was recorded at.
    pub fn start(source: Source, mut hear: impl FnMut(&[Frame], i64) + Send + 'static) -> Self {
        let this = Self { stop: Arc::default(), trouble: Arc::default(), device: Arc::default() };
        let (stop, trouble, device) = (this.stop.clone(), this.trouble.clone(), this.device.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let ended = listen(&source, &stop, &mut hear, &trouble, &device);
                *trouble.lock().unwrap() = ended.err();
                *device.lock().unwrap() = None;
                if !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        this
    }

    /// Why nothing is heard, if so.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().clone()
    }

    /// The id of the device it listens to now.
    pub fn device(&self) -> Option<String> {
        self.device.lock().unwrap().clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// How much is with the device at once, and how much later than it comes a piece is played: that has to be
/// more, since pieces do not come on time to the millisecond.
pub(crate) const FILLED: u32 = RATE * 30 / 1000;
const LAG: i64 = RATE as i64 * 45 / 1000;

/// Plays what it is given on a device, until it is dropped.
pub struct Player {
    stop: Arc<AtomicBool>,
    trouble: Arc<Mutex<Option<String>>>,
    now: Arc<Mutex<Playing>>,
}

#[derive(Default)]
pub(crate) struct Playing {
    pub device: Option<String>,
    /// Counts what the device was given: its own clock runs a little fast or slow.
    pub line: Line,
    /// Which of these it played, and when.
    pub played: (i64, i64),
}

impl Player {
    /// `device`: its id, or nothing for the one that the system uses.
    pub fn start(device: String) -> Self {
        let this = Self { stop: Arc::default(), trouble: Arc::default(), now: Arc::default() };
        let (stop, trouble, now) = (this.stop.clone(), this.trouble.clone(), this.now.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let ended = play(&device, &stop, &now, &trouble);
                *trouble.lock().unwrap() = ended.err();
                *now.lock().unwrap() = Playing::default();
                if !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        this
    }

    /// Plays `piece` as soon as it can. `at` is the position at which it was due to come here.
    pub fn play(&self, piece: &[Frame], at: i64) {
        let mut now = self.now.lock().unwrap();
        if now.device.is_some() {
            let there = now.played.0 + at - now.played.1 + LAG;
            now.line.feed(piece, there);
        }
    }

    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().clone()
    }

    /// The id of the device it plays on now.
    pub fn device(&self) -> Option<String> {
        self.now.lock().unwrap().device.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::clock;
    #[cfg(windows)]
    use crate::desk;

    fn until(what: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "has to be allowed to hear other programs")]
    fn what_is_not_there_says_so() {
        let device = Listener::start(Source::Microphone { device: Some("no such device".into()) }, |_, _| panic!("heard something"));
        let program = Listener::start(Source::Program { program: "no such program.exe".into(), title: String::new() }, |_, _| panic!("heard something"));
        let player = Player::start("no such device".into());
        until(|| device.trouble().is_some() && player.trouble().is_some() && program.trouble().is_some());
        assert_eq!((program.trouble().unwrap().as_str(), player.device()), ("no such program.exe is not running.", None));
    }

    /// Counts only: what is heard is thrown away at once.
    #[test]
    #[cfg(windows)]
    #[ignore = "listens to what this computer plays"]
    fn the_desktop_and_a_program_can_be_heard() {
        let speakers = devices(Kind::Desktop);
        let first = Listener::start(Source::Desktop { device: None }, |_, _| {});
        let named = Listener::start(Source::Desktop { device: Some(speakers[0].id.clone()) }, |_, _| {});
        let window = desk::windows().into_iter().next().expect("a window that is open");
        let program = Listener::start(Source::Program { program: window.program, title: window.title }, |_, _| {});
        thread::sleep(Duration::from_millis(1500));
        assert_eq!((first.trouble(), named.trouble(), program.trouble()), (None, None, None));
        assert_eq!(named.device(), Some(speakers[0].id.clone()));
    }

    #[test]
    #[ignore = "opens the speakers, though it plays only silence"]
    fn a_player_takes_as_much_as_it_is_given() {
        crate::again(|| {
            let player = Player::start(String::new());
            until(|| player.device().is_some());
            let start = clock::sample(clock::now());
            let (first, _) = player.now.lock().unwrap().played;
            let mut short = 0;
            for n in 0..300 {
                let at = start + n * 480;
                while clock::sample(clock::now()) < at {
                    thread::sleep(Duration::from_millis(1));
                }
                player.play(&[[0.0; 2]; 480], at);
                // What waits after the first moment: never nothing, and never much.
                let waits = player.now.lock().unwrap().line.waits();
                short += usize::from(n > 50 && !(1..4000).contains(&waits));
            }
            let (last, _) = player.now.lock().unwrap().played;
            assert!((last - first - 300 * 480).abs() < 4800, "{} samples in 3 s", last - first);
            assert!(short < 3 && player.trouble().is_none(), "{short} of 250 with nothing or too much");
        });
    }
}
