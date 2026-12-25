//! What is set once: where a stream goes, how good it is, and where recordings are kept.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};

use rusty_core::project::{Project, Size, Source, write_whole};
use rusty_core::rtmp::Address;
use rusty_win::h264::{Quality, Settings as Encoding};
use rusty_win::{ask, secret};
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
            Self::Other => "The platform tells you its server and your key.",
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

/// The folder that everything is kept in.
pub fn home() -> PathBuf {
    let own = std::env::var_os("RUSTYOBS_HOME").map(PathBuf::from);
    own.or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("RustyObs"))).unwrap_or_else(|| PathBuf::from("."))
}

/// Reads a file with `parse`. One that cannot be understood is kept under another name, and `trouble`
/// says so.
fn read<T>(file: &Path, parse: impl Fn(&[u8]) -> Option<T>, trouble: &mut Vec<String>) -> Option<T> {
    let bytes = fs::read(file).ok()?;
    let parsed = parse(&bytes);
    if parsed.is_none() {
        let kept = file.with_extension("damaged.json");
        _ = fs::rename(file, &kept);
        trouble.push(format!("{} was damaged. It is kept as {}, and RustyObs starts with a new one.", file.display(), kept.display()));
    }
    parsed
}

/// What was saved the last time, or what a new user begins with.
pub fn load(home: &Path, trouble: &mut Vec<String>) -> (Project, Settings) {
    let project = read(&home.join("project.json"), Project::parse, trouble).unwrap_or_else(|| {
        let mut project = Project::new((1920, 1080));
        // Not a microphone: nobody is listened to who did not ask for it.
        project.add_input(Source::Desktop { device: None }, project.whole());
        project
    });
    let settings = read(&home.join("settings.json"), |bytes| serde_json::from_slice::<Settings>(bytes).ok(), trouble).unwrap_or_default();
    (project, settings.mended())
}

/// Writes in the background, and finishes before it is gone.
pub struct Saver {
    todo: Option<Sender<(PathBuf, Vec<u8>)>>,
    worker: Option<JoinHandle<()>>,
    home: PathBuf,
}

impl Saver {
    pub fn new(home: PathBuf) -> Self {
        let (todo, next) = channel::<(PathBuf, Vec<u8>)>();
        let worker = thread::spawn(move || {
            for (file, data) in next {
                // shortcut: a full disk is not reported here, the next change tries again.
                _ = file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| write_whole(&file, &data));
            }
        });
        Self { todo: Some(todo), worker: Some(worker), home }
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
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(load(&home, &mut trouble), (project, settings.clone()));
        let goal = settings.destinations[0].goal().unwrap();
        assert_eq!((goal.key.as_str(), goal.address.encrypted), ("sk_secret", true));
        // Damaged: kept, and said.
        fs::write(home.join("settings.json"), "{ not json").unwrap();
        assert_eq!(load(&home, &mut trouble).1, Settings::default());
        assert!(trouble.len() == 1 && home.join("settings.damaged.json").exists());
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
