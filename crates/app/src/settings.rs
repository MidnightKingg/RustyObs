//! What is set once: where a stream goes, how good it is, and where recordings are kept.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusty_core::project::{Project, Size, Source, write_whole};
use rusty_core::rtmp::Address;
use rusty_win::h264::{Quality, Settings as Encoding};
use rusty_win::{ask, clock, secret};
use serde::{Deserialize, Serialize};

use crate::stream::Goal;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    #[default]
    Twitch,
    YouTube,
    Kick,
    Other,
}

impl Platform {
    pub const ALL: [Self; 4] = [Self::Twitch, Self::YouTube, Self::Kick, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::Twitch => "Twitch",
            Self::YouTube => "YouTube",
            Self::Kick => "Kick",
            Self::Other => "Other",
        }
    }

    /// Its server, encrypted.
    pub fn server(self) -> &'static str {
        match self {
            // Twitch sends each stream on to the nearest of its servers from here.
            Self::Twitch => "rtmps://ingest.global-contribute.live-video.net/app",
            Self::YouTube => "rtmps://a.rtmps.youtube.com/live2",
            Self::Kick => "rtmps://fa723fc1b171.global-contribute.live-video.net/app",
            Self::Other => "",
        }
    }

    pub fn where_is_the_key(self) -> &'static str {
        match self {
            Self::Twitch => "On twitch.tv: Creator Dashboard, Settings, Stream.",
            Self::YouTube => "In YouTube Studio: Create, Go live, Stream.",
            Self::Kick => "On kick.com: Creator Dashboard, Settings, Stream key. If the server shown there is another one, enter it here.",
            Self::Other => "The platform tells you its server and your key. Enter the key only in its own field: the server is saved as it is.",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Destination {
    pub id: u64,
    pub platform: Platform,
    #[serde(default)]
    pub name: String,
    /// Empty: that of the platform.
    #[serde(default)]
    pub server: String,
    /// The key, sealed by Windows for this user of this computer.
    #[serde(default)]
    pub sealed: String,
    #[serde(default)]
    pub on: bool,
}

impl Destination {
    pub fn title(&self) -> &str {
        if self.name.trim().is_empty() { self.platform.name() } else { self.name.trim() }
    }

    pub fn address(&self) -> Option<Address> {
        Address::parse(if self.server.trim().is_empty() { self.platform.server() } else { &self.server })
    }

    /// Where to stream to, or what is missing.
    pub fn goal(&self) -> Result<Goal, String> {
        let title = self.title();
        let address = self.address().ok_or_else(|| format!("{title}: the server has to look like rtmps://live.example.com/app"))?;
        if self.sealed.is_empty() {
            return Err(format!("{title}: the stream key is missing."));
        }
        let key = secret::open(&self.sealed).ok_or_else(|| format!("{title}: the stream key was saved by another user or on another computer. Enter it again."))?;
        Ok(Goal { id: self.id, address, key })
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub fps: u32,
    pub destinations: Vec<Destination>,
    /// How high the picture of the stream is; 0 for as high as the canvas.
    pub stream_height: u32,
    /// Of the stream, in thousand bits a second.
    pub stream_rate: u32,
    pub folder: PathBuf,
    /// Of recordings, from 0 to 100.
    pub quality: u32,
    /// The window is left out of what displays show.
    pub hidden: bool,
    /// How large the window was, and whether it was maximized.
    pub window: (u32, u32, bool),
}

impl Default for Settings {
    fn default() -> Self {
        let folder = ask::videos().unwrap_or_else(|| PathBuf::from(".")).join("RustyObs");
        Self { fps: 60, destinations: Vec::new(), stream_height: 0, stream_rate: 6000, folder, quality: 65, hidden: false, window: (1280, 800, false) }
    }
}

impl Settings {
    /// Makes what was edited by hand right.
    fn mended(mut self) -> Self {
        self.fps = self.fps.clamp(10, 240);
        self.stream_rate = self.stream_rate.clamp(300, 50_000);
        self.quality = self.quality.clamp(20, 95);
        if self.stream_height > 0 {
            self.stream_height = self.stream_height.max(120);
        }
        self.window = (self.window.0.clamp(900, 8192), self.window.1.clamp(600, 8192), self.window.2);
        let mut seen = std::collections::HashSet::new();
        self.destinations.retain(|d| seen.insert(d.id));
        self
    }

    pub fn add_destination(&mut self, platform: Platform) {
        let id = self.destinations.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        self.destinations.push(Destination { id, platform, name: String::new(), server: String::new(), sealed: String::new(), on: true });
    }

    /// How large the picture of the stream is, never larger than the canvas.
    pub fn stream_size(&self, canvas: Size) -> Size {
        if self.stream_height == 0 || self.stream_height >= canvas.1 {
            return canvas;
        }
        let wide = (u64::from(canvas.0) * u64::from(self.stream_height) / u64::from(canvas.1)) as u32;
        ((wide + 1) & !1, self.stream_height & !1)
    }

    pub fn stream(&self, canvas: Size) -> Encoding {
        Encoding { size: self.stream_size(canvas), fps: self.fps, quality: Quality::Steady(self.stream_rate * 1000) }
    }

    pub fn recording(&self, canvas: Size) -> Encoding {
        Encoding { size: canvas, fps: self.fps, quality: Quality::Picture(self.quality) }
    }
}

/// How long a file may be held by another program.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 5 });

/// The folder that everything is kept in.
pub fn home() -> PathBuf {
    let own = std::env::var_os("RUSTYOBS_HOME").map(PathBuf::from);
    own.or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("RustyObs"))).unwrap_or_else(|| PathBuf::from("."))
}

/// Reads a file with `parse`. One that cannot be understood is kept under another name, and `trouble`
/// says so. One that is there but cannot be read, as while it is backed up, is an error: the next save
/// would write over it.
fn read<T>(file: &Path, parse: impl Fn(&[u8]) -> Option<T>, trouble: &mut Vec<String>) -> Result<Option<T>, String> {
    let cannot = |what: &str, e: std::io::Error| format!("{} cannot be {what}: {e}\n\nRustyObs does not start without it, so that nothing in it is lost.", file.display());
    let until = Instant::now() + PATIENCE;
    let bytes = loop {
        match fs::read(file) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) if Instant::now() > until => return Err(cannot("read", e)),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    };
    let parsed = parse(&bytes);
    if parsed.is_none() {
        let kept = file.with_extension(format!("damaged {}.json", clock::today()));
        fs::rename(file, &kept).map_err(|e| cannot("kept under another name, though it is damaged", e))?;
        trouble.push(format!("{} was damaged. It is kept as {}, and RustyObs starts with a new one.", file.display(), kept.display()));
    }
    Ok(parsed)
}

/// What was saved the last time, or what a new user begins with.
pub fn load(home: &Path, trouble: &mut Vec<String>) -> Result<(Project, Settings), String> {
    let project = read(&home.join("project.json"), Project::parse, trouble)?.unwrap_or_else(|| {
        let mut project = Project::new((1920, 1080));
        // Not a microphone: nobody is listened to who did not ask for it.
        project.add_input(Source::Desktop { device: None }, project.whole());
        project
    });
    let settings = read(&home.join("settings.json"), |bytes| serde_json::from_slice::<Settings>(bytes).ok(), trouble)?.unwrap_or_default();
    Ok((project, settings.mended()))
}

/// Writes in the background, and finishes before it is gone.
pub struct Saver {
    todo: Option<Sender<(PathBuf, Vec<u8>)>>,
    worker: Option<JoinHandle<()>>,
    home: PathBuf,
    trouble: Arc<Mutex<Option<String>>>,
}

impl Saver {
    pub fn new(home: PathBuf) -> Self {
        let (todo, next) = channel::<(PathBuf, Vec<u8>)>();
        let trouble: Arc<Mutex<Option<String>>> = Arc::default();
        let told = trouble.clone();
        let worker = thread::spawn(move || {
            let mut failed = HashMap::new();
            let mut write = |file: PathBuf, data: Vec<u8>| {
                let done = file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| write_whole(&file, &data));
                *told.lock().unwrap() = done.as_ref().err().map(|e| format!("{} cannot be saved: {e}", file.display()));
                if done.is_ok() { failed.remove(&file) } else { failed.insert(file, data) };
            };
            next.into_iter().for_each(|(file, data)| write(file, data));
            // The last chance for what is still only here.
            std::mem::take(&mut failed).into_iter().for_each(|(file, data)| _ = write_whole(&file, &data).map_err(|e| *told.lock().unwrap() = Some(format!("{} cannot be saved: {e}", file.display()))));
        });
        Self { todo: Some(todo), worker: Some(worker), home, trouble }
    }

    /// Why something was not saved, said once. The next change tries again.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().take()
    }

    pub fn save(&self, project: &Project, settings: &Settings) {
        let Some(todo) = &self.todo else { return };
        if let (Ok(project), Ok(settings)) = (serde_json::to_vec_pretty(project), serde_json::to_vec_pretty(settings)) {
            _ = todo.send((self.home.join("project.json"), project));
            _ = todo.send((self.home.join("settings.json"), settings));
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.todo = None;
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
        // The window is gone, but this must not go unsaid.
        if let Some(why) = self.trouble() {
            ask::tell(&why);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    #[test]
    fn what_is_saved_is_loaded_and_holds_no_key() {
        let home = std::env::temp_dir().join(format!("rustyobs-settings-{}", std::process::id()));
        let mut settings = Settings::default();
        settings.add_destination(Platform::Kick);
        settings.destinations[0].sealed = secret::seal("sk_secret").unwrap();
        let mut project = Project::new((1280, 720));
        project.add_scene();
        Saver::new(home.clone()).save(&project, &settings);
        let text = fs::read_to_string(home.join("settings.json")).unwrap();
        assert!(!text.contains("sk_secret"));
        let mut trouble = Vec::new();
        assert_eq!(load(&home, &mut trouble).unwrap(), (project, settings.clone()));
        let goal = settings.destinations[0].goal().unwrap();
        assert_eq!((goal.key.as_str(), goal.address.encrypted), ("sk_secret", true));
        // Damaged: kept, and said.
        fs::write(home.join("settings.json"), "{ not json").unwrap();
        assert_eq!(load(&home, &mut trouble).unwrap().1, Settings::default());
        let kept = fs::read_dir(&home).unwrap().any(|f| f.unwrap().file_name().to_string_lossy().starts_with("settings.damaged"));
        assert!(trouble.len() == 1 && kept);
        // Held by another program: nothing is taken for new, and nothing is written over.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(home.join("project.json")).unwrap();
        assert!(load(&home, &mut trouble).unwrap_err().contains("cannot be read"));
        drop(held);
        assert_eq!(load(&home, &mut trouble).unwrap().0.scenes.len(), 2);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn every_platform_is_encrypted_and_says_what_is_missing() {
        for platform in Platform::ALL.into_iter().filter(|p| *p != Platform::Other) {
            assert!(Address::parse(platform.server()).unwrap().encrypted);
        }
        let mut settings = Settings::default();
        settings.add_destination(Platform::Other);
        assert!(settings.destinations[0].goal().err().unwrap().contains("rtmps://"));
        settings.destinations[0].server = "rtmp://127.0.0.1/live".into();
        assert!(settings.destinations[0].goal().err().unwrap().contains("key is missing"));
    }

    #[test]
    fn the_stream_is_never_larger_than_the_canvas() {
        let mut settings = Settings { stream_height: 1080, ..Settings::default() };
        assert_eq!((settings.stream_size((2560, 1440)), settings.stream_size((1280, 720))), ((1920, 1080), (1280, 720)));
        settings.stream_height = 720;
        assert_eq!(settings.stream_size((1080, 1920)), (406, 720));
    }
}
