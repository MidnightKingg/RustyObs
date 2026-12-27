//! FFmpeg, a program of its own that the user may have: it knows the codecs that Windows does not. Umbercast
//! runs it beside itself and talks with it through pipes.

use std::collections::HashSet;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use umbercast_core::codec::{RECORDED, STREAMED, Tool, Wish};
use umbercast_core::{Effort, Quality};

/// What its file is called.
pub const NAME: &str = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };

/// How long it may take to answer a question.
const ANSWER: Duration = Duration::from_secs(10);

pub struct Ffmpeg {
    pub file: PathBuf,
    pub version: String,
    /// The encoders that Umbercast uses and that this one has.
    tools: HashSet<&'static str>,
    /// It writes MP4 and MOV so that they can be played although nobody ended them.
    pub lasting: bool,
}

/// What the user chose, and what was found there.
type Known = (PathBuf, Option<Option<Arc<Ffmpeg>>>);
static KNOWN: Mutex<Known> = Mutex::new((PathBuf::new(), None));

/// Which one it is. Empty: the one that is beside Umbercast, or that the system finds.
pub fn choose(file: &Path) {
    let mut known = KNOWN.lock().unwrap();
    if known.0 != file {
        *known = (file.to_owned(), None);
    }
}

/// The one there is. The first time it takes a moment.
pub fn get() -> Option<Arc<Ffmpeg>> {
    let mut known = KNOWN.lock().unwrap();
    if known.1.is_none() {
        known.1 = Some(candidates(&known.0).into_iter().filter(|f| f.is_file()).find_map(|f| Ffmpeg::ask(&f)).map(Arc::new));
    }
    known.1.clone().flatten()
}

fn candidates(chosen: &Path) -> Vec<PathBuf> {
    if !chosen.as_os_str().is_empty() {
        return vec![if chosen.is_dir() { chosen.join(NAME) } else { chosen.to_owned() }];
    }
    let own = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_owned()));
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Homebrew and MacPorts put it there, and macOS does not tell programs that are not started from a terminal.
    let brewed: &[&str] = if cfg!(target_os = "macos") { &["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] } else { &[] };
    // Not one that lies where Umbercast happens to be started.
    own.into_iter().chain(std::env::split_paths(&path)).chain(brewed.iter().map(PathBuf::from)).filter(|folder| folder.is_absolute()).map(|folder| folder.join(NAME)).collect()
}

/// How one gets it.
#[cfg(unix)]
pub const HELP: &str = if cfg!(target_os = "macos") { "Install it with Homebrew: brew install ffmpeg" } else { "Install the package \"ffmpeg\" of your system" };

/// That there is none, and what helps.
#[cfg(unix)]
pub fn missing() -> crate::Error {
    crate::wrong(format!("Umbercast needs FFmpeg for this. {HELP}"))
}

/// That program, not started yet.
fn program(file: &Path) -> Command {
    let mut command = Command::new(file);
    // Without a window of its own.
    #[cfg(windows)]
    command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    // What ends Umbercast from a terminal does not end it first: a recording would have no end.
    #[cfg(unix)]
    command.process_group(0);
    command
}

impl Ffmpeg {
    fn ask(file: &Path) -> Option<Self> {
        let [version, encoders, mp4] = thread::scope(|s| {
            [&["-version"][..], &["-hide_banner", "-encoders"], &["-hide_banner", "-h", "muxer=mp4"]].map(|args| s.spawn(move || answer(file, args, &[]))).map(|a| a.join().ok().flatten())
        });
        let version = version?.lines().next()?.strip_prefix("ffmpeg version ")?.split(' ').next()?.to_owned();
        let named: HashSet<String> = encoders?.lines().filter_map(|l| l.split_whitespace().nth(1).map(str::to_owned)).collect();
        let mut tools: Vec<&'static Tool> = STREAMED.iter().flat_map(|s| s.tools).chain(RECORDED.iter().flat_map(|r| r.tools)).filter(|t| named.contains(t.name)).collect();
        tools.sort_by_key(|t| t.name);
        tools.dedup_by_key(|t| t.name);
        let lasting = mp4.is_some_and(|m| m.contains("hybrid_fragmented"));
        // What older ones make of plain pictures in JPEG-LS cannot be read.
        tools.retain(|t| lasting || t.name != "jpegls");
        // Those of a graphics card are in it whether there is such a card or not.
        let tools = thread::scope(|s| {
            let tried: Vec<_> = tools.into_iter().map(|t| (t, t.hardware.then(|| s.spawn(move || works(file, t))))).collect();
            tried.into_iter().filter_map(|(t, trial)| trial.is_none_or(|t| t.join().unwrap_or(false)).then_some(t.name)).collect::<HashSet<_>>()
        });
        Some(Self { file: file.to_owned(), version, tools, lasting })
    }

    /// Another program in its place.
    #[cfg(all(test, unix))]
    pub fn pretend(file: &Path) -> Self {
        Self { file: file.to_owned(), version: String::new(), tools: HashSet::new(), lasting: true }
    }

    pub fn has(&self, tool: &Tool) -> bool {
        self.tools.contains(tool.name)
    }

    /// What there is in a file, as the program says that comes with FFmpeg for this. Nothing if that makes no sense of it.
    #[cfg(unix)]
    pub(crate) fn about(&self, file: &Path, what: &str) -> crate::Result<Option<String>> {
        let probe = self.file.with_file_name("ffprobe");
        if !probe.is_file() {
            return Err(crate::wrong(format!("{} is missing, which belongs to FFmpeg", probe.display())));
        }
        Ok(answer(&probe, &["-v", "error", "-protocol_whitelist", "file,pipe", "-show_entries", what, "-i", &format!("file:{}", file.display())], &[]))
    }

    /// Starts it with these arguments.
    pub fn run(&self, args: &[String], answers: bool) -> io::Result<Run> {
        let mut program = program(&self.file);
        #[cfg(windows)]
        program.creation_flags((windows::Win32::System::Threading::CREATE_NO_WINDOW | crate::power::First::flags()).0);
        let mut child = program
            .args(["-hide_banner", "-v", "error", "-y"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(if answers { Stdio::piped() } else { Stdio::null() })
            .stderr(Stdio::piped())
            // This one says a lot, whatever FFmpeg is told.
            .env("SVT_LOG", "1")
            .spawn()?;
        let mut from = child.stderr.take();
        let said = thread::spawn(move || {
            // The beginning says what was wrong. The rest is read all the same, or it would wait.
            let (mut said, mut part) = (Vec::new(), [0; 4096]);
            while let Some(count) = from.as_mut().and_then(|f| f.read(&mut part).ok()).filter(|c| *c > 0) {
                if said.len() < 4096 {
                    said.extend(&part[..count]);
                }
            }
            String::from_utf8_lossy(&said).into_owned()
        });
        Ok(Run { input: child.stdin.take(), output: child.stdout.take(), child, said: Some(said) })
    }
}

/// What it writes when it is started like this. Nothing if it fails, or takes too long.
fn answer(file: &Path, args: &[&str], input: &[u8]) -> Option<String> {
    let mut child = program(file).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let (mut to, mut from) = (child.stdin.take()?, child.stdout.take()?);
    let input = input.to_owned();
    thread::spawn(move || to.write_all(&input));
    let (tell, told) = channel();
    thread::spawn(move || {
        let mut all = Vec::new();
        _ = from.read_to_end(&mut all);
        _ = tell.send(String::from_utf8_lossy(&all).into_owned());
    });
    let all = told.recv_timeout(ANSWER);
    if all.is_err() {
        _ = child.kill();
    }
    child.wait().ok().filter(|status| status.success()).and(all.ok())
}

/// Whether it encodes three black pictures.
fn works(file: &Path, tool: &Tool) -> bool {
    let wish = Wish { size: (640, 360), fps: 30, quality: Quality::Picture(65), key: 2, effort: Effort::Normal, profile: "" };
    let args: Vec<String> = "-v error -f rawvideo -pix_fmt nv12 -s 640x360 -framerate 30 -i pipe:0".split(' ').map(str::to_owned).chain(tool.arguments(&wish, &[])).chain(["-f", "null", "-"].map(str::to_owned)).collect();
    answer(file, &args.iter().map(String::as_str).collect::<Vec<_>>(), &vec![0; 640 * 360 * 3 / 2 * 3]).is_some()
}

/// FFmpeg at work. Dropped, it is stopped.
pub struct Run {
    child: Child,
    pub input: Option<ChildStdin>,
    pub output: Option<ChildStdout>,
    said: Option<JoinHandle<String>>,
}

impl Run {
    /// Ends it now.
    pub fn stop(&mut self) {
        _ = self.child.kill();
    }

    /// Waits until it is done with what it was given, or says why it is not.
    pub fn finish(mut self, patience: Duration) -> Result<(), String> {
        self.input = None;
        let until = Instant::now() + patience;
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
                Ok(None) => return Err("FFmpeg did not get done with it".into()),
                Err(e) => return Err(format!("FFmpeg: {e}")),
            }
        };
        let said = self.said.take().and_then(|s| s.join().ok()).unwrap_or_default();
        if status.success() { Ok(()) } else { Err(why(&said)) }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // Nothing happens to one that has ended.
        _ = self.child.kill();
        _ = self.child.wait();
    }
}

/// The first thing it said, without the part of it that said so.
fn why(said: &str) -> String {
    let line = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it ended, and did not say why");
    let line = if line.starts_with('[') { line.split_once("] ").map_or(line, |(_, rest)| rest) } else { line };
    format!("FFmpeg: {line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_only_looked_for_where_it_belongs() {
        assert_eq!(candidates(Path::new("C:/tools/my.exe")), [PathBuf::from("C:/tools/my.exe")], "the one that was chosen, and no other");
        assert!(candidates(Path::new("")).iter().all(|f| f.is_absolute() && f.ends_with(NAME)));
        let other = if cfg!(windows) { "C:/Windows/System32/where.exe" } else { "/bin/ls" };
        assert!(Ffmpeg::ask(Path::new(other)).is_none(), "another program");
    }

    #[test]
    fn it_says_why() {
        assert_eq!(why("[libx264 @ 0000020c] width not divisible by 2\nmore"), "FFmpeg: width not divisible by 2");
        assert_eq!(why("\n"), "FFmpeg: it ended, and did not say why");
    }
}
