//! What Umbercast did, in a file for each time that it ran, and what happened when it crashed. Nothing of it leaves the
//! computer by itself, and no stream key, log-in or address of a page is in it: people show these files to others.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use umbercast_win::{clock, crash, secret};

/// How many of each there are. The oldest goes.
const KEPT: usize = 10;
/// How long a log can be: more only comes when something goes wrong again and again.
const MOST: usize = 10 << 20;

#[derive(Clone)]
pub struct Log {
    /// This one's own file.
    pub file: PathBuf,
    pub folder: PathBuf,
    /// Where the reports of crashes are.
    pub crashes: PathBuf,
    begun: Instant,
    /// Nothing if it cannot be written or is full, and how much still fits.
    open: Arc<Mutex<(Option<File>, usize)>>,
}

impl Log {
    pub fn begin(home: &Path) -> Self {
        let (folder, crashes) = (home.join("Logs"), home.join("Crashes"));
        for folder in [&folder, &crashes] {
            _ = fs::create_dir_all(folder);
        }
        let file = folder.join(clock::today() + ".txt");
        // Without a log everything else works as well.
        let open = OpenOptions::new().create(true).append(true).open(&file).ok();
        for folder in [&folder, &crashes] {
            // The clock can have been wrong: this one stays.
            files(folder).iter().rev().skip(KEPT).filter(|old| **old != file).for_each(|old| _ = fs::remove_file(old));
        }
        Self { file, folder, crashes, begun: Instant::now(), open: Arc::new(Mutex::new((open, MOST))) }
    }

    /// Writes it down at once: after a crash it has to be there.
    pub fn say(&self, text: &str) {
        let Some(text) = clean(text) else { return };
        let now = clock::date();
        let line = format!("{:02}:{:02}:{:02}  {}\n", now.hour, now.minute, now.second, text.trim().replace('\n', "\n          "));
        let mut open = self.open.lock().unwrap();
        let (Some(file), room) = &mut *open else { return };
        if line.len() > *room {
            _ = file.write_all(b"The log is full.\n");
            open.0 = None;
            return;
        }
        *room -= line.len();
        _ = file.write_all(line.as_bytes());
    }

    /// The log of the time before this one.
    pub fn before(&self) -> Option<PathBuf> {
        files(&self.folder).into_iter().rfind(|file| *file < self.file)
    }

    pub fn last_crash(&self) -> Option<PathBuf> {
        files(&self.crashes).pop()
    }

    /// Whether Umbercast crashed the last time: after that log had begun, and so it is called later.
    pub fn crashed_before(&self) -> bool {
        let (crash, before) = (self.last_crash(), self.before());
        crash.is_some_and(|crash| before.is_some_and(|before| crash.file_name() >= before.file_name()))
    }

    /// From now on there is a report if it crashes.
    pub fn watch(&self) {
        let (log, usual) = (self.clone(), panic::take_hook());
        panic::set_hook(Box::new(move |info| {
            let place = info.location().map(ToString::to_string).unwrap_or_default();
            let place = format!("{place}, thread {}", thread::current().name().unwrap_or("without a name"));
            log.crashed(info.payload_as_str().unwrap_or("it does not say why"), &place, &crash::callers());
            usual(info);
        }));
        let log = self.clone();
        crash::watch(move |what, place, from| log.crashed(what, place, from));
    }

    fn crashed(&self, what: &str, place: &str, from: &[String]) {
        let hidden = |text: &str| clean(text).unwrap_or_else(|| "left out, as a secret may be in it".into());
        let (now, long) = (clock::today(), self.begun.elapsed().as_secs());
        let head = format!("Umbercast {} crashed: {now}, after {long} seconds\n\nWhat: {}\nWhere: {}\n", env!("CARGO_PKG_VERSION"), hidden(what), hidden(place));
        let text = format!("{head}Called from:\n    {}\n\nThe log up to then:\n{}", from.join("\n    "), end_of(&self.file, 20_000));
        // The first one says it: what comes after it in the same second comes from it.
        _ = OpenOptions::new().create_new(true).write(true).open(self.crashes.join(now + ".txt")).and_then(|mut file| file.write_all(text.as_bytes()));
    }
}

/// Where the system says which folder is the user's, and how that is written for others.
const OWN: (&str, &str) = if cfg!(windows) { ("USERPROFILE", "%USERPROFILE%") } else { ("HOME", "$HOME") };

/// `text` as it can be shown to others: without secrets, and without the name of the user in the folders.
fn clean(text: &str) -> Option<String> {
    let text = secret::hide(text)?;
    let own = std::env::var(OWN.0).ok().filter(|own| own.len() > 3);
    Some(own.map_or(text.clone(), |own| text.replace(&own, OWN.1)))
}

/// The files that are from here, the oldest first. What else somebody put there stays.
fn files(folder: &Path) -> Vec<PathBuf> {
    let like = |name: &str| name.len() == 23 && name.bytes().zip(*b"0000-00-00 00-00-00.txt").all(|(is, like)| if like == b'0' { is.is_ascii_digit() } else { is == like });
    let ours = |file: &PathBuf| file.file_name().and_then(|name| name.to_str()).is_some_and(like);
    let mut all: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(ours).collect();
    all.sort();
    all
}

/// The last lines of a file, about so many bytes.
pub fn end_of(file: &Path, most: usize) -> String {
    let all = fs::read(file).unwrap_or_default();
    let from = all.len().saturating_sub(most);
    let end = String::from_utf8_lossy(&all[from..]);
    // Not half a line.
    if from > 0 { end.split_once('\n').map_or(String::new(), |(_, rest)| rest.to_owned()) } else { end.into_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, that goes with it.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("umbercast-log-{name}-{}", std::process::id()));
            _ = fs::remove_dir_all(&home);
            Self(home)
        }

        fn write(&self, folder: &str, name: &str) {
            fs::create_dir_all(self.0.join(folder)).unwrap();
            fs::write(self.0.join(folder).join(name), "old\n").unwrap();
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_log_has_no_secret_and_no_name_of_the_user() {
        let home = Home::new("clean");
        let log = Log::begin(&home.0);
        secret::remember("live_4711_log");
        log.say(&format!("Refused: live_4711_log\nin {}\\Videos", std::env::var(OWN.0).unwrap()));
        let text = fs::read_to_string(&log.file).unwrap();
        assert_eq!(text[8..], format!("  Refused: •••\n          in {}\\Videos\n", OWN.1));
    }

    #[test]
    fn ten_logs_are_kept_and_nothing_of_others_is_removed() {
        let home = Home::new("ten");
        (10..30).for_each(|day| home.write("Logs", &format!("2025-01-{day} 10-00-00.txt")));
        let others = ["notes.txt", "2026 stream key log.txt"];
        others.iter().for_each(|name| home.write("Logs", name));
        let log = Log::begin(&home.0);
        let all = files(&log.folder);
        assert_eq!((all.len(), &all[9]), (10, &log.file));
        assert_eq!(log.before(), Some(all[8].clone()));
        assert!(all[8].ends_with("2025-01-29 10-00-00.txt") && others.iter().all(|name| log.folder.join(name).is_file()));
        // The clock was wrong for a while.
        (10..30).for_each(|day| home.write("Logs", &format!("2099-01-{day} 10-00-00.txt")));
        assert!(Log::begin(&home.0).file.is_file());
    }

    #[test]
    fn a_log_does_not_fill_the_disk() {
        let home = Home::new("full");
        let log = Log::begin(&home.0);
        log.open.lock().unwrap().1 = 100;
        (0..50).for_each(|_| log.say("again and again"));
        let text = fs::read_to_string(&log.file).unwrap();
        assert!(text.len() < 130 && text.ends_with("The log is full.\n"), "{text}");
        assert_eq!(end_of(&log.file, 20), "The log is full.\n", "whole lines");
    }

    #[test]
    fn a_crash_is_told_of_once() {
        let home = Home::new("told");
        home.write("Crashes", "2025-01-03 11-30-00.txt");
        assert!(!Log::begin(&home.0).crashed_before(), "nobody knows when");
        home.write("Logs", "2025-01-03 11-00-00.txt");
        assert!(Log::begin(&home.0).crashed_before());
        home.write("Logs", "2025-01-04 09-00-00.txt");
        assert!(!Log::begin(&home.0).crashed_before(), "it ran well since");
    }

    #[test]
    fn a_crash_leaves_a_report() {
        const HOW: &str = "UMBERCAST_TEST_CRASH";
        fn deeper(n: u64) -> u64 {
            std::hint::black_box([n; 100])[7] + if n == u64::MAX { 0 } else { deeper(n + 1) }
        }
        if let Ok(how) = std::env::var(HOW) {
            let (how, home) = how.split_once('|').unwrap();
            let log = Log::begin(Path::new(home));
            log.watch();
            secret::remember("live_0815_crash");
            log.say("a stream begins");
            match how {
                "panic" => panic!("refused live_0815_crash"),
                _ => _ = std::hint::black_box(deeper(0)),
            }
            return;
        }
        let me = std::env::current_exe().unwrap();
        let run = |how: &'static str, what: &'static str| {
            let home = Home::new(how);
            let ended = std::process::Command::new(&me).args(["--exact", "log::tests::a_crash_leaves_a_report"]).env(HOW, format!("{how}|{}", home.0.display())).output().unwrap();
            assert!(!ended.status.success());
            let report = fs::read_to_string(files(&home.0.join("Crashes")).pop().unwrap_or_else(|| panic!("no report: {how}, {ended:?}"))).unwrap();
            assert!(report.contains(what) && report.contains(&format!("{}+0x", me.file_name().unwrap().to_string_lossy())) && report.ends_with("  a stream begins\n"), "{report}");
            report
        };
        assert!(run("panic", "What: refused •••\n").contains(&format!("Where: {}:", file!())));
        assert!(run("stack", "What: a stack is full\n").contains("Where: umbercast-"));
    }
}
