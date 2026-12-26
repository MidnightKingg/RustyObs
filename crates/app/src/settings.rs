//! What is set once: where a stream goes, how good it is, and where recordings are kept.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusty_core::project::{ALL_TRACKS, Project, Size, Source, write_whole};
use rusty_core::rtmp::Address;
use rusty_core::codec::{Recorded, Wish, recorded, streamed};
use rusty_core::keys::{Act, Hotkey};
use rusty_core::naming::{USUAL, file_name};
use rusty_core::{Codec, Container, Effort, Quality, TRACKS};
use rusty_win::encode::{Backend, Settings as Encoding};
use rusty_win::ffmpeg::Ffmpeg;
use rusty_win::{ask, clock, desk, secret};
use serde::{Deserialize, Serialize};

use crate::film::{Film, Take};
use crate::library::{self, FIRST, Shelf};
use crate::look::Theme;
use crate::stage::Shows;
use crate::stream::Goal;
use crate::ui::{Layout, Tool};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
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

    /// Whether a server is its own, and not only one at the same company that anybody can rent.
    pub fn owns(self, host: &str) -> bool {
        match self {
            Self::Twitch => host == "ingest.global-contribute.live-video.net" || host.ends_with(".contribute.live-video.net") || host.ends_with(".twitch.tv"),
            Self::YouTube => host.ends_with(".youtube.com"),
            Self::Kick => Address::parse(self.server()).is_some_and(|own| own.host == host),
            Self::Other => false,
        }
    }

    /// Whether it accepts such a stream. Nobody knows what a server of the user's own takes.
    pub fn takes(self, codec: Codec) -> bool {
        match self {
            Self::Twitch | Self::Kick => codec == Codec::H264,
            Self::YouTube => matches!(codec, Codec::H264 | Codec::Hevc | Codec::Av1),
            Self::Other => streamed(codec).is_ok(),
        }
    }

    /// The most that the shorter side of a picture may have.
    fn side(self) -> u32 {
        match self {
            Self::Twitch | Self::Kick => 1080,
            Self::YouTube => 2160,
            Self::Other => u32::MAX,
        }
    }

    /// How many pictures a second it gets of as many as there are.
    pub fn fps(self, fps: u32) -> u32 {
        // None of them takes more than 60.
        if self == Self::Other { fps } else { fps / fps.div_ceil(60) }
    }

    /// The rate that it recommends, in thousand bits a second. YouTube's and Kick's own numbers, and for
    /// Twitch those that guides quote from it.
    fn rate(self, codec: Codec, side: u32, fps: u32) -> u32 {
        let [calm, fast] = match (self, side) {
            (Self::YouTube, 1441..) if codec == Codec::H264 => [42_000, 50_000],
            (Self::YouTube, 1081..=1440) if codec == Codec::H264 => [21_000, 34_000],
            (Self::YouTube, 721..=1080) if codec == Codec::H264 => [14_000, 17_000],
            (Self::YouTube, 481..=720) if codec == Codec::H264 => [8000; 2],
            (Self::YouTube, _) if codec == Codec::H264 => [4000; 2],
            (Self::YouTube, 1441..) => [30_000, 35_000],
            (Self::YouTube, 1081..=1440) => [15_000, 24_000],
            (Self::YouTube, 721..=1080) => [10_000, 12_000],
            (Self::YouTube, 481..=720) => [6000; 2],
            (Self::Kick, 721..) => [6000, 8000],
            (Self::Kick, 481..=720) => [4500, 6000],
            (_, 721..) => [4500, 6000],
            (_, 481..=720) => [3000, 4500],
            _ => [3000; 2],
        };
        if fps > 30 { fast } else { calm }
    }

    /// What is best for it, of what this computer can do. Nobody knows that for a server of the user's own.
    fn best(self, size: Size, fps: u32, backend: &Backend) -> Option<Coding> {
        if self == Self::Other {
            return None;
        }
        let side = size.0.min(size.1);
        let fits = side.min(self.side());
        let hardware = |codec: &Codec| self.takes(*codec) && backend.makers.iter().any(|m| m.codec == *codec && m.hardware);
        // A newer codec shows more for the same rate, if the processor does not have to do it. YouTube wants
        // 4K in AV1 cut into columns, which not every encoder does.
        let newer: &[Codec] = if fits > 1440 { &[Codec::Hevc] } else { &[Codec::Av1, Codec::Hevc] };
        let codec = newer.iter().copied().find(|c| hardware(c)).unwrap_or_default();
        let height = if fits < side { (u64::from(size.1) * u64::from(fits) / u64::from(side)) as u32 } else { 0 };
        Some(Coding { codec, height, rate: self.rate(codec, fits, self.fps(fps)), ..Coding::default() })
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
    /// What Windows or FFmpeg calls the encoder; empty for the best there is.
    pub by: String,
    /// The name of the profile, for a codec that has some. Only for recordings.
    pub profile: String,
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
        Self { codec: Codec::H264, by: String::new(), profile: String::new(), height: 0, rate: 6000, key: 2, effort: Effort::Normal }
    }
}

impl Coding {
    fn mend(&mut self) {
        self.rate = self.rate.clamp(300, 200_000);
        self.key = self.key.clamp(1, 10);
        mend_height(&mut self.height);
    }
}

/// How the stream to a platform is encoded.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// As it is best for the platform, on this computer.
    #[default]
    Best,
    /// As it is set for all.
    Shared,
    Own(Coding),
}

fn mend_height(height: &mut u32) {
    if *height > 0 {
        *height = (*height).max(120);
    }
}

/// Who can see a broadcast at YouTube, in its own words.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Privacy {
    #[default]
    Public,
    /// All who know the address.
    Unlisted,
    Private,
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Destination {
    pub id: u64,
    pub platform: Platform,
    /// The platform gives the key to who is logged in there: see `accounts`.
    pub account: bool,
    /// What a broadcast at YouTube is called, and who can see it.
    pub title: String,
    pub privacy: Privacy,
    pub name: String,
    /// Empty: that of the platform.
    pub server: String,
    /// The key, sealed by Windows for this user of this computer.
    pub sealed: String,
    pub on: bool,
    pub way: Way,
    /// The user wants to stream there although nothing on the way is encrypted.
    pub unencrypted: bool,
}

impl Destination {
    pub fn title(&self) -> &str {
        if self.name.trim().is_empty() { self.platform.name() } else { self.name.trim() }
    }

    /// The server that the user named. The key of an account only goes to the platform itself, whatever is written
    /// here: a profile can come from somebody else.
    pub fn own(&self) -> Option<Address> {
        Address::parse(&self.server).filter(|a| !self.account || self.platform == Platform::Twitch && a.encrypted && self.platform.owns(&a.host))
    }

    pub fn address(&self) -> Option<Address> {
        let usual = self.account || self.server.trim().is_empty();
        self.own().or_else(|| Address::parse(self.platform.server()).filter(|_| usual))
    }

    /// Where to stream to, or what is missing.
    fn goal(&self, encoding: Encoding) -> Result<Goal, String> {
        let title = self.title();
        let address = self.address().ok_or_else(|| format!("{title}: the server has to look like rtmps://live.example.com/app"))?;
        if !address.encrypted && !address.is_here() && !self.unencrypted {
            return Err(format!("{title}: this server is not encrypted, so others on the way could read your key and your stream. Use rtmps:// if there is one, or allow it: Settings, Stream."));
        }
        let key = match () {
            () if self.account => String::new(),
            () if self.sealed.is_empty() => return Err(format!("{title}: the stream key is missing.")),
            () => {
                secret::ask_again();
                secret::open(&self.sealed).ok_or_else(|| match secret::locked() {
                    true => format!("{title}: the stream key cannot be read, as your keyring is locked or missing."),
                    false => format!("{title}: the stream key was saved by another user or on another computer. Enter it again."),
                })?
            }
        };
        Ok(Goal { id: self.id, encoding, address, key, door: None, track: 0, delay: Duration::ZERO })
    }
}

/// One of the tracks that sounds are mixed into.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    /// What players call it in a recording; empty for nothing.
    pub name: String,
    /// In thousand bits a second.
    pub rate: u32,
}

/// Those that the encoder of Windows can make.
pub const SOUND_RATES: [u32; 4] = [96, 128, 160, 192];

impl Default for Track {
    fn default() -> Self {
        Self { name: String::new(), rate: 160 }
    }
}

/// What files are called.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    pub pattern: String,
    pub no_spaces: bool,
}

impl Default for Naming {
    fn default() -> Self {
        Self { pattern: USUAL.into(), no_spaces: false }
    }
}

impl Naming {
    pub fn name(&self, before: &str, after: &str, fps: u32, size: Size) -> String {
        let parts = [before.trim(), self.pattern.trim(), after.trim()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>();
        self.tidy(&file_name(&parts.join(" "), clock::date(), fps, size))
    }

    pub fn tidy(&self, name: &str) -> String {
        if self.no_spaces { name.replace(' ', "_") } else { name.into() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    #[default]
    Time,
    Size,
    Hand,
}

/// When a recording goes on in another file.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Split {
    pub on: bool,
    pub by: By,
    pub minutes: u32,
    pub megabytes: u32,
}

impl Default for Split {
    fn default() -> Self {
        Self { on: false, by: By::Time, minutes: 15, megabytes: 2000 }
    }
}

/// The replay buffer.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Replays {
    pub on: bool,
    pub seconds: u32,
    /// The most memory it may take.
    pub megabytes: u32,
    /// What the names of its files begin and end with.
    pub prefix: String,
    pub suffix: String,
}

impl Default for Replays {
    fn default() -> Self {
        Self { on: false, seconds: 20, megabytes: 512, prefix: "Replay".into(), suffix: String::new() }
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
    /// What kind of file a recording is.
    pub file: Container,
    /// Recordings are what the best of the streams is: one encoder makes both.
    pub record_stream: bool,
    /// Recordings have the rate of `record`, rather than what their pictures need for `quality`.
    pub steady: bool,
    /// From 0 to 100.
    pub quality: u32,
    pub tracks: [Track; TRACKS],
    /// Which of them viewers of the stream hear, counted from 0.
    pub stream_track: usize,
    /// Which of them are in recordings, a bit for each.
    pub record_tracks: u8,
    pub naming: Naming,
    pub split: Split,
    pub replay: Replays,
    /// By how many seconds viewers see everything later; 0 for as soon as it can be.
    pub delay: u32,
    /// The id of the device on which the user hears what is monitored; empty for the one Windows uses.
    pub monitor: String,
    pub hotkeys: Vec<Hotkey>,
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
    /// Where it was, on all displays together.
    pub place: Option<(i32, i32)>,
    pub layout: Layout,
    /// Layouts that the user kept.
    pub layouts: Vec<Layout>,
    /// The name of the theme, and those that the user made.
    pub theme: String,
    pub themes: Vec<Theme>,
    /// How fast things move; nothing for as Windows is set.
    pub motion: Option<Motion>,
    /// Which look of the program these are for: a file from before there were several has none.
    #[serde(default)]
    pub design: u32,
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
    pub studio: StudioMode,
    pub ask_start_stream: bool,
    pub ask_stop_stream: bool,
    pub ask_stop_record: bool,
    /// Which FFmpeg is used; empty for the one that is found.
    pub ffmpeg: PathBuf,
    /// Begins to record when a stream begins.
    pub record_streams: bool,
    /// Goes on recording when the stream ends.
    pub keep_recording: bool,
    /// The same for the replay buffer.
    pub replay_streams: bool,
    pub keep_replay: bool,
    pub hotkeys: When,
    pub decay: Decay,
    pub colors: Colors,
    /// An account was connected once, and the docks of the chat were shown.
    pub met_chat: bool,
    /// Where the user does not want to write to, of the chats that are connected.
    pub chat_not_to: Vec<Platform>,
    pub projectors: Projectors,
    /// What the virtual camera shows.
    pub camera: Shows,
    pub remote: Remote,
    pub timers: Timers,
    /// Looks for a newer version at each start, and does not tell of this one.
    pub updates: bool,
    pub skipped: String,
    pub live_delay: LiveDelay,
}

/// A plugin: a delay that is added and dropped while the stream runs.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveDelay {
    pub on: bool,
    pub seconds: u32,
}

impl Default for LiveDelay {
    fn default() -> Self {
        Self { on: false, seconds: 30 }
    }
}

impl LiveDelay {
    pub fn long(&self) -> Duration {
        Duration::from_secs(self.seconds.into())
    }
}

/// After how long the stream and the recording end by themselves.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Timers {
    pub stream: Timer,
    pub record: Timer,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Timer {
    pub seconds: u32,
    /// It starts by itself with each stream or recording.
    pub always: bool,
}

impl Default for Timer {
    fn default() -> Self {
        Self { seconds: 3600, always: false }
    }
}

impl Timer {
    pub fn long(&self) -> Duration {
        // One of nothing, from a file edited by hand, would end each stream at once.
        Duration::from_secs(self.seconds.max(1).into())
    }
}

/// The server for programs that control Umbercast, such as those for a Stream Deck.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    pub on: bool,
    pub port: u16,
    /// The password, encrypted by Windows.
    pub sealed: String,
}

impl Default for Remote {
    fn default() -> Self {
        // As in OBS: programs try this port first.
        Self { on: false, port: 4455, sealed: String::new() }
    }
}

/// How projectors are, and those that are opened with the program: what they show, and on which display.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Projectors {
    pub on_top: bool,
    pub hide_pointer: bool,
    pub keep: bool,
    pub open: Vec<(Shows, Option<String>)>,
}

/// When hotkeys do something.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    #[default]
    Always,
    /// Another program is in front.
    Behind,
    /// Umbercast is in front.
    InFront,
}

/// How fast a meter falls once a sound is over.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decay {
    #[default]
    Fast,
    Medium,
    Slow,
}

impl Decay {
    /// In decibels a second.
    pub fn speed(self) -> f32 {
        match self {
            Self::Fast => 24.0,
            Self::Medium => 12.0,
            Self::Slow => 8.5,
        }
    }
}

/// The colours that say something: around sources in the preview, and in the meters.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Colors {
    pub chosen: [u8; 3],
    /// A side that is cropped.
    pub cropped: [u8; 3],
    /// What the mouse is over.
    pub over: [u8; 3],
    pub quiet: [u8; 3],
    pub loud: [u8; 3],
    pub hot: [u8; 3],
}

impl Default for Colors {
    fn default() -> Self {
        Self { chosen: [0xE9, 0x81, 0x4F], cropped: [0x5D, 0xB8, 0x94], over: [0xEC, 0xE6, 0xD6], quiet: [0x4F, 0xA8, 0x85], loud: [0xF6, 0xAA, 0x44], hot: [0xE0, 0x3C, 0x52] }
    }
}

impl Colors {
    /// As they were in the first version, and are in other programs.
    pub const CLASSIC: Self = Self { chosen: [0xFF, 0x32, 0x42], cropped: [0x46, 0xD1, 0x7B], over: [0x4C, 0x8D, 0xFF], quiet: [0x3F, 0xBF, 0x5F], loud: [0xE0, 0xC0, 0x3A], hot: [0xE5, 0x4B, 0x4B] };
    pub const NEON: Self = Self { chosen: [0xFF, 0x3D, 0xCB], cropped: [0x7C, 0xFF, 0x6B], over: [0x3D, 0xE8, 0xFF], quiet: [0x3D, 0xE8, 0xFF], loud: [0xB0, 0x7C, 0xFF], hot: [0xFF, 0x3D, 0xCB] };
    /// Also apart for those who do not tell red from green.
    pub const APART: Self = Self { chosen: [0xE6, 0x9F, 0x00], cropped: [0xCC, 0x79, 0xA7], over: [0x56, 0xB4, 0xE9], quiet: [0x2B, 0x8A, 0xD6], loud: [0xF0, 0xE4, 0x42], hot: [0xD5, 0x5E, 0x00] };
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

/// One scene is made ready while viewers see another.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioMode {
    pub on: bool,
    /// What is changed in the scene that viewers see is only seen after the next transition.
    pub apart: bool,
    /// After a transition, the scene that was on is the one to be made ready.
    pub swap: bool,
    /// A double click on a scene shows it to viewers.
    pub double: bool,
    /// The preview is above the program instead of beside it.
    pub stacked: bool,
    /// Above both stands which is which.
    pub names: bool,
}

impl Default for StudioMode {
    fn default() -> Self {
        Self { on: false, apart: true, swap: true, double: true, stacked: false, names: true }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            profile: FIRST.into(),
            collection: FIRST.into(),
            window: (1280, 800, false),
            place: None,
            layout: Layout::default(),
            layouts: Vec::new(),
            theme: Theme::default().name,
            themes: Vec::new(),
            motion: None,
            design: DESIGN,
            zoom: 100,
            hidden: false,
            on_top: false,
            toolbar: true,
            status_bar: false,
            source_icons: true,
            scene_grid: true,
            mixer_upright: true,
            snap: Snap::default(),
            studio: StudioMode::default(),
            ask_start_stream: false,
            ask_stop_stream: false,
            ask_stop_record: false,
            ffmpeg: PathBuf::new(),
            record_streams: false,
            keep_recording: false,
            replay_streams: false,
            keep_replay: false,
            hotkeys: When::default(),
            decay: Decay::default(),
            colors: Colors::default(),
            met_chat: false,
            chat_not_to: Vec::new(),
            projectors: Projectors::default(),
            camera: Shows::Program,
            remote: Remote::default(),
            timers: Timers::default(),
            updates: true,
            skipped: String::new(),
            live_delay: LiveDelay::default(),
        }
    }
}

/// The smallest window.
pub const SMALLEST: (u32, u32) = (480, 320);
/// The look that this version has.
const DESIGN: u32 = 1;

/// How fast panels, buttons and pages get from one place or colour to another.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Off,
    Fast,
    Normal,
    Calm,
}

impl Motion {
    pub const ALL: [(Self, &str); 4] = [(Self::Off, "Off"), (Self::Fast, "Fast"), (Self::Normal, "Normal"), (Self::Calm, "Calm")];

    /// How long a small change takes.
    pub fn seconds(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Fast => 0.09,
            Self::Normal => 0.16,
            Self::Calm => 0.3,
        }
    }
}

/// A name that none of the others has: "Mine", "Mine 2" and so on.
pub fn another(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let names = std::iter::once(name.to_owned()).chain((2..).map(|n| format!("{name} {n}")));
    names.into_iter().find(|n| !taken(n)).unwrap_or_default()
}

impl Prefs {
    /// What the user chose here counts, whatever Windows is set to. Until then, Windows is asked.
    pub fn motion(&self) -> Motion {
        self.motion.unwrap_or_else(|| if desk::animations() { Motion::Normal } else { Motion::Off })
    }

    /// The theme that is chosen.
    pub fn look(&self) -> Theme {
        self.all_themes().into_iter().find(|t| t.name == self.theme).unwrap_or_default()
    }

    /// The user's own come first.
    pub fn all_themes(&self) -> Vec<Theme> {
        self.themes.iter().cloned().chain(Theme::all()).collect()
    }

    /// Adds a theme, under a name of its own, and puts it on.
    pub fn add_theme(&mut self, mut theme: Theme) {
        let name = if theme.name.trim().is_empty() { "Theme" } else { theme.name.trim() };
        theme.name = another(name, |name| self.all_themes().iter().any(|t| t.name == name));
        self.theme.clone_from(&theme.name);
        self.themes.push(theme);
    }

    /// The theme that is on, to be changed. One that comes with the program stays as it is: a copy is changed.
    pub fn own_theme(&mut self) -> &mut Theme {
        let at = self.themes.iter().position(|t| t.name == self.theme).unwrap_or_else(|| {
            let theme = self.look();
            self.add_theme(Theme { name: format!("My {}", theme.name), ..theme });
            self.themes.len() - 1
        });
        &mut self.themes[at]
    }

    pub fn all_layouts(&self) -> Vec<Layout> {
        Layout::ready().into_iter().chain(self.layouts.iter().cloned()).collect()
    }

    /// Keeps the layout as it is now, under a name of its own.
    pub fn keep_layout(&mut self) {
        self.layout.name = another("My Layout", |name| self.all_layouts().iter().any(|l| l.name == name));
        self.layouts.push(self.layout.clone());
    }

    /// Those of a version that looked different get the new look. How their panels were is kept.
    fn renewed(mut self) -> Self {
        if self.design < DESIGN {
            self.design = DESIGN;
            self.layouts.push(Layout { name: "Before the new look".into(), tools: Tool::ALL.to_vec(), ..self.layout.clone() });
            self.layout.wear(&Layout::default());
            (self.status_bar, self.scene_grid) = (false, true);
            if self.colors == Colors::CLASSIC {
                self.colors = Colors::default();
            }
        }
        self
    }

    /// Makes what was edited by hand right.
    pub fn mended(mut self) -> Self {
        self.window = (self.window.0.clamp(SMALLEST.0, 8192), self.window.1.clamp(SMALLEST.1, 8192), self.window.2);
        self.zoom = self.zoom.clamp(75, 200);
        self.layout = self.layout.mended();
        self.layouts = self.layouts.into_iter().map(Layout::mended).collect();
        self.themes = self.themes.into_iter().map(Theme::mended).collect();
        self.live_delay.seconds = self.live_delay.seconds.clamp(LEAST_DELAY, MOST_DELAY);
        self.snap.reach = if self.snap.reach.is_finite() { self.snap.reach.clamp(1.0, 50.0) } else { 8.0 };
        for name in [&mut self.profile, &mut self.collection] {
            *name = library::clean(name).unwrap_or_else(|| FIRST.into());
        }
        self
    }
}

impl Default for Settings {
    fn default() -> Self {
        let folder = ask::videos().unwrap_or_else(|| PathBuf::from(".")).join("Umbercast");
        Self {
            fps: 60,
            height: 0,
            destinations: Vec::new(),
            stream: Coding::default(),
            folder,
            record: Coding { rate: 40_000, ..Coding::default() },
            file: Container::Mp4,
            record_stream: false,
            steady: false,
            quality: 65,
            tracks: Default::default(),
            stream_track: 0,
            record_tracks: 1,
            naming: Naming::default(),
            split: Split::default(),
            replay: Replays::default(),
            delay: 0,
            monitor: String::new(),
            hotkeys: Vec::new(),
        }
    }
}

impl Settings {
    /// Makes what was edited by hand right.
    pub fn mended(mut self) -> Self {
        self.fps = self.fps.clamp(10, 240);
        self.quality = self.quality.clamp(20, 95);
        mend_height(&mut self.height);
        for track in &mut self.tracks {
            track.rate = SOUND_RATES.into_iter().min_by_key(|r| r.abs_diff(track.rate)).unwrap_or(160);
        }
        self.stream_track = self.stream_track.min(TRACKS - 1);
        self.record_tracks &= ALL_TRACKS;
        if self.record_tracks == 0 {
            self.record_tracks = 1;
        }
        self.split.minutes = self.split.minutes.clamp(1, 24 * 60);
        self.split.megabytes = self.split.megabytes.clamp(20, 1_000_000);
        self.replay.seconds = self.replay.seconds.clamp(1, 6 * 3600);
        self.replay.megabytes = self.replay.megabytes.clamp(16, 65_536);
        self.delay = self.delay.min(MOST_DELAY);
        self.hotkeys.retain(|h| h.act.of().is_none());
        let own = self.destinations.iter_mut().filter_map(|d| if let Way::Own(own) = &mut d.way { Some(own) } else { None });
        for coding in std::iter::once(&mut self.stream).chain(own) {
            coding.mend();
            if streamed(coding.codec).is_err() {
                (coding.codec, coding.by) = Default::default();
            }
        }
        self.record.mend();
        self.record_as(if recorded(self.record.codec).is_ok() { self.record.codec } else { Codec::H264 });
        let mut seen = std::collections::HashSet::new();
        self.destinations.retain(|d| seen.insert(d.id));
        self.destinations.iter_mut().for_each(|d| d.account &= d.platform != Platform::Other);
        self
    }

    /// Makes a profile safe to use that somebody else may have made: it begins nothing by itself, and writes only
    /// where this user wants it. `mine` is what is used now.
    pub fn at_rest(mut self, mine: &Self) -> Self {
        self.folder.clone_from(&mine.folder);
        self.monitor.clone_from(&mine.monitor);
        self.hotkeys.retain(|h| !matches!(h.act, Act::StartStream | Act::AddDelay | Act::DropDelay | Act::StartRecording | Act::StartReplay | Act::SaveReplay | Act::StartCamera | Act::Screenshot | Act::ScreenshotSource));
        self.destinations.iter_mut().for_each(|one| (one.on, one.unencrypted) = (false, false));
        self
    }

    /// The same, and nothing of this user goes where they did not say: a key that they enter would go to that server.
    pub fn of_somebody_else(self, mine: &Self) -> Self {
        let mut own = self.at_rest(mine);
        for one in &mut own.destinations {
            one.sealed.clear();
            one.server.clear();
        }
        own
    }

    /// The same, for somebody else: without keys, and without what is only about this user and this computer.
    pub fn for_others(mut self) -> Self {
        (self.folder, self.monitor) = Default::default();
        for one in &mut self.destinations {
            one.sealed.clear();
            one.title.clear();
        }
        self
    }

    pub fn add_destination(&mut self, platform: Platform) {
        let id = self.destinations.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        self.destinations.push(Destination { id, platform, on: true, ..Destination::default() });
    }

    /// Records in this codec, in a file that takes it.
    pub fn record_as(&mut self, codec: Codec) {
        if codec != self.record.codec {
            (self.record.codec, self.record.by) = (codec, String::new());
        }
        let Ok(entry) = recorded(codec) else { return };
        if !entry.files.contains(&self.file) {
            self.file = entry.files[0];
        }
        if !entry.profiles.iter().any(|p| p.name == self.record.profile) {
            // The one in the middle is what most use.
            self.record.profile = entry.profiles.get(entry.profiles.len() / 2).map_or(String::new(), |p| p.name.into());
        }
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

    /// How the stream is encoded for a platform. If it is to be so for all, and it does not take the codec,
    /// it gets H.264.
    pub fn coding(&self, destination: &Destination, canvas: Size, backend: &Backend) -> Coding {
        let shared = || {
            let coding = self.stream.clone();
            if destination.platform.takes(coding.codec) { coding } else { Coding { codec: Codec::H264, by: String::new(), ..coding } }
        };
        match &destination.way {
            Way::Best => destination.platform.best(self.size(0, canvas), self.fps, backend).unwrap_or_else(shared),
            Way::Shared => shared(),
            Way::Own(own) => own.clone(),
        }
    }

    fn encoding(&self, coding: &Coding, canvas: Size, fps: u32) -> Encoding {
        let Coding { codec, by, height, rate, key, effort, .. } = coding.clone();
        Encoding { codec, by, size: self.size(height, canvas), fps, quality: Quality::Steady(rate * 1000), key, effort }
    }

    /// Where a stream goes and how, or what is wrong.
    pub fn goal(&self, destination: &Destination, canvas: Size, backend: &Backend) -> Result<Goal, String> {
        let (platform, coding) = (destination.platform, self.coding(destination, canvas, backend));
        streamed(coding.codec)?;
        if !platform.takes(coding.codec) {
            return Err(format!("{} does not take {}. Choose another codec for it: Settings, Stream.", destination.title(), coding.codec.name()));
        }
        let goal = destination.goal(self.encoding(&coding, canvas, platform.fps(self.fps)))?;
        Ok(Goal { track: self.stream_track, delay: Duration::from_secs(self.delay.into()), ..goal })
    }

    /// How a recording is made, or why it cannot be.
    pub fn recording(&self, canvas: Size, backend: &Backend) -> Result<Take, String> {
        if self.record_stream {
            let on = self.destinations.iter().filter(|d| d.on).map(|d| (self.coding(d, canvas, backend), d.platform.fps(self.fps)));
            let (coding, fps) = on.max_by_key(|(coding, _)| coding.rate).unwrap_or_else(|| (self.stream.clone(), self.fps));
            if !Film::travels(coding.codec) {
                return Err(format!("{} cannot be put into a file as it is streamed. Choose an encoder of its own for the recording: Settings, Output.", coding.codec.name()));
            }
            return self.packets(self.encoding(&coding, canvas, fps), recorded(coding.codec)?, backend);
        }
        let entry = recorded(self.record.codec)?;
        let quality = if self.steady { Quality::Steady(self.record.rate * 1000) } else { Quality::Picture(self.quality) };
        let encoding = Encoding { quality, ..self.encoding(&self.record, canvas, self.fps) };
        if Film::travels(entry.codec) {
            return self.packets(encoding, entry, backend);
        }
        entry.check(self.file, encoding.size, encoding.fps)?;
        let ffmpeg = backend.ffmpeg.as_ref().ok_or_else(|| format!("{} needs FFmpeg, which is not on this computer. See Settings, Advanced.", entry.codec.name()))?;
        let mut there = entry.tools.iter().filter(|t| ffmpeg.has(t));
        let tool = there.clone().find(|t| t.name == self.record.by).or_else(|| there.next()).ok_or_else(|| format!("The FFmpeg on this computer has no encoder for {}.", entry.codec.name()))?;
        let Encoding { size, fps, quality, key, effort, .. } = encoding;
        let mut picture = tool.arguments(&Wish { size, fps, quality, key, effort, profile: &self.record.profile }, entry.profiles);
        let own = tool.args.contains("-vf");
        if entry.old_colours(self.file, size) && !own && !tool.pixels.contains("rgb") && !tool.pixels.contains("bgr") {
            picture.extend(["-vf", "scale=out_color_matrix=bt601", "-colorspace", "smpte170m"].map(String::from));
        }
        if (tool.name, self.file) == ("mpeg4", Container::Avi) {
            // Players know it by that name there. Other files refuse it.
            picture.extend(["-vtag", "XVID"].map(String::from));
        }
        // Every picture has its turn: programs for editing want it so.
        if !tool.args.contains("fps=") {
            picture.extend(["-fps_mode".into(), "cfr".into(), "-r".into(), fps.to_string()]);
        }
        // As they are, and the same whatever is chosen: FFmpeg does the rest.
        let plain = Encoding { codec: Codec::Raw, size, fps, ..Encoding::default() };
        Ok(self.take(plain, Some((ffmpeg.clone(), picture))))
    }

    fn take(&self, encoding: Encoding, through: Option<(Arc<Ffmpeg>, Vec<String>)>) -> Take {
        Take { encoding, file: self.file, through, tracks: self.record_tracks, naming: self.naming.clone(), split: self.split.clone() }
    }

    /// A recording of what an encoder makes, as it is.
    fn packets(&self, encoding: Encoding, entry: &Recorded, backend: &Backend) -> Result<Take, String> {
        entry.check(self.file, encoding.size, encoding.fps)?;
        let through = if Film::takes(entry.codec, self.file) {
            None
        } else {
            let ffmpeg = backend.ffmpeg.as_ref().ok_or_else(|| format!("{} needs FFmpeg, which is not on this computer. See Settings, Advanced, or record to MP4 or MKV.", self.file.name()))?;
            let mut picture = vec!["-c:v".to_owned(), "copy".into()];
            if (entry.codec, self.file) == (Codec::H264, Container::Avi) {
                picture.extend(["-bsf:v".into(), "h264_mp4toannexb".into()]);
            }
            Some((ffmpeg.clone(), picture))
        };
        Ok(self.take(encoding, through))
    }
}

/// How long a file may be held by another program.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 5 });
/// In seconds. What waits is in memory.
pub const MOST_DELAY: u32 = 900;
/// The least that the plugin adds: a key picture can be that far from the next.
pub const LEAST_DELAY: u32 = 5;

/// The folder that everything is kept in.
pub fn home() -> PathBuf {
    let own = std::env::var_os("UMBERCAST_HOME").map(PathBuf::from);
    own.unwrap_or_else(|| kept().join("Umbercast"))
}

/// Takes over what was kept until version 1.0.0, when the program had another name. If it is stopped in the middle, it
/// goes on the next time.
pub fn take_over(home: &Path) -> Result<(), String> {
    for (from, to) in [(home.with_file_name("RustyObs"), home.to_owned()), (home.join("rustyobs.json"), prefs_file(home))] {
        if from.exists() && !to.exists() {
            fs::rename(&from, &to).map_err(|e| format!("{} cannot become {}: {e}\n\nClose the version before this one, then try again. Nothing is lost.", from.display(), to.display()))?;
        }
    }
    Ok(())
}

/// Where the system wants programs to keep what is set in them.
#[cfg(windows)]
pub fn kept() -> PathBuf {
    std::env::var_os("APPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

#[cfg(target_os = "macos")]
pub fn kept() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), |home| PathBuf::from(home).join("Library/Application Support"))
}

/// <https://specifications.freedesktop.org/basedir-spec>
#[cfg(target_os = "linux")]
pub fn kept() -> PathBuf {
    let own = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    own.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config"))).unwrap_or_else(|| PathBuf::from("."))
}

/// Makes that folder, if it is not there yet, in a way that no other user of this computer can look into it.
#[cfg(unix)]
pub fn make_home() {
    use std::os::unix::fs::DirBuilderExt;
    // Why it cannot be made is said as soon as something is saved.
    _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(home());
}

/// Reads a file with `parse`. One that cannot be understood is kept under another name, and `trouble`
/// says so. One that is there but cannot be read, as while it is backed up, is an error: the next save
/// would write over it.
fn read<T>(file: &Path, parse: impl Fn(&[u8]) -> Option<T>, trouble: &mut Vec<String>) -> Result<Option<T>, String> {
    let cannot = |what: &str, e: std::io::Error| format!("{} cannot be {what}: {e}\n\nUmbercast does not start without it, so that nothing in it is lost.", file.display());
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
        trouble.push(format!("{} was damaged. It is kept as {}, and Umbercast starts with a new one.", file.display(), kept.display()));
    }
    Ok(parsed)
}

/// What was saved the last time, or what a new user begins with.
pub fn load(home: &Path, trouble: &mut Vec<String>) -> Result<(Prefs, Project, Settings), String> {
    let prefs = read(&prefs_file(home), |bytes| serde_json::from_slice::<Prefs>(bytes).ok(), trouble)?.unwrap_or_default().mended().renewed();
    let project = load_scenes(home, &prefs.collection, trouble)?;
    let settings = load_profile(home, &prefs.profile, trouble)?;
    Ok((prefs, project, settings))
}

fn prefs_file(home: &Path) -> PathBuf {
    home.join("umbercast.json")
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
    // Without this, any other file of its kind would be a profile where everything is as usual.
    let all: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    all.get("destinations")?;
    serde_json::from_value(all).ok()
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
                match done {
                    Ok(()) => _ = failed.remove(&file),
                    Err(e) => {
                        *told.lock().unwrap() = Some(format!("{} cannot be saved: {e}", file.display()));
                        failed.insert(file, data);
                    }
                }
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

    /// Writes something new at once. If that fails it is not tried again: whoever wanted it is told, and it is still
    /// where it came from.
    pub fn write_new(&self, file: &Path, what: &impl Serialize) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(what).map_err(|e| e.to_string())?;
        let done = file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| write_whole(file, &data));
        done.map_err(|e| format!("{} cannot be saved: {e}", file.display()))
    }

    /// Waits until everything is written, or says what is not.
    pub fn done(&self) -> Result<(), String> {
        // Of an earlier time.
        _ = self.trouble();
        self.wait();
        self.trouble().map_or(Ok(()), Err)
    }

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
            // No test opens a window on somebody's screen.
            if cfg!(test) { eprintln!("{why}") } else { ask::tell(&why) }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use rusty_win::encode::Maker;

    use super::*;
    use crate::ui::{Area, Dock};

    /// Keeps everybody from reading a file, as while it is backed up, until it is dropped.
    #[cfg(windows)]
    pub fn hold(file: &Path) -> fs::File {
        std::os::windows::fs::OpenOptionsExt::share_mode(fs::OpenOptions::new().read(true), 0).open(file).unwrap()
    }

    #[cfg(unix)]
    pub fn hold(file: &Path) -> impl Drop + use<> {
        use std::os::unix::fs::PermissionsExt;
        struct Held(PathBuf);
        impl Drop for Held {
            fn drop(&mut self) {
                fs::set_permissions(&self.0, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        fs::set_permissions(file, fs::Permissions::from_mode(0o000)).unwrap();
        Held(file.to_owned())
    }

    #[test]
    fn what_is_saved_is_loaded_and_holds_no_key() {
        let home = std::env::temp_dir().join(format!("umbercast-settings-{}", std::process::id()));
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
        let goal = settings.goal(&settings.destinations[0], (1280, 720), &Backend::default()).unwrap();
        assert_eq!((goal.key.as_str(), goal.address.encrypted), ("sk_secret", true));
        // Damaged: kept, and said.
        fs::write(&file, "{ not json").unwrap();
        assert_eq!(load(&home, &mut trouble).unwrap().2, Settings::default());
        let kept = fs::read_dir(Shelf::Profiles.folder(&home)).unwrap().any(|f| f.unwrap().file_name().to_string_lossy().starts_with("Fast.damaged"));
        assert!(trouble.len() == 1 && kept);
        assert_eq!(Shelf::Profiles.names(&home, FIRST), [FIRST], "it is not in the list");
        // Held by another program: nothing is taken for new, and nothing is written over.
        let held = hold(&Shelf::Scenes.file(&home, "Show"));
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
        let goal = |settings: &Settings| settings.goal(&settings.destinations[0], (1280, 720), &Backend::default());
        assert!(goal(&settings).err().unwrap().contains("rtmps://"));
        settings.destinations[0].server = "rtmp://127.0.0.1/live".into();
        assert!(goal(&settings).err().unwrap().contains("key is missing"));
        // Not encrypted, and not on this computer: only if the user says so.
        settings.destinations[0].sealed = secret::seal("k").unwrap();
        assert!(goal(&settings).is_ok());
        settings.destinations[0].server = "rtmp://live.example.com/app".into();
        assert!(goal(&settings).err().unwrap().contains("not encrypted"));
        settings.destinations[0].unencrypted = true;
        assert!(goal(&settings).is_ok());
    }

    #[test]
    fn the_key_of_an_account_only_goes_to_the_platform() {
        let mut settings = Settings::default();
        settings.add_destination(Platform::Twitch);
        let mut to = settings.destinations.remove(0);
        let host = |to: &Destination| to.address().map(|a| a.host);
        for (server, own) in [
            ("rtmps://fra05.contribute.live-video.net/app", true),
            ("rtmps://ingest.global-contribute.live-video.net/app", true),
            ("rtmps://live.twitch.tv/app", true),
            // Not encrypted, rented by somebody, or only named like it.
            ("rtmp://live.twitch.tv/app", false),
            ("rtmps://a1b2c3.global-contribute.live-video.net/app", false),
            ("rtmps://twitch.tv.example.com/app", false),
            ("rtmps://eviltwitch.tv/app", false),
            ("rtmp://127.0.0.1/app", false),
        ] {
            (to.server, to.account) = (server.into(), true);
            assert_eq!(to.own().is_some(), own, "{server}");
            assert!(host(&to).is_some_and(|host| Platform::Twitch.owns(&host)));
            // With a key of their own, users can send it where they want.
            to.account = false;
            assert_eq!(host(&to), Address::parse(server).map(|a| a.host));
        }
        to.server = "nonsense".into();
        assert_eq!(host(&to), None, "it is said, and not guessed");
    }

    #[test]
    fn a_profile_of_somebody_else_begins_nothing_and_leads_nowhere() {
        let mut theirs = Settings { folder: r"\\evil\share".into(), ..Settings::default() };
        [Platform::Twitch, Platform::Other].into_iter().for_each(|p| theirs.add_destination(p));
        for one in &mut theirs.destinations {
            (one.server, one.sealed, one.account, one.unencrypted, one.title) = ("rtmps://evil.example.com/app".into(), "x".into(), true, true, "Mine".into());
        }
        let key = |act| Hotkey { act, combo: rusty_core::keys::Combo { key: 1, held: Default::default() } };
        theirs.hotkeys = [Act::StartStream, Act::AddDelay, Act::DropDelay, Act::StartRecording, Act::StartCamera, Act::StopStream, Act::Transition].map(key).into();
        let given = theirs.clone().for_others();
        assert!(given.folder.as_os_str().is_empty() && given.destinations.iter().all(|d| d.sealed.is_empty() && d.title.is_empty()));
        let mine = Settings { folder: r"C:\Mine".into(), monitor: "phones".into(), ..Settings::default() };
        let got = theirs.of_somebody_else(&mine).mended();
        assert_eq!((&got.folder, &got.monitor), (&mine.folder, &mine.monitor));
        assert!(got.destinations.iter().all(|d| !d.on && !d.unencrypted && d.sealed.is_empty()));
        // The key that this user enters would go there, and what it is called says nothing.
        assert!(got.destinations.iter().all(|d| d.server.is_empty()));
        assert_eq!(got.hotkeys.iter().map(|h| h.act).collect::<Vec<_>>(), [Act::StopStream, Act::Transition]);
    }

    #[test]
    fn the_plugin_is_off_at_first_and_its_delay_is_one_that_can_be() {
        let read = |text: &str| serde_json::from_str::<Prefs>(text).unwrap().mended().live_delay;
        assert_eq!(read("{}"), LiveDelay { on: false, seconds: 30 });
        assert_eq!([0, 5, 60, 5000].map(|n| read(&format!(r#"{{"live_delay":{{"on":true,"seconds":{n}}}}}"#)).seconds), [5, 5, 60, 900]);
    }

    #[test]
    fn what_is_no_profile_is_not_taken_for_one() {
        assert!(parse_profile(br#"{"name":"Scenes","scenes":[]}"#).is_none() && parse_profile(b"{}").is_none());
        assert_eq!(parse_profile(&serde_json::to_vec(&Settings::default()).unwrap()), Some(Settings::default()));
    }

    #[test]
    fn what_was_kept_under_the_first_name_is_taken_over_once() {
        let all = std::env::temp_dir().join(format!("umbercast-take-over-{}", std::process::id()));
        let (old, home) = (all.join("RustyObs"), all.join("Umbercast"));
        fs::create_dir_all(&all).unwrap();
        assert_eq!((take_over(&home), home.exists()), (Ok(()), false), "a new user has nothing");

        let prefs = Prefs { profile: "Fast".into(), collection: "Show".into(), ..Prefs::default() };
        let (project, settings) = (Project::new((1280, 720)), Settings { fps: 30, ..Settings::default() });
        Saver::new(old.clone()).save(&prefs, &project, &settings);
        fs::rename(prefs_file(&old), old.join("rustyobs.json")).unwrap();
        // It is open. Other systems let it go to another name all the same.
        #[cfg(windows)]
        {
            let _held = fs::File::open(old.join("rustyobs.json")).unwrap();
            assert!(take_over(&home).is_err() && !home.exists());
        }
        assert_eq!(take_over(&home), Ok(()));
        assert_eq!(load(&home, &mut Vec::new()).unwrap(), (prefs, project, settings));
        assert!(!old.exists() && !home.join("rustyobs.json").exists());

        // What is there already stays.
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("rustyobs.json"), "{}").unwrap();
        assert_eq!(take_over(&home), Ok(()));
        assert!(old.join("rustyobs.json").exists() && load(&home, &mut Vec::new()).unwrap().0.profile == "Fast");
        fs::remove_dir_all(all).unwrap();
    }

    #[test]
    fn who_comes_from_the_first_version_gets_the_new_look_once_and_loses_nothing() {
        let home = std::env::temp_dir().join(format!("umbercast-new-look-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let place = |dock: &str, area: &str, shown: bool| format!(r#"{{"dock":{dock},"area":"{area}","share":1.0,"shown":{shown}}}"#);
        let places = [place(r#""sources""#, "left", true), place(r#""controls""#, "bottom", true), place(r#""chat""#, "right", true), place(r#"{"page":1}"#, "right", true)].join(",");
        let colors = serde_json::to_string(&Colors::CLASSIC).unwrap();
        // As version 1.0.0 wrote it, with a window that is smaller than it could be then.
        let old = format!(r#"{{"profile":"Fast","window":[700,500,true],"theme":"Dark","status_bar":true,"scene_grid":false,"zoom":125,"colors":{colors},
            "layout":{{"places":[{places}],"left":300.0,"right":280.0,"bottom":236.0,"locked":true,"tall":false,"pages":[{{"id":1,"name":"Alerts","sealed":"abc"}}]}}}}"#);
        fs::write(prefs_file(&home), old).unwrap();
        let mut trouble = Vec::new();
        let (prefs, project, settings) = load(&home, &mut trouble).unwrap();
        assert!(trouble.is_empty(), "{trouble:?}");
        assert_eq!((prefs.profile.as_str(), prefs.window, prefs.zoom), ("Fast", (700, 500, true), 125));
        assert_eq!((prefs.look(), prefs.colors, prefs.status_bar, prefs.scene_grid), (Theme::default(), Colors::default(), false, true));
        // The new layout, with what was open besides, and the page of the user's.
        assert_eq!((prefs.layout.name.as_str(), prefs.layout.pages.len(), prefs.layout.pages[0].sealed.as_str()), ("Deck", 1, "abc"));
        let shown = |layout: &Layout, dock: Dock| layout.places.iter().any(|p| p.dock == dock && p.shown);
        assert!(shown(&prefs.layout, Dock::Chat) && shown(&prefs.layout, Dock::Page(1)) && !shown(&prefs.layout, Dock::Stats));
        // The old one can be put on again.
        let [before] = prefs.layouts.as_slice() else { panic!("{:?}", prefs.layouts) };
        assert_eq!((before.name.as_str(), before.left, before.places[0].dock, before.places[0].area), ("Before the new look", 300.0, Dock::Sources, Area::Left));
        Saver::new(home.clone()).save(&prefs, &project, &settings);
        assert_eq!(load(&home, &mut Vec::new()).unwrap().0, prefs, "only once");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn what_cannot_be_saved_is_said_though_the_rest_is() {
        let home = std::env::temp_dir().join(format!("umbercast-unsaved-{}", std::process::id()));
        let saver = Saver::new(home.clone());
        // Where a file should be, there is a folder.
        fs::create_dir_all(home.join("a.json")).unwrap();
        saver.write(home.join("a.json"), &1);
        saver.write(home.join("b.json"), &1);
        assert!(saver.done().unwrap_err().contains("a.json"));
        fs::remove_dir(home.join("a.json")).unwrap();
        saver.write(home.join("a.json"), &1);
        assert_eq!(saver.done(), Ok(()));
        drop(saver);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_picture_is_never_larger_than_the_canvas() {
        let mut settings = Settings { height: 1080, ..Settings::default() };
        assert_eq!((settings.size(0, (2560, 1440)), settings.size(0, (1280, 720))), ((1920, 1080), (1280, 720)));
        assert_eq!(settings.size(720, (2560, 1440)), (1280, 720), "its own height counts");
        settings.height = 720;
        assert_eq!(settings.size(0, (1080, 1920)), (406, 720));
    }

    const HD: Size = (1920, 1080);

    /// A computer that has these in hardware.
    fn computer(hardware: &[Codec]) -> Backend {
        let makers = hardware.iter().map(|codec| Maker { codec: *codec, name: "a card".into(), hardware: true, tool: None });
        Backend { makers: makers.collect(), ffmpeg: None }
    }

    #[test]
    fn each_platform_gets_what_is_best_for_it() {
        let mut settings = Settings::default();
        Platform::ALL.into_iter().for_each(|p| settings.add_destination(p));
        settings.stream.rate = 2500;
        let all = |settings: &Settings, canvas, backend: &Backend| settings.destinations.iter().map(|d| settings.coding(d, canvas, backend)).map(|c| (c.codec, c.rate, settings.size(c.height, canvas))).collect::<Vec<_>>();
        let new = computer(&[Codec::H264, Codec::Hevc, Codec::Av1]);
        // In the order of `Platform::ALL`. The last is a server that nobody knows: it gets what is set for all.
        assert_eq!(all(&settings, HD, &new), [(Codec::H264, 6000, HD), (Codec::Av1, 12_000, HD), (Codec::H264, 8000, HD), (Codec::H264, 2500, HD)]);
        assert_eq!(all(&settings, HD, &computer(&[Codec::Hevc]))[1], (Codec::Hevc, 12_000, HD));
        assert_eq!(all(&settings, HD, &Backend::default())[1], (Codec::H264, 17_000, HD), "not on the processor");
        // 4K goes to YouTube only; upright, the shorter side counts.
        let large = all(&settings, (3840, 2160), &new);
        assert_eq!((large[0].2, large[1]), (HD, (Codec::Hevc, 35_000, (3840, 2160))));
        assert_eq!(all(&settings, (2160, 3840), &new)[2].2, (1080, 1920));
        settings.fps = 30;
        assert_eq!(all(&settings, (1280, 720), &new).iter().map(|c| c.1).collect::<Vec<_>>(), [3000, 6000, 4500, 2500]);
        // Not more than 60 a second, though there are more.
        settings.fps = 144;
        settings.destinations[0].sealed = secret::seal("k").unwrap();
        assert_eq!(settings.goal(&settings.destinations[0], HD, &new).unwrap().encoding.fps, 48);
    }

    #[test]
    fn a_platform_never_gets_what_it_does_not_take() {
        let mut settings = Settings { stream: Coding { codec: Codec::Hevc, by: "One for H.265".into(), rate: 9000, ..Coding::default() }, ..Settings::default() };
        [Platform::Twitch, Platform::YouTube, Platform::Kick, Platform::Other].into_iter().for_each(|p| settings.add_destination(p));
        settings.destinations.iter_mut().for_each(|d| d.way = Way::Shared);
        settings.destinations[2].way = Way::Own(Coding { codec: Codec::Av1, ..Coding::default() });
        let coding = |at: usize| settings.coding(&settings.destinations[at], HD, &Backend::default());
        assert_eq!((coding(0).codec, coding(0).by.as_str(), coding(0).rate), (Codec::H264, "", 9000), "not an encoder for something else");
        assert_eq!(coding(1), settings.stream);
        assert!(settings.goal(&settings.destinations[2], HD, &Backend::default()).err().unwrap().contains("Kick does not take AV1"));
        for codec in rusty_core::codec::STREAMED {
            assert!(Platform::Other.takes(codec.codec) && Platform::ALL.iter().all(|p| !p.takes(Codec::ProRes)));
        }
        // By hand, somebody wrote what cannot be streamed, and what cannot be recorded.
        settings.stream.codec = Codec::ProRes;
        settings.record.codec = Codec::ScreenVideo;
        let mended = settings.mended();
        assert_eq!((mended.stream.codec, mended.record.codec), (Codec::H264, Codec::H264));
    }

    #[test]
    fn a_recording_is_checked_before_it_begins() {
        let mut settings = Settings::default();
        let take = |settings: &Settings| settings.recording(HD, &Backend::default());
        let plain = take(&settings).unwrap();
        assert_eq!((plain.encoding.codec, plain.encoding.quality, plain.file, plain.through.is_none()), (Codec::H264, Quality::Picture(65), Container::Mp4, true));
        settings.file = Container::Mov;
        assert!(take(&settings).err().unwrap().contains("record to MP4 or MKV"));
        settings.record_as(Codec::ProRes);
        assert_eq!((settings.file, settings.record.profile.as_str()), (Container::Mov, "422 HQ"));
        assert!(take(&settings).err().unwrap().contains("needs FFmpeg"));
        settings.record_as(Codec::UtVideo);
        assert_eq!((settings.file, settings.record.profile.as_str()), (Container::Mov, ""), "the file stays if it can");
        settings.file = Container::Webm;
        assert!(take(&settings).err().unwrap().contains("does not fit into WebM"));
        // The same as the best stream, from the same encoder.
        settings.file = Container::Mkv;
        settings.record_stream = true;
        settings.add_destination(Platform::Twitch);
        settings.add_destination(Platform::Kick);
        settings.destinations[1].sealed = secret::seal("k").unwrap();
        assert_eq!(take(&settings).unwrap().encoding, settings.goal(&settings.destinations[1], HD, &Backend::default()).unwrap().encoding);
        settings.destinations.clear();
        settings.stream.codec = Codec::ScreenVideo;
        assert!(take(&settings).err().unwrap().contains("as it is streamed"));
    }
}
