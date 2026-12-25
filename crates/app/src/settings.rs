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
use rusty_core::{Codec, Effort};
use rusty_win::encode::{Quality, Settings as Encoding};
use rusty_win::{ask, clock, secret};
use serde::{Deserialize, Serialize};

use crate::library::{self, FIRST, Shelf};
use crate::stream::Goal;
use crate::ui::Layout;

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

    /// Whether it accepts such a stream.
    pub fn takes(self, codec: Codec) -> bool {
        codec == Codec::H264 || matches!(self, Self::YouTube | Self::Other)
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

/// How a picture is encoded.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Coding {
    pub codec: Codec,
    /// What Windows calls the encoder; empty for the best there is.
    pub by: String,
    /// How high the picture is; 0 for as high as it is for all.
    pub height: u32,
    /// In thousand bits a second.
    pub rate: u32,
    /// Seconds from one key picture to the next.
    pub key: u32,
    pub effort: Effort,
}

impl Default for Coding {
    fn default() -> Self {
        Self { codec: Codec::H264, by: String::new(), height: 0, rate: 6000, key: 2, effort: Effort::Normal }
    }
}

impl Coding {
    fn mend(&mut self) {
        self.rate = self.rate.clamp(300, 200_000);
        self.key = self.key.clamp(1, 10);
        mend_height(&mut self.height);
    }
}

fn mend_height(height: &mut u32) {
    if *height > 0 {
        *height = (*height).max(120);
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
    /// How the stream is encoded for it, if not as for the others.
    #[serde(default)]
    pub own: Option<Coding>,
}

impl Destination {
    pub fn title(&self) -> &str {
        if self.name.trim().is_empty() { self.platform.name() } else { self.name.trim() }
    }

    pub fn address(&self) -> Option<Address> {
        Address::parse(if self.server.trim().is_empty() { self.platform.server() } else { &self.server })
    }

    /// Where to stream to, or what is missing.
    fn goal(&self, encoding: Encoding) -> Result<Goal, String> {
        let title = self.title();
        let address = self.address().ok_or_else(|| format!("{title}: the server has to look like rtmps://live.example.com/app"))?;
        if self.sealed.is_empty() {
            return Err(format!("{title}: the stream key is missing."));
        }
        let key = secret::open(&self.sealed).ok_or_else(|| format!("{title}: the stream key was saved by another user or on another computer. Enter it again."))?;
        Ok(Goal { id: self.id, encoding, address, key })
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub fps: u32,
    /// How high the picture is that is streamed and recorded; 0 for as high as the canvas.
    pub height: u32,
    pub destinations: Vec<Destination>,
    /// For all platforms that have no other.
    pub stream: Coding,
    pub folder: PathBuf,
    pub record: Coding,
    /// Recordings are what the stream is: one encoder makes both.
    pub record_stream: bool,
    /// Recordings have the rate of `record`, rather than what their pictures need for `quality`.
    pub steady: bool,
    /// From 0 to 100.
    pub quality: u32,
}

/// What the user set for the program itself, whatever the profile.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// The names of the profile and of the scene collection that are used.
    pub profile: String,
    pub collection: String,
    /// How large the window was, and whether it was maximized.
    pub window: (u32, u32, bool),
    pub layout: Layout,
    pub theme: String,
    /// How large everything in the window is, in hundredths.
    pub zoom: u32,
    /// The window is left out of what displays show.
    pub hidden: bool,
    pub on_top: bool,
    pub toolbar: bool,
    pub status_bar: bool,
    pub source_icons: bool,
    /// The scenes are shown as pictures.
    pub scene_grid: bool,
    /// The channels of the mixer stand beside each other.
    pub mixer_upright: bool,
    pub snap: Snap,
    pub ask_start_stream: bool,
    pub ask_stop_stream: bool,
    pub ask_stop_record: bool,
    /// Begins to record when a stream begins.
    pub record_streams: bool,
    /// Goes on recording when the stream ends.
    pub keep_recording: bool,
}

/// What the edges of a source snap to on the canvas.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Snap {
    pub on: bool,
    pub edges: bool,
    pub centre: bool,
    pub sources: bool,
    /// How near it has to be, in units of the window.
    pub reach: f32,
}

impl Default for Snap {
    fn default() -> Self {
        Self { on: true, edges: true, centre: true, sources: true, reach: 8.0 }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            profile: FIRST.into(),
            collection: FIRST.into(),
            window: (1280, 800, false),
            layout: Layout::default(),
            theme: crate::look::TONES[0].name.into(),
            zoom: 100,
            hidden: false,
            on_top: false,
            toolbar: true,
            status_bar: true,
            source_icons: true,
            scene_grid: false,
            mixer_upright: true,
            snap: Snap::default(),
            ask_start_stream: false,
            ask_stop_stream: false,
            ask_stop_record: false,
            record_streams: false,
            keep_recording: false,
        }
    }
}

impl Prefs {
    /// Makes what was edited by hand right.
    fn mended(mut self) -> Self {
        self.window = (self.window.0.clamp(900, 8192), self.window.1.clamp(600, 8192), self.window.2);
        self.zoom = self.zoom.clamp(75, 200);
        self.layout = self.layout.mended();
        self.snap.reach = if self.snap.reach.is_finite() { self.snap.reach.clamp(1.0, 50.0) } else { 8.0 };
        for name in [&mut self.profile, &mut self.collection] {
            *name = library::clean(name).unwrap_or_else(|| FIRST.into());
        }
        self
    }
}

impl Default for Settings {
    fn default() -> Self {
        let folder = ask::videos().unwrap_or_else(|| PathBuf::from(".")).join("RustyObs");
        Self { fps: 60, height: 0, destinations: Vec::new(), stream: Coding::default(), folder, record: Coding { rate: 40_000, ..Coding::default() }, record_stream: false, steady: false, quality: 65 }
    }
}

impl Settings {
    /// Makes what was edited by hand right.
    fn mended(mut self) -> Self {
        self.fps = self.fps.clamp(10, 240);
        self.quality = self.quality.clamp(20, 95);
        mend_height(&mut self.height);
        [&mut self.stream, &mut self.record].into_iter().chain(self.destinations.iter_mut().filter_map(|d| d.own.as_mut())).for_each(Coding::mend);
        let mut seen = std::collections::HashSet::new();
        self.destinations.retain(|d| seen.insert(d.id));
        self
    }

    pub fn add_destination(&mut self, platform: Platform) {
        let id = self.destinations.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        self.destinations.push(Destination { id, platform, name: String::new(), server: String::new(), sealed: String::new(), on: true, own: None });
    }

    /// How large a picture of this height is, never larger than the canvas. 0 for as high as for all.
    pub fn size(&self, height: u32, canvas: Size) -> Size {
        let height = if height == 0 { self.height } else { height };
        if height == 0 || height >= canvas.1 {
            return canvas;
        }
        let wide = (u64::from(canvas.0) * u64::from(height) / u64::from(canvas.1)) as u32;
        ((wide + 1) & !1, height & !1)
    }

    /// How the stream is encoded for a platform: as it is for all, unless it has its own way or does not
    /// take what the others get.
    pub fn coding(&self, destination: &Destination) -> Coding {
        let coding = destination.own.as_ref().unwrap_or(&self.stream).clone();
        if destination.platform.takes(coding.codec) { coding } else { Coding { codec: Codec::H264, by: String::new(), ..coding } }
    }

    fn encoding(&self, coding: &Coding, canvas: Size) -> Encoding {
        let Coding { codec, by, height, rate, key, effort } = coding.clone();
        Encoding { codec, by, size: self.size(height, canvas), fps: self.fps, quality: Quality::Steady(rate * 1000), key, effort }
    }

    /// Where a stream goes and how, or what is missing.
    pub fn goal(&self, destination: &Destination, canvas: Size) -> Result<Goal, String> {
        destination.goal(self.encoding(&self.coding(destination), canvas))
    }

    pub fn recording(&self, canvas: Size) -> Encoding {
        if self.record_stream {
            return self.encoding(&self.stream, canvas);
        }
        let like = self.encoding(&self.record, canvas);
        if self.steady { like } else { Encoding { quality: Quality::Picture(self.quality), ..like } }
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
pub fn load(home: &Path, trouble: &mut Vec<String>) -> Result<(Prefs, Project, Settings), String> {
    let prefs = read(&prefs_file(home), |bytes| serde_json::from_slice::<Prefs>(bytes).ok(), trouble)?.unwrap_or_default().mended();
    let project = load_scenes(home, &prefs.collection, trouble)?;
    let settings = load_profile(home, &prefs.profile, trouble)?;
    Ok((prefs, project, settings))
}

fn prefs_file(home: &Path) -> PathBuf {
    home.join("rustyobs.json")
}

/// What a new scene collection has.
pub fn new_scenes() -> Project {
    let mut project = Project::new((1920, 1080));
    // Not a microphone: nobody is listened to who did not ask for it.
    project.add_global("Desktop Audio", Source::Desktop { device: None });
    project
}

pub fn load_scenes(home: &Path, name: &str, trouble: &mut Vec<String>) -> Result<Project, String> {
    Ok(read(&Shelf::Scenes.file(home, name), Project::parse, trouble)?.unwrap_or_else(new_scenes))
}

pub fn load_profile(home: &Path, name: &str, trouble: &mut Vec<String>) -> Result<Settings, String> {
    Ok(read(&Shelf::Profiles.file(home, name), parse_profile, trouble)?.unwrap_or_default().mended())
}

pub fn parse_profile(bytes: &[u8]) -> Option<Settings> {
    serde_json::from_slice(bytes).ok()
}

enum Job {
    Write(PathBuf, Vec<u8>),
    /// Everything before it is written: says so.
    Done(Sender<()>),
}

/// Writes in the background, and finishes before it is gone.
pub struct Saver {
    todo: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
    home: PathBuf,
    trouble: Arc<Mutex<Option<String>>>,
}

impl Saver {
    pub fn new(home: PathBuf) -> Self {
        let (todo, next) = channel::<Job>();
        let trouble: Arc<Mutex<Option<String>>> = Arc::default();
        let told = trouble.clone();
        let worker = thread::spawn(move || {
            let mut failed = HashMap::new();
            let mut write = |file: PathBuf, data: Vec<u8>| {
                let done = file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| write_whole(&file, &data));
                *told.lock().unwrap() = done.as_ref().err().map(|e| format!("{} cannot be saved: {e}", file.display()));
                if done.is_ok() { failed.remove(&file) } else { failed.insert(file, data) };
            };
            for job in next {
                match job {
                    Job::Write(file, data) => write(file, data),
                    Job::Done(tell) => _ = tell.send(()),
                }
            }
            // The last chance for what is still only here.
            std::mem::take(&mut failed).into_iter().for_each(|(file, data)| _ = write_whole(&file, &data).map_err(|e| *told.lock().unwrap() = Some(format!("{} cannot be saved: {e}", file.display()))));
        });
        Self { todo: Some(todo), worker: Some(worker), home, trouble }
    }

    /// Why something was not saved, said once. The next change tries again.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().take()
    }

    pub fn save(&self, prefs: &Prefs, project: &Project, settings: &Settings) {
        self.write(prefs_file(&self.home), prefs);
        self.write(Shelf::Scenes.file(&self.home, &prefs.collection), project);
        self.write(Shelf::Profiles.file(&self.home, &prefs.profile), settings);
    }

    pub fn write(&self, file: PathBuf, what: &impl Serialize) {
        if let (Some(todo), Ok(data)) = (&self.todo, serde_json::to_vec_pretty(what)) {
            _ = todo.send(Job::Write(file, data));
        }
    }

    /// Waits until everything is written.
    pub fn wait(&self) {
        let (tell, told) = channel();
        if let Some(todo) = &self.todo {
            _ = todo.send(Job::Done(tell));
            _ = told.recv();
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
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
        let prefs = Prefs { profile: "Fast".into(), collection: "Show".into(), ..Prefs::default() };
        Saver::new(home.clone()).save(&prefs, &project, &settings);
        let file = Shelf::Profiles.file(&home, "Fast");
        assert!(!fs::read_to_string(&file).unwrap().contains("sk_secret"));
        let mut trouble = Vec::new();
        assert_eq!(load(&home, &mut trouble).unwrap(), (prefs, project, settings.clone()));
        let goal = settings.goal(&settings.destinations[0], (1280, 720)).unwrap();
        assert_eq!((goal.key.as_str(), goal.address.encrypted), ("sk_secret", true));
        // Damaged: kept, and said.
        fs::write(&file, "{ not json").unwrap();
        assert_eq!(load(&home, &mut trouble).unwrap().2, Settings::default());
        let kept = fs::read_dir(Shelf::Profiles.folder(&home)).unwrap().any(|f| f.unwrap().file_name().to_string_lossy().starts_with("Fast.damaged"));
        assert!(trouble.len() == 1 && kept);
        assert_eq!(Shelf::Profiles.names(&home, FIRST), [FIRST], "it is not in the list");
        // Held by another program: nothing is taken for new, and nothing is written over.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(Shelf::Scenes.file(&home, "Show")).unwrap();
        assert!(load(&home, &mut trouble).unwrap_err().contains("cannot be read"));
        drop(held);
        assert_eq!(load(&home, &mut trouble).unwrap().1.scenes.len(), 2);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn every_platform_is_encrypted_and_says_what_is_missing() {
        for platform in Platform::ALL.into_iter().filter(|p| *p != Platform::Other) {
            assert!(Address::parse(platform.server()).unwrap().encrypted);
        }
        let mut settings = Settings::default();
        settings.add_destination(Platform::Other);
        assert!(settings.goal(&settings.destinations[0], (1280, 720)).err().unwrap().contains("rtmps://"));
        settings.destinations[0].server = "rtmp://127.0.0.1/live".into();
        assert!(settings.goal(&settings.destinations[0], (1280, 720)).err().unwrap().contains("key is missing"));
    }

    #[test]
    fn a_picture_is_never_larger_than_the_canvas() {
        let mut settings = Settings { height: 1080, ..Settings::default() };
        assert_eq!((settings.size(0, (2560, 1440)), settings.size(0, (1280, 720))), ((1920, 1080), (1280, 720)));
        assert_eq!(settings.size(720, (2560, 1440)), (1280, 720), "its own height counts");
        settings.height = 720;
        assert_eq!(settings.size(0, (1080, 1920)), (406, 720));
    }

    #[test]
    fn each_platform_gets_what_it_takes() {
        let mut settings = Settings { stream: Coding { codec: Codec::Hevc, by: "One for H.265".into(), rate: 9000, ..Coding::default() }, ..Settings::default() };
        [Platform::Twitch, Platform::YouTube, Platform::Kick].into_iter().for_each(|p| settings.add_destination(p));
        settings.destinations[2].own = Some(Coding { rate: 3000, height: 480, ..Coding::default() });
        let all: Vec<Coding> = settings.destinations.iter().map(|d| settings.coding(d)).collect();
        assert_eq!((all[0].codec, all[0].by.as_str(), all[0].rate), (Codec::H264, "", 9000), "not an encoder for something else");
        assert_eq!(all[1], settings.stream);
        assert_eq!((all[2].codec, all[2].rate, all[2].height), (Codec::H264, 3000, 480));
        // A recording is the stream, or has its own way.
        settings.record_stream = true;
        assert_eq!((settings.recording((1920, 1080)).codec, settings.recording((1920, 1080)).quality), (Codec::Hevc, Quality::Steady(9_000_000)));
        settings.record_stream = false;
        assert_eq!((settings.recording((1920, 1080)).codec, settings.recording((1920, 1080)).quality), (Codec::H264, Quality::Picture(65)));
    }
}
