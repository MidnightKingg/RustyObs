//! Scenes of other programs: what OBS exports, and overlay packs with a "Quick Install" script. Such a script
//! is only read: its tables hold what OBS would save, and what comes after them is left alone.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::filter::{Kind, Mask};
use crate::geometry::Rect;
use crate::group::Group;
use crate::keys::{Act, Hotkey};
use crate::lua;
use crate::obs::{acts, combos};
use crate::project::{Align, Audio, Crop, Game, Id, Layer, Media, Mode, Monitor, Page, Pick, Project, Push, Scene, Size, Slides, Source, Text};
use crate::source::{Frame, Gradient, Letters, Outline, Paint};
use crate::transition::{Shape, Side, Timed, Way};

/// What only this computer knows.
pub trait Here {
    /// Encrypts the address of a page.
    fn seal(&self, address: &str) -> Option<String>;
    /// How large the picture of a source is, if that is known before it runs.
    fn size(&self, source: &Source) -> Option<Size>;
    /// How large the letters of a font are, as a part of the height of its lines. Nothing if it is not there.
    fn letters(&self, font: &str) -> Option<f32>;
    /// The names Windows has for a display and for a camera that OBS calls so.
    fn display(&self, called: &str) -> Option<String>;
    fn webcam(&self, called: &str) -> Option<String>;
}

/// What the user should know about an import, below what it is about.
pub type Notes = BTreeMap<About, Vec<String>>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum About {
    Lost,
    Font,
    Unknown,
    Away,
    Other,
}

impl About {
    pub fn title(self) -> &'static str {
        match self {
            Self::Lost => "These files are not there. Choose them again in the properties of the source.",
            Self::Font => "These fonts are not installed. Until they are, another one is used.",
            Self::Unknown => "Umbercast has nothing like these. They were left out.",
            Self::Away => "These are on another computer or on the internet. They were left out, so that nothing is opened there without you.",
            Self::Other => "These may look or work a little differently.",
        }
    }
}

pub struct Imported {
    pub name: String,
    pub project: Project,
    pub notes: Notes,
}

pub fn note(notes: &mut Notes, about: About, what: String) {
    let all = notes.entry(about).or_default();
    if !all.contains(&what) {
        all.push(what);
    }
}

/// Reads `bytes`, which are from `file`. `canvas` is for one that does not say how large its own was. Nothing
/// if it is something else.
pub fn read(file: &Path, bytes: &[u8], canvas: Size, here: &dyn Here) -> Option<Imported> {
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes));
    let obs = match serde_json::from_str(&text) {
        Ok(obs) => obs,
        Err(_) => pack(&text, file.parent()?)?,
    };
    let sources = obs["sources"].as_array()?;
    let named = |list: &'_ Value| -> Vec<Value> { list.as_array().cloned().unwrap_or_default() };
    let all: HashMap<String, Value> = sources.iter().cloned().chain(named(&obs["groups"])).map(|s| (word(&s, "name").to_owned(), s)).collect();
    let order = named(&obs["scene_order"]);
    let mut seen = HashSet::new();
    let scenes: Vec<String> = order.iter().map(|s| word(s, "name")).chain(sources.iter().map(|s| word(s, "name"))).filter(|n| all.get(*n).is_some_and(|s| s["id"] == "scene") && seen.insert(*n)).map(str::to_owned).collect();
    if scenes.is_empty() {
        return None;
    }
    let side = |key: &str| obs["resolution"][key].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    let canvas = side("x").zip(side("y")).unwrap_or(canvas);
    let mut project = Project::new(canvas);
    project.scenes.clear();
    let mut this = Import { here, all: &all, project, scenes: HashMap::new(), inputs: HashMap::new(), sizes: HashMap::new(), items: HashMap::new(), beside: Vec::new(), notes: Notes::new(), deep: 0 };
    for name in &scenes {
        let id = this.project.next();
        this.project.scenes.push(Scene::new(id, name.clone()));
        this.scenes.insert(name, id);
    }
    this.transitions(&obs);
    for name in &scenes {
        this.scene(name);
    }
    // Sounds that are heard in every scene.
    for key in ["DesktopAudioDevice1", "DesktopAudioDevice2", "AuxAudioDevice1", "AuxAudioDevice2", "AuxAudioDevice3", "AuxAudioDevice4"] {
        if let Some(id) = this.make(&obs[key]) {
            this.project.input_mut(id)?.global = true;
        }
    }
    this.finish();
    this.tools(&obs["modules"]);
    let on = ["current_scene", "current_program_scene"].iter().find_map(|key| this.scenes.get(word(&obs, key)));
    this.project.current = on.copied().unwrap_or(this.project.scenes[0].id);
    let Import { project, notes, .. } = this;
    // As it will be when it is read again: with everything odd put right.
    let project = Project::parse(&serde_json::to_vec(&project).ok()?)?;
    let name = match word(&obs, "name") {
        "" => file.file_stem()?.to_string_lossy().into_owned(),
        name => name.to_owned(),
    };
    Some(Imported { name, project, notes })
}

/// Takes what is on other computers out of a collection that somebody made, and says what is not there.
pub fn stay_here(project: &mut Project) -> Notes {
    let mut notes = Notes::new();
    for input in &mut project.inputs {
        check(&mut notes, &input.name, input.source.files_mut());
        input.source.drop_empty();
    }
    let filters = project.inputs.iter_mut().map(|i| (&i.name, &mut i.filters)).chain(project.scenes.iter_mut().map(|s| (&s.name, &mut s.filters)));
    for (name, filters) in filters {
        filters.iter_mut().for_each(|f| check(&mut notes, name, f.kind.file_mut().into_iter().collect()));
    }
    for transition in &mut project.transitions {
        if let Way::Stinger { file, .. } = &mut transition.way {
            check(&mut notes, &transition.name, vec![file]);
        }
    }
    notes
}

/// Whether this leads to another computer.
pub fn is_away(path: &str) -> bool {
    path.contains("://") || path.starts_with(['\\', '/']) && path[1..].starts_with(['\\', '/', '?'])
}

fn check(notes: &mut Notes, of: &str, files: Vec<&mut PathBuf>) {
    for file in files {
        let path = file.to_string_lossy().into_owned();
        // Even to look whether it is there would tell the other computer who the user is.
        if is_away(&path) {
            note(notes, About::Away, format!("{of}: {path}"));
            *file = PathBuf::new();
        } else if !path.is_empty() && !file.exists() {
            note(notes, About::Lost, format!("{of}: {path}"));
        }
    }
}

// How OBS writes things down.

fn word<'a>(of: &'a Value, key: &str) -> &'a str {
    of[key].as_str().unwrap_or_default()
}

/// None that is so large that reckoning with it ends in nothing.
fn number(of: &Value, key: &str, usual: f64) -> f32 {
    of[key].as_f64().filter(|n| n.abs() < 1e9).unwrap_or(usual) as f32
}

fn whole(of: &Value, key: &str, usual: u32) -> u32 {
    of[key].as_f64().map_or(usual, |n| n as u32)
}

fn yes(of: &Value, key: &str, usual: bool) -> bool {
    of[key].as_bool().unwrap_or(usual)
}

fn path(of: &Value, key: &str) -> PathBuf {
    tidy(word(of, key))
}

/// With Windows' own separators, and only one of them between two folders.
fn tidy(path: &str) -> PathBuf {
    // Not with two at the beginning: that means something.
    if path.starts_with("//") || path.contains("://") { path.into() } else { Path::new(path).components().collect() }
}

/// Red is the lowest of four bytes, and how much is seen the highest.
fn paint(of: &Value, key: &str, usual: u32) -> Paint {
    let [r, g, b, a] = of[key].as_f64().map_or(usual, |n| n as i64 as u32).to_le_bytes();
    Paint { rgb: [r, g, b], seen: f32::from(a) / 255.0 }
}

fn rgb(of: &Value, key: &str, usual: u32) -> [u8; 3] {
    paint(of, key, usual).rgb
}

/// A window by its title, its class and its program. What separates them is written differently in them.
fn window(of: &Value) -> Option<(String, String)> {
    let mut parts = word(of, "window").split(':').map(|part| part.replace("#3A", ":").replace("#22", "#"));
    let (title, _, program) = (parts.next()?, parts.next()?, parts.next()?);
    Some((program, title))
}

/// Which part of its size something has on each side of a point: 0 all right of it or below, 1 all left or above.
fn beside(align: u32) -> (f32, f32) {
    let part = |low: u32, high: u32| if align & low != 0 { 0.0 } else if align & high != 0 { 1.0 } else { 0.5 };
    (part(1, 2), part(4, 8))
}

/// Puts a layer where OBS has it. `size` is that of the whole picture.
fn put(layer: &mut Layer, item: &Value, size: Size) {
    let side = |key: &str| whole(item, key, 0);
    layer.crop = Crop { left: side("crop_left"), top: side("crop_top"), right: side("crop_right"), bottom: side("crop_bottom") };
    let pair = |key: &str, usual: f64| (number(&item[key], "x", usual), number(&item[key], "y", usual));
    let left = layer.crop.window(size);
    let (across, down) = pair("scale", 1.0);
    let (pos, room) = (pair("pos", 0.0), pair("bounds", 0.0));
    let (w, h) = (left.w * size.0 as f32 * across, left.h * size.1 as f32 * down);
    let kind = if room.0 > 0.0 && room.1 > 0.0 { whole(item, "bounds_type", 0) } else { 0 };
    let to = beside(whole(item, "align", 5));
    layer.flip = (across < 0.0, down < 0.0);
    layer.degrees = number(item, "rot", 0.0);
    layer.stretch = kind == 1 || (across.abs() - down.abs()).abs() > 0.001 * across.abs();
    // Where its middle would be if it were not turned, seen from its place, and how large it is.
    let ((x, y), (w, h)) = if kind == 0 {
        (((0.5 - to.0) * w, (0.5 - to.1) * h), (w.abs(), h.abs()))
    } else {
        let (w, h) = (w.abs().max(0.001), h.abs().max(0.001));
        let (wide, high) = (room.0 / w, room.1 / h);
        let larger = match kind {
            2 => wide.min(high),
            3 => wide.max(high),
            4 => wide,
            5 => high,
            // Only made smaller.
            _ => wide.min(high).min(1.0),
        };
        let (w, h) = if kind == 1 { room } else { (w * larger, h * larger) };
        let inside = beside(whole(item, "bounds_align", 0));
        let centre = |room: f32, to: f32, long: f32, inside: f32| room * (inside - to) + long * (0.5 - inside);
        let middle = (centre(room.0, to.0, w, inside.0), centre(room.1, to.1, h, inside.1));
        // A box that a picture fits into stays one: another picture will fit into it too.
        if kind == 2 && inside == (0.5, 0.5) && !layer.stretch { (middle, room) } else { (middle, (w, h)) }
    };
    let (sin, cos) = layer.degrees.to_radians().sin_cos();
    layer.place = Rect::around((pos.0 + x * cos - y * sin, pos.1 + x * sin + y * cos), w, h);
}

struct Import<'a> {
    here: &'a dyn Here,
    /// Everything that has a name.
    all: &'a HashMap<String, Value>,
    project: Project,
    scenes: HashMap<&'a str, Id>,
    /// What was made of it, or nothing if that is not possible, or not yet.
    inputs: HashMap<&'a str, Option<Id>>,
    /// How large the pictures are, if that is known.
    sizes: HashMap<Id, Size>,
    /// The layers, by what they are in and the number that OBS has for them there.
    items: HashMap<(&'a str, i64), Id>,
    /// Which compressor listens to which source: that may come later.
    beside: Vec<(Id, Id, String)>,
    notes: Notes,
    /// How many groups the source that is made is in.
    deep: u32,
}

impl<'a> Import<'a> {
    fn scene(&mut self, name: &'a str) {
        let (all, id) = (self.all, self.scenes[name]);
        let obs = &all[name];
        let layers = self.layers(name, &obs["settings"]);
        self.filters(id, obs);
        self.hotkeys(id, obs);
        let own = &obs["private_settings"];
        let way = Some(word(own, "transition")).filter(|name| !name.is_empty()).map(|name| self.way(name));
        let Some(scene) = self.project.scenes.iter_mut().find(|s| s.id == id) else { return };
        scene.layers = layers;
        scene.transition = way.map(|transition| Timed { transition, millis: whole(own, "transition_duration", 300) });
    }

    /// What is in a scene or a group.
    fn layers(&mut self, of: &'a str, settings: &'a Value) -> Vec<Layer> {
        let items = settings["items"].as_array().map_or(&[][..], Vec::as_slice);
        // What is in a group is written down a second time, for versions that had none.
        items.iter().filter(|item| !yes(item, "group_item_backup", false)).filter_map(|item| {
            let layer = self.layer(item)?;
            self.items.extend(item["id"].as_i64().map(|n| ((of, n), layer.id)));
            Some(layer)
        }).collect()
    }

    fn layer(&mut self, item: &'a Value) -> Option<Layer> {
        let name = word(item, "name");
        let input = self.input(name)?;
        let mut layer = Layer::new(self.project.next(), input, Rect::new(0.0, 0.0, 100.0, 100.0));
        (layer.visible, layer.locked) = (yes(item, "visible", true), yes(item, "locked", false));
        let source = &self.project.input(input)?.source;
        if source.is_sound() {
            return Some(layer);
        }
        let size = self.sizes.get(&input).copied();
        put(&mut layer, item, size.unwrap_or(self.project.canvas));
        if matches!(source, Source::Color { .. }) {
            layer.crop = Crop::default();
        }
        if size.is_none() && matches!(source, Source::Window { .. } | Source::Game(_) | Source::Webcam { .. }) {
            note(&mut self.notes, About::Other, format!("{name}: OBS does not save how large its picture is. Check its place."));
        }
        if !matches!(word(item, "blend_type"), "" | "normal") {
            note(&mut self.notes, About::Other, format!("{name}: it is drawn normally, without its blending mode."));
        }
        Some(layer)
    }

    fn input(&mut self, name: &'a str) -> Option<Id> {
        if let Some(known) = self.inputs.get(name) {
            return *known;
        }
        // Until it is made: a group that is in itself is left out.
        self.inputs.insert(name, None);
        let all = self.all;
        // Nobody has groups this deep but to do harm.
        self.deep += 1;
        let made = if self.deep > 16 { None } else { self.make(all.get(name)?) };
        self.deep -= 1;
        self.inputs.insert(name, made);
        made
    }

    fn make(&mut self, obs: &'a Value) -> Option<Id> {
        let (name, settings) = (word(obs, "name"), &obs["settings"]);
        if name.is_empty() {
            return None;
        }
        let size = (whole(settings, "width", 0), whole(settings, "height", 0));
        let (mut source, size) = match versioned(obs) {
            "scene" => (Source::Scene { scene: *self.scenes.get(name)? }, Some(self.project.canvas)),
            "group" => {
                let layers = self.layers(name, settings);
                let far = |side: fn(&Rect) -> f32| layers.iter().map(|l| side(&l.place)).fold(1.0, f32::max) as u32;
                let size = (whole(settings, "cx", 0), whole(settings, "cy", 0));
                let size = if size.0 > 0 && size.1 > 0 { size } else { (far(|r| r.x + r.w), far(|r| r.y + r.h)) };
                (Source::Group(Group { size, layers }), Some(size))
            }
            "color_source" => (color(settings, 0xFFFF_FFFF), Some(if size.0 > 0 && size.1 > 0 { size } else { (400, 400) })),
            id if id.starts_with("color_source") => (color(settings, 0xFFD1_D1D1), Some(if size.0 > 0 && size.1 > 0 { size } else { self.project.canvas })),
            id => (self.source(id, name, settings)?, None),
        };
        check(&mut self.notes, name, source.files_mut());
        source.drop_empty();
        let size = size.or_else(|| self.here.size(&source));
        let id = self.project.new_input(name, source);
        self.sizes.extend(size.map(|size| (id, size)));
        let input = self.project.input_mut(id)?;
        (input.volume, input.muted) = (number(obs, "volume", 1.0), yes(obs, "muted", false));
        let push = |what: &str| Push { on: yes(obs, what, false), delay: whole(obs, &format!("{what}-delay"), 0) };
        input.audio = Audio {
            tracks: whole(obs, "mixers", 255) as u8,
            offset: (obs["sync"].as_f64().unwrap_or(0.0) / 1e6) as i32,
            balance: number(obs, "balance", 0.5),
            mono: whole(obs, "flags", 0) & 2 != 0,
            monitor: [Monitor::Off, Monitor::Only, Monitor::Both][whole(obs, "monitoring_type", 0).min(2) as usize],
            talk: push("push-to-talk"),
            hush: push("push-to-mute"),
        };
        self.filters(id, obs);
        // Those of a scene are not for one of the places where it is shown.
        if obs["id"] != "scene" {
            self.hotkeys(id, obs);
        }
        Some(id)
    }

    /// The hotkeys of a scene or a source, and of what is in it.
    fn hotkeys(&mut self, id: Id, obs: &'a Value) {
        let owner = word(obs, "name");
        for (name, bindings) in obs["hotkeys"].as_object().into_iter().flatten() {
            let layer = |begin: &str| self.items.get(&(owner, name.strip_prefix(begin)?.parse().ok()?)).copied();
            let acts = match (layer("libobs.show_scene_item."), layer("libobs.hide_scene_item.")) {
                (Some(layer), _) => vec![Act::Show(layer)],
                (_, Some(layer)) => vec![Act::Hide(layer)],
                _ => acts(name, id),
            };
            self.press(&format!("{owner}, {name}"), bindings, &acts);
        }
    }

    fn press(&mut self, what: &str, bindings: &Value, acts: &[Act]) {
        for combo in combos(bindings) {
            match combo {
                Some(combo) if !acts.is_empty() => self.project.hotkeys.extend(acts.iter().map(|act| Hotkey { act: *act, combo })),
                _ => note(&mut self.notes, About::Unknown, format!("the hotkey of {what}")),
            }
        }
    }

    /// Everything that is not made of layers.
    fn source(&mut self, id: &str, name: &str, of: &Value) -> Option<Source> {
        let files = |key: &str| of[key].as_array().into_iter().flatten().map(|f| path(f, "value")).collect::<Vec<_>>();
        // Older versions have no number at the end.
        let kind = id.rsplit_once("_v").filter(|(_, n)| n.parse::<u32>().is_ok()).map_or(id, |(kind, _)| kind);
        let device = || Some(word(of, "device_id")).filter(|d| !matches!(*d, "" | "default" | "disabled")).map(str::to_owned);
        let restarts = || matches!(word(of, "playback_behavior"), "" | "stop_restart");
        Some(match kind {
            "image_source" => Source::Picture { file: path(of, "file") },
            "text_gdiplus" | "text_ft2_source" => Source::Text(self.text(kind == "text_gdiplus", name, of)),
            "ffmpeg_source" if yes(of, "is_local_file", true) => Source::Media(Media {
                files: vec![path(of, "local_file")],
                looped: yes(of, "looping", false),
                restart: yes(of, "restart_on_activate", true),
                vanish: yes(of, "clear_on_media_end", true),
                speed: whole(of, "speed_percent", 100),
            }),
            "ffmpeg_source" => {
                note(&mut self.notes, About::Away, format!("{name}: a video from the internet"));
                return None;
            }
            "vlc_source" => Source::Media(Media { files: files("playlist"), looped: yes(of, "loop", true), restart: restarts(), vanish: true, speed: 100 }),
            "slideshow" => Source::Slides(Slides {
                files: files("files"),
                every: whole(of, "slide_time", 8000),
                fade: if word(of, "transition") == "cut" { 0 } else { whole(of, "transition_speed", 700) },
                looped: yes(of, "loop", true),
                shuffled: yes(of, "randomize", false),
                restart: word(of, "playback_behavior") == "stop_restart",
            }),
            "browser_source" => {
                let (usual, address) = (Page::default(), word(of, "url"));
                let sealed = if address.is_empty() { Some(String::new()) } else { self.here.seal(address) };
                if sealed.is_none() {
                    note(&mut self.notes, About::Other, format!("{name}: its address cannot be encrypted. Write it again in the properties."));
                }
                Source::Browser(Page {
                    sealed: sealed.unwrap_or_default(),
                    file: yes(of, "is_local_file", false).then(|| path(of, "local_file")),
                    size: (whole(of, "width", usual.size.0), whole(of, "height", usual.size.1)),
                    // Otherwise as many as the video has.
                    fps: if yes(of, "fps_custom", false) { whole(of, "fps", 30) } else { 60 },
                    css: of["css"].as_str().map_or(usual.css, str::to_owned),
                    mute: false,
                    close: yes(of, "shutdown", false),
                    refresh: yes(of, "restart_when_active", false),
                })
            }
            // On a Mac, the newer one is also for windows and programs, which it knows by numbers that do not last.
            "monitor_capture" | "display_capture" | "screen_capture" if kind != "screen_capture" || whole(of, "type", 0) == 0 => {
                let (called, cursor) = if kind == "monitor_capture" { ("monitor_id", "capture_cursor") } else { ("display_uuid", "show_cursor") };
                let device = self.here.display(word(of, called)).or_else(|| {
                    note(&mut self.notes, About::Other, format!("{name}: its display is not there. The main one is used."));
                    self.here.display("")
                });
                Source::Display { device: device?, cursor: yes(of, cursor, true) }
            }
            "window_capture" => {
                let (program, title) = window(of)?;
                Source::Window { program, title, cursor: yes(of, "cursor", true) }
            }
            "game_capture" => {
                let (program, title) = window(of).unwrap_or_default();
                let pick = match word(of, "capture_mode") {
                    "window" => Pick::Window,
                    "hotkey" => Pick::Front,
                    // Collections from before there were modes.
                    "" if !yes(of, "capture_any_fullscreen", true) => Pick::Window,
                    _ => Pick::Fullscreen,
                };
                Source::Game(Game { pick, program, title, cursor: yes(of, "capture_cursor", true) })
            }
            "dshow_input" | "v4l2_input" => {
                let called = if kind == "v4l2_input" { word(of, "device_id").to_owned() } else { word(of, "video_device_id").replace("#3A", ":").replace("#22", "#") };
                let device = self.here.webcam(&called).unwrap_or_else(|| {
                    note(&mut self.notes, About::Other, format!("{name}: its camera is not there. Choose one in its properties."));
                    // Not empty: that would be any camera.
                    format!("not there: {called}")
                });
                // Otherwise it is as the camera likes it. Of the numbers that are no time, each stands for as many pictures as it gives.
                let mode = word(of, "resolution").split_once('x').filter(|_| whole(of, "res_type", 0) == 1).and_then(|(wide, high)| {
                    let long = of["frame_interval"].as_i64().filter(|long| *long > 0);
                    Some(Mode { size: (wide.parse().ok()?, high.parse().ok()?), fps: long.map_or(60, |long| ((10_000_000 + long / 2) / long) as u32) })
                });
                Source::Webcam { device, off: !yes(of, "active", true), mode }
            }
            "wasapi_output_capture" => Source::Desktop { device: device() },
            // It has the name of what listens to the speakers, and not theirs.
            "pulse_output_capture" => Source::Desktop { device: device().map(|d| d.strip_suffix(".monitor").unwrap_or(&d).to_owned()) },
            // A Mac gives the sound of all of them.
            "coreaudio_output_capture" => Source::Desktop { device: None },
            "sck_audio_capture" if whole(of, "type", 0) == 0 => Source::Desktop { device: None },
            "wasapi_input_capture" | "pulse_input_capture" | "coreaudio_input_capture" => Source::Microphone { device: device() },
            "wasapi_process_output_capture" => {
                let (program, title) = window(of)?;
                Source::Program { program, title }
            }
            // Of a plugin that many have: <https://github.com/bozbez/win-capture-audio>. It has a list of programs.
            "audio_capture" if whole(of, "mode", 0) == 0 && !yes(of, "exclude", false) => {
                let mut programs = of["executable_list"].as_array().into_iter().flatten().map(|p| word(p, "value"));
                let program = programs.next().unwrap_or_default().to_owned();
                if programs.next().is_some() {
                    note(&mut self.notes, About::Other, format!("{name}: only {program} is heard, the first of its programs. Add a source for each of the others."));
                }
                Source::Program { program, title: String::new() }
            }
            _ => {
                note(&mut self.notes, About::Unknown, format!("{name} ({id})"));
                return None;
            }
        })
    }

    fn text(&mut self, windows: bool, name: &str, of: &Value) -> Text {
        let font = &of["font"];
        let (face, high) = (match word(font, "face") { "" => "Arial", face => face }, number(font, "size", 36.0));
        let part = self.here.letters(face);
        if part.is_none() {
            note(&mut self.notes, About::Font, face.to_owned());
        }
        // One of the two measures the lines, and the other the letters.
        let base = Text { font: face.into(), size: if windows { high * part.unwrap_or(0.8) } else { high }, bold: whole(font, "flags", 0) & 1 != 0, italic: whole(font, "flags", 0) & 2 != 0, text: word(of, "text").into(), ..Text::default() };
        if whole(font, "flags", 0) & 12 != 0 {
            note(&mut self.notes, About::Other, format!("{name}: its letters are not underlined or struck out."));
        }
        if yes(of, "vertical", false) || yes(of, "chatlog", false) || yes(of, "log_mode", false) {
            note(&mut self.notes, About::Other, format!("{name}: it is an ordinary text, neither upright nor a chat log."));
        }
        let percent = |key: &str| number(of, key, 100.0) / 100.0;
        if !windows {
            let (first, second) = (rgb(of, "color1", 0xFFFF_FFFF), rgb(of, "color2", 0xFFFF_FFFF));
            return Text {
                file: yes(of, "from_file", false).then(|| path(of, "text_file")),
                rgb: first,
                gradient: (first != second).then_some(Gradient { paint: Paint { rgb: second, seen: 1.0 }, degrees: 90.0 }),
                outline: yes(of, "outline", false).then_some(Outline { wide: 4.0, paint: Paint { rgb: [0; 3], seen: 1.0 } }),
                ..base
            };
        }
        let paint = |key: &str, seen: &str, usual: u32| Paint { rgb: rgb(of, key, usual), seen: percent(seen) };
        let side = |key: &str| match word(of, key) {
            "center" => Align::Middle,
            "right" | "bottom" => Align::End,
            _ => Align::Start,
        };
        Text {
            file: yes(of, "read_from_file", false).then(|| path(of, "file")),
            rgb: rgb(of, "color", 0xFFFF_FFFF),
            seen: percent("opacity"),
            gradient: yes(of, "gradient", false).then(|| Gradient { paint: paint("gradient_color", "gradient_opacity", 0xFFFF_FFFF), degrees: number(of, "gradient_dir", 90.0) }),
            // Half of it is under the letters.
            outline: yes(of, "outline", false).then(|| Outline { wide: number(of, "outline_size", 2.0), paint: paint("outline_color", "outline_opacity", 0xFFFF_FFFF) }),
            back: Some(Paint { rgb: rgb(of, "bk_color", 0), seen: number(of, "bk_opacity", 0.0) / 100.0 }).filter(|b| b.seen > 0.0),
            letters: match whole(of, "transform", 0) {
                1 => Letters::Upper,
                2 => Letters::Lower,
                _ => Letters::AsTyped,
            },
            across: side("align"),
            down: side("valign"),
            frame: yes(of, "extents", false).then(|| Frame { size: (whole(of, "extents_cx", 100), whole(of, "extents_cy", 100)), wrap: yes(of, "extents_wrap", true) }),
            ..base
        }
    }

    /// Gives `to`, a source or a scene, the filters it has in OBS.
    fn filters(&mut self, to: Id, obs: &Value) {
        let owner = word(obs, "name");
        for filter in obs["filters"].as_array().into_iter().flatten() {
            let (id, name, of) = (versioned(filter), word(filter, "name"), &filter["settings"]);
            let Some(mut kind) = kind(id, of) else {
                note(&mut self.notes, About::Unknown, format!("{owner}: the filter {name} ({id})"));
                continue;
            };
            check(&mut self.notes, owner, kind.file_mut().into_iter().collect());
            let compressor = matches!(kind, Kind::Compressor { .. });
            let Some(made) = self.project.add_filter(to, name, kind) else { continue };
            self.project.filters_mut(to).into_iter().flatten().filter(|f| f.id == made).for_each(|f| f.on = yes(filter, "enabled", true));
            if compressor && !matches!(word(of, "sidechain_source"), "" | "none") {
                self.beside.push((to, made, word(of, "sidechain_source").into()));
            }
        }
    }

    fn transitions(&mut self, obs: &Value) {
        for transition in obs["transitions"].as_array().into_iter().flatten() {
            let (id, name, of) = (word(transition, "id"), word(transition, "name"), &transition["settings"]);
            let side = match word(of, "direction") {
                "right" => Side::Right,
                "up" => Side::Up,
                "down" => Side::Down,
                _ => Side::Left,
            };
            let mut way = match id {
                // These two are always there.
                "cut_transition" | "fade_transition" => continue,
                "swipe_transition" => Way::Swipe { to: side, inwards: yes(of, "swipe_in", false) },
                "slide_transition" => Way::Slide { to: side },
                "fade_to_color_transition" => Way::Color { rgb: rgb(of, "color", 0xFF00_0000), at: number(of, "switch_point", 50.0) / 100.0 },
                "wipe_transition" => Way::Luma { shape: shape(word(of, "luma_image")), soft: number(of, "luma_softness", 0.03), invert: yes(of, "luma_invert", false) },
                "obs_stinger_transition" => {
                    let (point, frames) = (whole(of, "transition_point", 0), whole(of, "tp_type", 0) == 1);
                    if frames {
                        note(&mut self.notes, About::Other, format!("{name}: its transition point is counted as if the video had 60 pictures a second."));
                    }
                    if yes(of, "track_matte_enabled", false) {
                        note(&mut self.notes, About::Other, format!("{name}: its track matte is not used."));
                    }
                    Way::Stinger { file: path(of, "path"), point: if frames { point.saturating_mul(1000) / 60 } else { point }, dip: whole(of, "audio_fade_style", 0) == 0 }
                }
                _ => {
                    note(&mut self.notes, About::Unknown, format!("the transition {name} ({id})"));
                    continue;
                }
            };
            if let Way::Stinger { file, .. } = &mut way {
                check(&mut self.notes, name, vec![file]);
            }
            let id = self.project.add_transition(way);
            self.project.rename_transition(id, name);
        }
        self.project.transition = Timed { transition: self.way(word(obs, "current_transition")), millis: whole(obs, "transition_duration", 300) };
        let quick: Vec<(Timed, bool, &Value)> = obs["quick_transitions"].as_array().into_iter().flatten().map(|q| (Timed { transition: self.way(word(q, "name")), millis: whole(q, "duration", 300) }, yes(q, "fade_to_black", false), &q["hotkeys"])).collect();
        if !quick.is_empty() {
            self.project.quick.clear();
            for (timed, black, keys) in quick {
                let id = self.project.add_quick(timed, black);
                self.press("a quick transition", keys, &[Act::Quick(id)]);
            }
        }
    }

    /// The transition with this name. OBS calls its own two in its language, and does not say which is which.
    fn way(&mut self, name: &str) -> Id {
        if let Some(known) = self.project.transitions.iter().find(|t| t.name == name) {
            return known.id;
        }
        if !name.is_empty() {
            note(&mut self.notes, About::Other, format!("the transition {name}: it is Fade here."));
        }
        self.project.transitions.iter().find(|t| t.way == Way::Fade).map_or(0, |t| t.id)
    }

    /// The scenes that follow the window in front, and the scripts.
    fn tools(&mut self, of: &Value) {
        let from = &of["auto-scene-switcher"];
        for one in from["switches"].as_array().into_iter().flatten() {
            let (title, name) = (word(one, "window_title"), word(one, "scene"));
            let Some(scene) = self.scenes.get(name) else { continue };
            // OBS takes patterns there. The most usual one only means that there may be more on this side.
            let words = title.trim_matches(['^', '$']).trim_start_matches(".*").trim_end_matches(".*");
            if words.contains(['\\', '*', '+', '?', '[', ']', '|', '{', '}']) {
                note(&mut self.notes, About::Other, format!("Automatic Scene Switcher: \"{title}\" is a pattern in OBS. Here it is looked for as it is written."));
            }
            self.project.switcher.rules.push((words.to_owned(), *scene));
        }
        self.project.switcher.on = yes(from, "active", false);
        self.project.switcher.otherwise = self.scenes.get(word(from, "non_matching_scene")).copied().filter(|_| yes(from, "switch_if_not_matching", false));
        for script in of["scripts-tool"].as_array().into_iter().flatten() {
            let path = word(script, "path");
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            note(&mut self.notes, About::Unknown, format!("the script {name}"));
        }
    }

    /// What can only be done when everything is there.
    fn finish(&mut self) {
        for (of, filter, name) in std::mem::take(&mut self.beside) {
            let listens = self.inputs.get(name.as_str()).copied().flatten().or_else(|| self.project.inputs.iter().find(|i| i.name == name).map(|i| i.id));
            for filter in self.project.filters_mut(of).into_iter().flatten().filter(|f| f.id == filter) {
                if let Kind::Compressor { beside, .. } = &mut filter.kind {
                    *beside = listens;
                }
            }
        }
    }
}

/// What something is in OBS. Its `id` alone does not say how old it is, and so how its settings are meant.
fn versioned(of: &Value) -> &str {
    match word(of, "versioned_id") {
        "" => word(of, "id"),
        id => id,
    }
}

fn color(of: &Value, usual: u32) -> Source {
    let Paint { rgb, seen } = paint(of, "color", usual);
    Source::Color { rgb, seen }
}

/// The shape that comes closest to one of the pictures that OBS wipes with.
fn shape(picture: &str) -> Shape {
    let is = |names: &[&str]| names.iter().any(|n| picture.starts_with(n));
    match picture {
        "" | "linear-h.png" => Shape::Across,
        "linear-v.png" => Shape::Down,
        _ if is(&["linear"]) => Shape::Slope,
        _ if is(&["circle", "iris"]) => Shape::Circle,
        _ if is(&["clock", "spiral"]) => Shape::Clock,
        _ if is(&["barndoor"]) => Shape::Doors,
        _ if is(&["blinds", "strip", "zigzag", "parallel"]) => Shape::Blinds,
        _ if is(&["checker", "squares"]) => Shape::Checkers,
        _ if is(&["box", "square", "diamond"]) => Shape::Diamond,
        _ if is(&["burst"]) => Shape::Burst,
        _ => Shape::Dust,
    }
}

/// A filter of OBS. Its numbers mean the same here, with a few exceptions in the oldest ones.
fn kind(id: &str, of: &Value) -> Option<Kind> {
    let n = |key: &str, usual: f64| number(of, key, usual);
    let old = !id.ends_with("_v2");
    let key = |usual: u32| match word(of, "key_color_type") {
        "blue" => [0, 0, 255],
        "magenta" => [255, 0, 255],
        "red" => [255, 0, 0],
        "custom" => rgb(of, "key_color", usual),
        _ => [0, 255, 0],
    };
    Some(match id.trim_end_matches("_v2") {
        "crop_filter" if yes(of, "relative", true) => Kind::Crop { left: n("left", 0.0), top: n("top", 0.0), right: n("right", 0.0), bottom: n("bottom", 0.0) },
        "color_filter" => Kind::Color {
            gamma: n("gamma", 0.0),
            contrast: n("contrast", 0.0),
            brightness: n("brightness", 0.0),
            saturation: n("saturation", 0.0),
            hue: n("hue_shift", 0.0),
            // In percent at first.
            opacity: if old { n("opacity", 100.0) / 100.0 } else { n("opacity", 1.0) },
            multiply: rgb(of, if old { "color" } else { "color_multiply" }, 0xFFFF_FFFF),
            add: rgb(of, "color_add", 0),
        },
        "chroma_key_filter" => Kind::ChromaKey { rgb: key(0xFF00), similarity: n("similarity", 400.0), smoothness: n("smoothness", 80.0), spill: n("spill", 100.0) },
        "color_key_filter" => Kind::ColorKey { rgb: key(0xFF00), similarity: n("similarity", 80.0), smoothness: n("smoothness", 50.0) },
        "luma_key_filter" => Kind::LumaKey { least: n("luma_min", 0.0), most: n("luma_max", 1.0), soft_least: n("luma_min_smooth", 0.0), soft_most: n("luma_max_smooth", 0.0) },
        "sharpness_filter" => Kind::Sharpen { amount: n("sharpness", 0.08) },
        "scroll_filter" => Kind::Scroll { across: n("speed_x", 0.0), down: n("speed_y", 0.0), repeat: yes(of, "loop", true) },
        "mask_filter" => Kind::Mask {
            file: path(of, "image_path"),
            how: match word(of, "type") {
                "mask_alpha_filter.effect" => Mask::Alpha,
                "blend_mul_filter.effect" => Mask::Multiply,
                "blend_add_filter.effect" => Mask::Add,
                "blend_sub_filter.effect" => Mask::Subtract,
                _ => Mask::Light,
            },
            rgb: rgb(of, "color", 0xFFFF_FFFF),
            opacity: if old { n("opacity", 100.0) / 100.0 } else { n("opacity", 1.0) },
            stretch: yes(of, "stretch", false),
        },
        "clut_filter" => Kind::Lut { file: path(of, "image_path"), amount: n("clut_amount", 1.0) },
        "gpu_delay" | "async_delay_filter" => Kind::Delay { millis: n("delay_ms", 0.0) },
        "scale_filter" => {
            let (w, h) = word(of, "resolution").split_once('x')?;
            Kind::Scale { width: w.trim().parse().ok()?, height: h.trim().parse().ok()?, pixels: word(of, "sampling") == "point" }
        }
        "gain_filter" => Kind::Gain { db: n("db", 0.0) },
        "noise_suppress_filter" => Kind::Denoise,
        "noise_gate_filter" => Kind::Gate { open: n("open_threshold", -26.0), close: n("close_threshold", -32.0), attack: n("attack_time", 25.0), hold: n("hold_time", 200.0), release: n("release_time", 150.0) },
        "expander_filter" => {
            // A gate is one that is steep.
            let gate = word(of, "presets") == "gate";
            Kind::Expander { ratio: n("ratio", if gate { 10.0 } else { 2.0 }), threshold: n("threshold", -40.0), attack: n("attack_time", 10.0), release: n("release_time", if gate { 125.0 } else { 50.0 }), gain: n("output_gain", 0.0) }
        }
        "compressor_filter" => Kind::Compressor { ratio: n("ratio", 10.0), threshold: n("threshold", -18.0), attack: n("attack_time", 6.0), release: n("release_time", 60.0), gain: n("output_gain", 0.0), beside: None },
        "limiter_filter" => Kind::Limiter { threshold: n("threshold", -6.0), release: n("release_time", 60.0) },
        "basic_eq_filter" => Kind::Equalizer { low: n("low", 0.0), mid: n("mid", 0.0), high: n("high", 0.0) },
        "invert_polarity_filter" => Kind::Invert,
        _ => return None,
    })
}

/// The tables of a pack's script, as OBS would save what the script makes of them. The script is in `folder`.
fn pack(script: &str, folder: &Path) -> Option<Value> {
    let tables = lua::tables(script);
    let base = folder.to_string_lossy().replace('\\', "/");
    let inside = tables.get("META").map_or("", |m| word(m, "subfolder")).trim_matches('/');
    let base = if inside.is_empty() { &base } else { base.strip_suffix(inside).unwrap_or(&base) }.trim_end_matches('/').to_owned();
    let mut this = Pack { base, sources: Vec::new(), made: HashMap::new() };
    let list = |name: &str| tables.get(name).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut order: Vec<Value> = list("SCENES").iter().map(|scene| json!({ "name": this.add(scene) })).collect();
    let alone = list("SOURCES");
    if !alone.is_empty() {
        let items: Vec<Value> = alone.iter().map(|source| json!({ "source_data": source })).collect();
        order.push(json!({ "name": this.add(&json!({ "id": "scene", "name": "Sources", "sceneitems": items })) }));
    }
    let transitions: Vec<Value> = list("TRANSITIONS").iter().map(|t| this.plain(t)).collect();
    Some(json!({ "name": tables.get("META").map_or("", |m| word(m, "description")), "sources": this.sources, "scene_order": order, "transitions": transitions, "resolution": { "x": 1920, "y": 1080 } }))
}

struct Pack {
    /// The folder that its paths begin with.
    base: String,
    sources: Vec<Value>,
    /// What was made with each name, and what it is called.
    made: HashMap<String, Vec<(Value, String)>>,
}

impl Pack {
    /// Without what is in it.
    fn plain(&self, of: &Value) -> Value {
        let mut settings = serde_json::from_str(word(of, "settings_json")).unwrap_or(Value::Null);
        fill(&mut settings, &self.base);
        let filters: Vec<Value> = of["filters"].as_array().into_iter().flatten().map(|f| self.plain(f)).collect();
        json!({ "id": of["id"], "name": of["name"], "settings": settings, "filters": filters })
    }

    /// Adds a source and what is in it, and says what it is called. The same twice is one, and something else
    /// with the same name gets a number.
    fn add(&mut self, of: &Value) -> String {
        let name = word(of, "name");
        if let Some((_, called)) = self.made.get(name).and_then(|made| made.iter().find(|(same, _)| same == of)) {
            return called.clone();
        }
        let mut new = self.plain(of);
        if let Some(items) = of["sceneitems"].as_array() {
            let mut items: Vec<Value> = items.iter().map(|item| self.item(item)).collect();
            // The script puts each one below those that are in the group already.
            if of["id"] == "group" {
                items.reverse();
            }
            if !new["settings"].is_object() {
                new["settings"] = json!({});
            }
            new["settings"]["items"] = items.into();
        }
        let taken: HashSet<&str> = self.sources.iter().map(|s| word(s, "name")).collect();
        let called = std::iter::once(name.to_owned()).chain((2..).map(|n| format!("{name} {n}"))).find(|n| !taken.contains(n.as_str())).expect("numbers do not end");
        new["name"] = called.clone().into();
        self.sources.push(new);
        self.made.entry(name.to_owned()).or_default().push((of.clone(), called.clone()));
        called
    }

    fn item(&mut self, of: &Value) -> Value {
        let (how, crop) = (&of["transform_info"], &of["crop"]);
        json!({
            "name": self.add(&of["source_data"]), "visible": of["is_visible"], "pos": how["pos"], "scale": how["scale"], "rot": how["rot"], "align": how["alignment"],
            "bounds": how["bounds"], "bounds_type": how["bounds_type"], "bounds_align": how["bounds_alignment"],
            "crop_left": crop["left"], "crop_top": crop["top"], "crop_right": crop["right"], "crop_bottom": crop["bottom"],
        })
    }
}

/// Puts the pack's folder in all the texts that ask for it.
fn fill(value: &mut Value, base: &str) {
    match value {
        Value::String(text) if text.contains("{{!PATH!}}") => *text = text.replace("{{!PATH!}}", base),
        Value::Array(all) => all.iter_mut().for_each(|v| fill(v, base)),
        Value::Object(all) => all.values_mut().for_each(|v| fill(v, base)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Filter;
    use crate::keys::{Combo, Held};

    struct Fake;

    impl Here for Fake {
        fn seal(&self, address: &str) -> Option<String> {
            Some(format!("sealed {}", address.len()))
        }

        fn size(&self, source: &Source) -> Option<Size> {
            match source {
                Source::Picture { .. } | Source::Text(_) => Some((200, 100)),
                Source::Browser(page) => Some(page.size),
                Source::Media(_) => Some((640, 360)),
                _ => None,
            }
        }

        fn letters(&self, font: &str) -> Option<f32> {
            (font == "Arial").then_some(0.75)
        }

        fn display(&self, called: &str) -> Option<String> {
            matches!(called, "" | "second").then(|| format!("display {called}"))
        }

        fn webcam(&self, called: &str) -> Option<String> {
            called.starts_with("Cam:").then(|| called.to_owned())
        }
    }

    fn import(obs: &Value) -> Imported {
        read(Path::new("C:/there/My show.json"), &serde_json::to_vec(obs).unwrap(), (1920, 1080), &Fake).expect("it is one")
    }

    /// Where OBS shows a picture of 200 by 100 pixels, and how it is turned.
    fn placed(mut item: Value) -> (Layer, [f32; 4]) {
        item["name"] = "Picture".into();
        let got = import(&json!({ "sources": [
            { "id": "scene", "name": "One", "settings": { "items": [item] } },
            { "id": "image_source", "name": "Picture", "settings": {} },
        ] }));
        let layer = got.project.scenes[0].layers[0].clone();
        let r = layer.place;
        (layer, [r.x, r.y, r.w, r.h].map(|n| (n * 100.0).round() / 100.0))
    }

    #[test]
    fn everything_is_where_obs_shows_it() {
        let at = |x: i32, y: i32| json!({ "x": x, "y": y });
        // By its upper left corner, by its middle, and by its lower right corner.
        assert_eq!(placed(json!({ "pos": at(100, 50), "scale": at(2, 2), "align": 5 })).1, [100.0, 50.0, 400.0, 200.0]);
        assert_eq!(placed(json!({ "pos": at(100, 50), "align": 0 })).1, [0.0, 0.0, 200.0, 100.0]);
        assert_eq!(placed(json!({ "pos": at(300, 300), "align": 10 })).1, [100.0, 200.0, 200.0, 100.0]);
        // Turned around its corner, it hangs down to the left of it: its middle is at 450, 600.
        let (turned, place) = placed(json!({ "pos": at(500, 500), "align": 5, "rot": 90.0 }));
        assert_eq!((turned.degrees, place), (90.0, [350.0, 550.0, 200.0, 100.0]));
        // Mirrored it lies on the other side of its place.
        let (mirrored, place) = placed(json!({ "pos": at(300, 0), "scale": at(-1, 1), "align": 5 }));
        assert_eq!((mirrored.flip, mirrored.stretch, place), ((true, false), false, [100.0, 0.0, 200.0, 100.0]));
        let (wide, place) = placed(json!({ "scale": at(3, 1), "align": 5 }));
        assert_eq!((wide.stretch, place), (true, [0.0, 0.0, 600.0, 100.0]));
        let (cut, place) = placed(json!({ "align": 5, "crop_left": 100, "crop_bottom": 20 }));
        assert_eq!((cut.crop, place), (Crop { left: 100, bottom: 20, ..Crop::default() }, [0.0, 0.0, 100.0, 80.0]));
    }

    #[test]
    fn a_picture_is_in_its_box_as_in_obs() {
        let boxed = |kind: u32, inside: u32| placed(json!({ "pos": { "x": 1000, "y": 100 }, "align": 5, "bounds_type": kind, "bounds_align": inside, "bounds": { "x": 400, "y": 400 } }));
        let (stretched, place) = boxed(1, 0);
        assert_eq!((stretched.stretch, place), (true, [1000.0, 100.0, 400.0, 400.0]));
        // One that fits into it stays a box; at the top of it, it is only as large as the picture.
        let (fits, place) = boxed(2, 0);
        assert_eq!((fits.stretch, place), (false, [1000.0, 100.0, 400.0, 400.0]));
        assert_eq!(boxed(2, 5).1, [1000.0, 100.0, 400.0, 200.0]);
        assert_eq!(boxed(2, 10).1, [1000.0, 300.0, 400.0, 200.0]);
        // All of the box, only as wide, only as high.
        assert_eq!(boxed(3, 0).1, [800.0, 100.0, 800.0, 400.0]);
        assert_eq!(boxed(4, 0).1, [1000.0, 200.0, 400.0, 200.0]);
        assert_eq!(boxed(5, 5).1, [1000.0, 100.0, 800.0, 400.0]);
        // It is small enough, and only put into the middle.
        assert_eq!(boxed(6, 0).1, [1100.0, 250.0, 200.0, 100.0]);
    }

    #[test]
    fn a_collection_of_obs_comes_in() {
        let got = import(&json!({
            "name": "Stream", "current_scene": "Game", "scene_order": [{ "name": "Intro" }, { "name": "Game" }], "resolution": { "x": 2560, "y": 1440 },
            "current_transition": "Swoosh", "transition_duration": 700,
            "transitions": [
                { "id": "obs_stinger_transition", "name": "Swoosh", "settings": { "path": "C:/none/swoosh.webm", "transition_point": 900, "audio_fade_style": 1 } },
                { "id": "slide_transition", "name": "Push", "settings": { "direction": "up" } },
                { "id": "move_transition", "name": "Move", "settings": {} },
            ],
            "quick_transitions": [{ "name": "Fade", "duration": 500, "fade_to_black": true, "hotkeys": [{ "key": "OBS_KEY_F4" }] }, { "name": "Move", "duration": 1 }],
            "DesktopAudioDevice1": { "id": "wasapi_output_capture", "name": "Desktop Audio", "settings": { "device_id": "default" }, "volume": 0.5, "mixers": 5 },
            "AuxAudioDevice1": { "id": "wasapi_input_capture", "name": "Mic", "settings": { "device_id": "{mic}" }, "muted": true, "sync": 120_000_000, "monitoring_type": 2, "flags": 2, "push-to-talk": true, "push-to-talk-delay": 90,
                "hotkeys": { "libobs.mute": [{ "key": "OBS_KEY_M", "control": true }], "libobs.unmute": [], "libobs.push-to-talk": [{ "key": "OBS_KEY_MOUSE4" }, { "control": true }], "Plugin.Own": [] },
                "filters": [{ "id": "compressor_filter", "name": "Duck", "settings": { "ratio": 4.0, "sidechain_source": "Music" } }, { "id": "vst_filter", "name": "Plugin", "settings": {} }] },
            "groups": [{ "id": "group", "name": "Box", "settings": { "cx": 500, "cy": 300, "items": [{ "id": 1, "name": "Label", "pos": { "x": 10.0, "y": 20.0 }, "align": 5 }] },
                "hotkeys": { "libobs.hide_scene_item.1": [{ "key": "OBS_KEY_F6" }] } }],
            "sources": [
                { "id": "scene", "name": "Game", "hotkeys": { "OBSBasic.SelectScene": [{ "key": "OBS_KEY_NUM1" }], "libobs.show_scene_item.1": [{ "key": "OBS_KEY_F5" }], "libobs.show_scene_item.9": [] }, "settings": { "items": [
                    { "id": 1, "name": "Screen", "visible": true, "align": 5 },
                    { "name": "Box", "visible": false, "locked": true, "pos": { "x": 100.0, "y": 100.0 }, "scale": { "x": 2.0, "y": 2.0 }, "align": 5 },
                    { "name": "Label", "group_item_backup": true },
                    { "name": "Intro", "align": 5, "scale": { "x": 0.5, "y": 0.5 } },
                    { "name": "Gone" },
                ] }, "filters": [{ "id": "color_filter", "name": "Grey", "enabled": false, "settings": { "saturation": -1.0, "opacity": 50 } }] },
                { "id": "scene", "name": "Intro", "settings": { "items": [{ "name": "Alerts" }, { "name": "Music" }, { "name": "Back" }, { "name": "Calls" }] }, "private_settings": { "transition": "Push", "transition_duration": 450 } },
                { "id": "monitor_capture", "name": "Screen", "settings": { "monitor_id": "second", "capture_cursor": false } },
                { "id": "text_gdiplus", "versioned_id": "text_gdiplus_v3", "name": "Label", "settings": { "text": "Hi", "font": { "face": "Arial", "size": 40, "flags": 1 }, "color": 4_278_190_335u32, "outline": true, "outline_size": 6, "align": "center" } },
                { "id": "browser_source", "name": "Alerts", "settings": { "url": "https://alerts.example/secret", "width": 1000, "height": 500, "shutdown": true } },
                { "id": "ffmpeg_source", "name": "Music", "settings": { "local_file": "C:/none/song.mp3", "looping": true } },
                { "id": "audio_capture", "name": "Calls", "settings": { "executable_list": [{ "value": "calls.exe" }, { "value": "other.exe" }] } },
                { "id": "color_source_v3", "name": "Back", "settings": { "color": 2_147_483_648u32 } },
            ],
        }));
        let p = &got.project;
        assert_eq!((got.name.as_str(), p.canvas, p.scene().name.as_str()), ("Stream", (2560, 1440), "Game"));
        assert_eq!(p.scenes.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Intro", "Game"]);
        let input = |name: &str| p.inputs.iter().find(|i| i.name == name).unwrap();
        let (game, intro) = (&p.scenes[1], &p.scenes[0]);
        assert_eq!(game.layers.iter().map(|l| (l.input, l.visible, l.locked)).collect::<Vec<_>>(), [(input("Screen").id, true, false), (input("Box").id, false, true), (input("Intro").id, true, false)]);
        assert_eq!((game.layers[1].place, game.layers[2].place), (Rect::new(100.0, 100.0, 1000.0, 600.0), Rect::new(0.0, 0.0, 1280.0, 720.0)));
        assert_eq!(input("Screen").source, Source::Display { device: "display second".into(), cursor: false });
        let Source::Group(group) = &input("Box").source else { panic!() };
        assert_eq!((group.size, group.layers.len(), group.layers[0].place), ((500, 300), 1, Rect::new(10.0, 20.0, 200.0, 100.0)));
        let Source::Text(text) = &input("Label").source else { panic!() };
        assert_eq!((text.text.as_str(), text.size, text.bold, text.rgb, text.outline.unwrap().wide, text.across), ("Hi", 30.0, true, [255, 0, 0], 6.0, Align::Middle));
        let Source::Browser(page) = &input("Alerts").source else { panic!() };
        assert_eq!((page.sealed.as_str(), page.size, page.close, page.fps), ("sealed 29", (1000, 500), true, 60));
        assert_eq!(input("Back").source, Source::Color { rgb: [0; 3], seen: 128.0 / 255.0 });
        assert_eq!(intro.layers[2].place, Rect::new(-1280.0 + 1280.0, 0.0, 2560.0, 1440.0));
        assert_eq!(input("Calls").source, Source::Program { program: "calls.exe".into(), title: String::new() });
        assert!(got.notes[&About::Other].iter().any(|n| n.starts_with("Calls: only calls.exe")));
        let mic = input("Mic");
        assert_eq!((mic.global, mic.muted, &mic.source), (true, true, &Source::Microphone { device: Some("{mic}".into()) }));
        assert_eq!(mic.audio, Audio { offset: 120, mono: true, monitor: Monitor::Both, talk: Push { on: true, delay: 90 }, ..Audio::default() });
        assert!(matches!(mic.filters[..], [Filter { kind: Kind::Compressor { ratio: 4.0, beside: Some(id), .. }, .. }] if id == input("Music").id));
        assert_eq!((input("Desktop Audio").volume, input("Desktop Audio").audio.tracks), (0.5, 5));
        assert!(matches!(game.filters[..], [Filter { on: false, kind: Kind::Color { saturation: -1.0, opacity: 0.5, .. }, .. }]));
        assert_eq!(p.way_to(game.id), (Way::Stinger { file: "C:/none/swoosh.webm".into(), point: 900, dip: false }, 700));
        assert_eq!(p.way_to(intro.id), (Way::Slide { to: Side::Up }, 450));
        assert_eq!(p.quick.iter().map(|q| (q.timed.millis, q.black)).collect::<Vec<_>>(), [(500, true), (50, false)]);
        let hot = |act, key, ctrl| Hotkey { act, combo: Combo { key, held: Held { ctrl, ..Held::default() } } };
        let mut keys = p.hotkeys.clone();
        keys.sort_by_key(|h| h.combo.key);
        assert_eq!(keys, [hot(Act::PushToTalk(mic.id), 5, false), hot(Act::Mute(mic.id), 0x4D, true), hot(Act::Scene(game.id), 0x61, false), hot(Act::Quick(p.quick[0].id), 0x73, false), hot(Act::Show(game.layers[0].id), 0x74, false), hot(Act::Hide(group.layers[0].id), 0x75, false)]);
        // Of the last one, a hotkey with nothing but Ctrl.
        assert_eq!((got.notes[&About::Lost].len(), got.notes[&About::Unknown].len()), (2, 3), "{:?}", got.notes);
        assert!(!format!("{:?}", got.notes).contains("alerts.example"));
    }

    #[test]
    fn how_old_something_is_counts() {
        let color = |id: &str| import(&json!({ "scene_order": [{ "name": "A" }], "sources": [
            { "name": "A", "id": "scene", "settings": { "items": [{ "name": "Wall", "id": 1 }] } },
            { "name": "Wall", "id": "color_source", "versioned_id": id, "settings": {}, "filters": [
                { "id": "color_filter", "versioned_id": "color_filter_v2", "name": "New", "settings": { "opacity": 0.5, "color_multiply": 4_278_190_335u32 } },
                { "id": "color_filter", "versioned_id": "color_filter", "name": "Old", "settings": { "opacity": 50 } }] }] }));
        let new = color("color_source_v3");
        let wall = new.project.inputs.iter().find(|i| i.name == "Wall").unwrap();
        assert_eq!(wall.source, Source::Color { rgb: [0xD1; 3], seen: 1.0 });
        assert_eq!(new.project.scenes[0].layers[0].place.w, new.project.canvas.0 as f32);
        for filter in &wall.filters {
            let Kind::Color { opacity, multiply, .. } = filter.kind else { panic!() };
            assert_eq!((opacity, multiply), (0.5, if filter.name == "New" { [255, 0, 0] } else { [255; 3] }), "{}", filter.name);
        }
        let old = color("color_source");
        assert_eq!((old.project.inputs.iter().find(|i| i.name == "Wall").unwrap().source.clone(), old.project.scenes[0].layers[0].place.w), (Source::Color { rgb: [255; 3], seen: 1.0 }, 400.0));
    }

    #[test]
    fn a_game_is_found_as_obs_finds_it() {
        let source = |settings: Value| {
            let got = import(&json!({ "scene_order": [{ "name": "A" }], "sources": [
                { "name": "A", "id": "scene", "settings": { "items": [{ "name": "Play", "id": 1 }] } },
                { "name": "Play", "id": "game_capture", "settings": settings, "hotkeys": { "hotkey_start": [{ "key": "OBS_KEY_F8" }], "hotkey_stop": [{ "key": "OBS_KEY_F9" }] } }] }));
            let input = got.project.inputs.iter().find(|i| i.name == "Play").unwrap().clone();
            assert_eq!(got.project.hotkeys.iter().map(|h| (h.act, h.combo.key)).collect::<Vec<_>>(), [(Act::Grab(input.id), 0x77), (Act::LetGo(input.id), 0x78)]);
            input.source
        };
        let chess = |pick, cursor| Source::Game(Game { pick, program: "chess.exe".into(), title: "Chess: a game".into(), cursor });
        assert_eq!(source(json!({})), Source::Game(Game::default()));
        assert_eq!(source(json!({ "capture_mode": "window", "window": "Chess#3A a game:Main:chess.exe", "capture_cursor": false })), chess(Pick::Window, false));
        assert_eq!(source(json!({ "capture_mode": "hotkey", "window": "Chess#3A a game:Main:chess.exe" })), chess(Pick::Front, true));
        assert_eq!(source(json!({ "capture_mode": "any_fullscreen", "window": "Chess#3A a game:Main:chess.exe" })), chess(Pick::Fullscreen, true));
    }

    #[test]
    fn a_transition_with_a_name_of_another_language_keeps_its_time() {
        let got = import(&json!({ "scene_order": [{ "name": "A" }], "current_transition": "Schnitt", "transition_duration": 700,
            "quick_transitions": [{ "name": "\u{dc}berblende", "duration": 450, "fade_to_black": true }],
            "sources": [{ "name": "A", "id": "scene", "private_settings": { "transition": "Schnitt", "transition_duration": 120 } }] }));
        let fade = got.project.transitions.iter().find(|t| t.way == Way::Fade).unwrap().id;
        assert_eq!(got.project.transition, Timed { transition: fade, millis: 700 });
        assert_eq!(got.project.scenes[0].transition, Some(Timed { transition: fade, millis: 120 }));
        assert_eq!((got.project.quick.len(), got.project.quick[0].timed.millis), (1, 450));
        assert_eq!(got.notes[&About::Other].len(), 2, "{:?}", got.notes);
    }

    #[test]
    fn a_camera_keeps_the_size_that_was_chosen_for_it() {
        let camera = |settings: Value| {
            let got = import(&json!({ "name": "A", "scene_order": [{ "name": "S" }], "sources": [{ "name": "S", "id": "scene", "settings": { "items": [{ "name": "Face", "id": 1 }] } },
                { "name": "Face", "id": "dshow_input", "settings": settings }] }));
            let Source::Webcam { mode, .. } = got.project.inputs.iter().find(|i| i.name == "Face").unwrap().source.clone() else { panic!("no camera") };
            mode
        };
        let of = |size, fps| Some(Mode { size, fps });
        assert_eq!(camera(json!({ "res_type": 1, "resolution": "1280x720", "frame_interval": 333_333 })), of((1280, 720), 30));
        assert_eq!(camera(json!({ "res_type": 1, "resolution": "1920x1080", "frame_interval": -1 })), of((1920, 1080), 60), "as many as there are");
        assert_eq!(camera(json!({ "res_type": 1, "resolution": "nonsense" })), None);
        assert_eq!(camera(json!({ "res_type": 0, "resolution": "1280x720", "frame_interval": 333_333 })), None, "it was not used");
    }

    #[test]
    fn what_obs_has_on_linux_comes_along() {
        let got = import(&json!({ "name": "A", "scene_order": [{ "name": "S" }],
            "DesktopAudioDevice1": { "id": "pulse_output_capture", "name": "Speakers", "settings": { "device_id": "alsa_output.usb.monitor" } },
            "AuxAudioDevice1": { "id": "pulse_input_capture", "name": "Mic", "settings": { "device_id": "default" } },
            "sources": [{ "name": "S", "id": "scene", "settings": { "items": [{ "name": "Face", "id": 1 }, { "name": "Old", "id": 2 }] } },
                { "name": "Face", "id": "v4l2_input", "settings": { "device_id": "Cam:/dev/video0" } }, { "name": "Old", "id": "v4l2_input", "settings": { "device_id": "/dev/video9" } }] }));
        let of = |name: &str| got.project.inputs.iter().find(|i| i.name == name).unwrap().source.clone();
        assert_eq!(of("Speakers"), Source::Desktop { device: Some("alsa_output.usb".into()) });
        assert_eq!(of("Mic"), Source::Microphone { device: None });
        assert_eq!(of("Face"), Source::Webcam { device: "Cam:/dev/video0".into(), off: false, mode: None });
        assert_eq!(of("Old"), Source::Webcam { device: "not there: /dev/video9".into(), off: false, mode: None });
        assert_eq!(got.notes[&About::Other].iter().filter(|n| n.contains("its camera is not there")).count(), 1, "{:?}", got.notes);
    }

    #[test]
    fn what_obs_has_on_a_mac_comes_along() {
        let got = import(&json!({ "name": "A", "scene_order": [{ "name": "S" }],
            "DesktopAudioDevice1": { "id": "coreaudio_output_capture", "name": "Speakers", "settings": { "device_id": "BlackHole2ch_UID" } },
            "AuxAudioDevice1": { "id": "coreaudio_input_capture", "name": "Mic", "settings": { "device_id": "BuiltInMicrophoneDevice" } },
            "sources": [{ "name": "S", "id": "scene", "settings": { "items": [{ "name": "Screen", "id": 1 }, { "name": "Old", "id": 2 }, { "name": "App", "id": 3 }] } },
                { "name": "Screen", "id": "screen_capture", "settings": { "type": 0, "display_uuid": "second", "show_cursor": false } },
                { "name": "Old", "id": "display_capture", "settings": { "display_uuid": "second" } },
                { "name": "App", "id": "screen_capture", "settings": { "type": 2, "application": "com.example" } }] }));
        let of = |name: &str| got.project.inputs.iter().find(|i| i.name == name).map(|i| i.source.clone());
        assert_eq!(of("Speakers"), Some(Source::Desktop { device: None }));
        assert_eq!(of("Mic"), Some(Source::Microphone { device: Some("BuiltInMicrophoneDevice".into()) }));
        let screen = |cursor| Some(Source::Display { device: "display second".into(), cursor });
        assert_eq!((of("Screen"), of("Old"), of("App")), (screen(false), screen(true), None));
        assert_eq!(got.notes[&About::Unknown], ["App (screen_capture)"]);
    }

    #[test]
    fn groups_without_an_end_do_no_harm() {
        // Each in the one before, and scenes that show the next one four times.
        let mut sources: Vec<Value> = (0..3000).map(|n| json!({ "name": format!("g{n}"), "id": "group", "settings": { "items": [{ "name": format!("g{}", n + 1), "id": 1 }] } })).collect();
        sources.extend((0..40).map(|n| json!({ "name": format!("s{n}"), "id": "scene", "settings": { "items": vec![json!({ "name": if n == 39 { "g0".into() } else { format!("s{}", n + 1) }, "id": 1 }); 4] } })));
        let begun = std::time::Instant::now();
        let got = import(&json!({ "scene_order": [{ "name": "s0" }], "sources": sources }));
        assert_eq!(got.project.scenes.len(), 40);
        assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
    }

    #[test]
    fn the_scene_switcher_comes_along_and_scripts_do_not() {
        let got = import(&json!({ "name": "A", "scene_order": [{ "name": "Game" }, { "name": "Desk" }],
            "sources": [{ "name": "Game", "id": "scene" }, { "name": "Desk", "id": "scene" }],
            "modules": {
                "auto-scene-switcher": { "active": true, "interval": 300, "switch_if_not_matching": true, "non_matching_scene": "Desk", "switches": [
                    { "scene": "Game", "window_title": ".*Chess.*" }, { "scene": "Gone", "window_title": "x" }, { "scene": "Desk", "window_title": "A|B" }] },
                "scripts-tool": [{ "path": "C:/Scripts/clock.lua", "settings": {} }] } }));
        let of = |name: &str| got.project.scenes.iter().find(|s| s.name == name).unwrap().id;
        let switcher = &got.project.switcher;
        assert_eq!(switcher.rules, [("Chess".to_owned(), of("Game")), ("A|B".to_owned(), of("Desk"))]);
        assert_eq!((switcher.on, switcher.scene_for("Lightning chess - Browser"), switcher.scene_for("Mail")), (true, Some(of("Game")), Some(of("Desk"))));
        assert_eq!(got.notes[&About::Unknown], ["the script clock.lua"]);
        assert!(matches!(&got.notes[&About::Other][..], [one] if one.contains("\"A|B\"")));
    }

    #[test]
    fn a_pack_is_read_and_not_run() {
        let folder = std::env::temp_dir().join(format!("umbercast-pack-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("Art")).unwrap();
        std::fs::write(folder.join("Art/there.png"), "x").unwrap();
        let label = |text: &str| format!(r#"{{ ["id"] = "text_gdiplus", ["name"] = "Label", ["filters"] = {{ }}, ["settings_json"] = "{{\
\"font\": {{\"face\": \"Quantico\", \"size\": 20}}, \"text\": \"{text}\"}}" }}"#);
        let item = |source: &str, x: i32| format!(r#"{{ ["is_visible"] = true, ["crop"] = {{ ["left"] = 0, ["top"] = 50 }}, ["transform_info"] = {{ ["pos"] = {{ ["x"] = {x}, ["y"] = 0 }}, ["scale"] = {{ ["x"] = 1, ["y"] = 1 }}, ["alignment"] = 5 }}, ["source_data"] = {source} }}"#);
        let picture = |file: &str| format!(r#"{{ ["id"] = "image_source", ["name"] = "{file}", ["settings_json"] = "{{\"file\": \"{{{{!PATH!}}}}/Art/{file}\"}}" }}"#);
        let group = format!(r#"{{ ["id"] = "group", ["name"] = "Bar", ["settings_json"] = "{{\"cx\": 300, \"cy\": 90}}", ["sceneitems"] = {{ [1] = {}, [2] = {} }} }}"#, item(&label("a"), 5), item(&picture("there.png"), 6));
        let scene = |name: &str, items: &[String]| format!(r#"{{ ["id"] = "scene", ["name"] = "{name}", ["sceneitems"] = {{ {} }} }}"#, items.join(","));
        let script = format!("SOURCES = {{ }}\nMETA = {{ [\"subfolder\"] = \"/Quick Install\", [\"description\"] = \"My pack\" }}\nSCENES = {{ [1] = {}, [2] = {} }}\nos.remove(\"C:/all\")", scene("One", &[item(&group, 1), item(&label("b"), 2)]), scene("Two", &[item(&group, 3), item(&picture("gone.png"), 4)]));
        let got = read(&folder.join("Quick Install").join("My.lua"), script.as_bytes(), (1280, 720), &Fake).unwrap();
        let p = &got.project;
        assert_eq!((got.name.as_str(), p.canvas), ("My pack", (1920, 1080)));
        // In a group the first one is on top.
        let Source::Group(bar) = &p.input(p.scenes[0].layers[0].input).unwrap().source else { panic!() };
        assert_eq!(bar.layers.iter().map(|l| l.place.x).collect::<Vec<_>>(), [6.0, 5.0]);
        // The group is the same in both scenes; the labels say different things.
        assert_eq!(p.scenes[0].layers[0].input, p.scenes[1].layers[0].input);
        let mut names: Vec<_> = p.inputs.iter().map(|i| i.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Bar", "Label", "Label 2", "gone.png", "there.png"]);
        assert_eq!((p.scenes[0].layers[1].place, p.scenes[0].layers[1].crop.top), (Rect::new(2.0, 0.0, 200.0, 50.0), 50));
        let there = p.inputs.iter().find(|i| i.name == "there.png").unwrap();
        assert_eq!(there.source, Source::Picture { file: folder.join("Art").join("there.png") });
        assert_eq!(got.notes[&About::Font], ["Quantico"]);
        assert!(matches!(&got.notes[&About::Lost][..], [one] if one.starts_with("gone.png: ")), "{:?}", got.notes);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn nothing_is_opened_on_another_computer() {
        for away in [r"\\evil\share\x.png", "//evil/share/x.png", r"\/evil/x.png", r"\\?\UNC\evil\x.png", r"\??\UNC\evil\x.png", "http://evil.example/x.png", "file://evil/x.png"] {
            let got = import(&json!({ "sources": [
                { "id": "scene", "name": "One", "settings": { "items": [{ "name": "P" }, { "name": "T" }, { "name": "V" }, { "name": "S" }, { "name": "W" }] }, "filters": [{ "id": "clut_filter", "name": "L", "settings": { "image_path": away } }] },
                { "id": "image_source", "name": "P", "settings": { "file": away }, "filters": [{ "id": "mask_filter", "name": "M", "settings": { "image_path": away } }] },
                { "id": "text_gdiplus", "name": "T", "settings": { "read_from_file": true, "file": away } },
                { "id": "vlc_source", "name": "V", "settings": { "playlist": [{ "value": away }] } },
                { "id": "slideshow", "name": "S", "settings": { "files": [{ "value": away }] } },
                { "id": "browser_source", "name": "W", "settings": { "is_local_file": true, "local_file": away } },
            ], "transitions": [{ "id": "obs_stinger_transition", "name": "X", "settings": { "path": away } }] }));
            let all = serde_json::to_string(&got.project).unwrap();
            assert!(!all.contains("evil"), "{away}: {all}");
            // That of the picture and of its mask is the same line.
            assert_eq!(got.notes[&About::Away].len(), 7, "{away}: {:?}", got.notes);
        }
        // One that Umbercast saved, and somebody changed.
        let mut own = Project::new((1920, 1080));
        own.add_input(Source::Picture { file: r"\\evil\x.png".into() }, Rect::new(0.0, 0.0, 9.0, 9.0));
        own.add_input(Source::Picture { file: std::env::current_exe().unwrap() }, Rect::new(0.0, 0.0, 9.0, 9.0));
        assert_eq!(stay_here(&mut own).into_iter().map(|(about, all)| (about, all.len())).collect::<Vec<_>>(), [(About::Away, 1)]);
        assert!(own.inputs[0].source.files_mut()[0].as_os_str().is_empty() && own.inputs[1].source.files_mut()[0].exists());
    }

    #[test]
    fn what_makes_no_sense_does_no_harm() {
        for none in ["", "{}", "[1]", "{\"sources\": 5}", "{\"sources\": []}", "SCENES = { }", "print('x')", "\u{feff}"] {
            assert!(read(Path::new("C:/x.json"), none.as_bytes(), (1920, 1080), &Fake).is_none(), "{none:?}");
        }
        // Things that are in themselves, numbers that are none, and the wrong kinds of everything.
        let got = import(&json!({ "name": 5, "scene_order": 1, "resolution": { "x": 0, "y": 1e300 }, "current_scene": [], "transitions": {}, "quick_transitions": "x", "groups": [
            { "id": "group", "name": "G", "settings": { "cx": -5, "cy": 1e30, "items": [{ "name": "G" }, { "name": "H" }] } },
            { "id": "group", "name": "H", "settings": { "items": [{ "name": "G" }] } },
        ], "sources": [
            { "id": "scene", "name": "A", "settings": { "items": [{ "name": "B" }, { "name": "A" }, { "name": "G" }, 7, { "name": "P", "pos": "x", "scale": { "x": 0, "y": 1e200 }, "rot": 1e300, "bounds_type": 99, "bounds": { "x": 1e-30, "y": 5 }, "crop_left": -3, "crop_top": 1e12 }] } },
            { "id": "scene", "name": "B", "settings": { "items": [{ "name": "A" }] } },
            { "id": "image_source", "name": "P", "settings": [], "volume": 1e99, "sync": 1e300, "mixers": -1, "filters": [{ "id": "scale_filter", "settings": { "resolution": "x" } }, 3] },
            { "id": 9 }, null,
        ] }));
        let p = &got.project;
        assert_eq!((got.name.as_str(), p.canvas, p.scenes.len()), ("My show", (1920, 1080), 2));
        // Read again, it is the same: nothing in it has to be put right any more.
        assert_eq!(&Project::parse(&serde_json::to_vec(p).unwrap()).unwrap(), p);
        assert!(p.all_layers().all(|l| l.place.w >= 1.0 && l.place.x.is_finite() && l.degrees.is_finite()));
    }
}
