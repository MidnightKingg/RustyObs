//! What is shown and heard: the inputs, the scenes, and the layers that put one in the other.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filter::{Filter, Kind};
use crate::TRACKS;
use crate::geometry::{Rect, Turned};
use crate::group::Group;
use crate::keys::Hotkey;
pub use crate::source::{Align, Media, Mode, Page, Slides, Text};
use crate::transition::{LONGEST, Quick, SHORTEST, Timed, Transition, Way};

pub type Id = u32;
pub type Size = (u32, u32);

/// The loudest an input can be made: 0 dB is 1.
pub const LOUDEST: f32 = 4.0;
/// The most a sound can be put earlier and later, in milliseconds.
pub const EARLIEST: i32 = -950;
pub const LATEST: i32 = 20_000;
/// The longest a sound goes on after its key was let go.
pub const LINGER: u32 = 5000;
/// A bit for each track of sound.
pub const ALL_TRACKS: u8 = (1 << TRACKS) - 1;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    /// `device` is Windows' name for it, `\\.\DISPLAY1`.
    Display { device: String, cursor: bool },
    /// Found again by its program and title, or by the program alone.
    Window { program: String, title: String, cursor: bool },
    Game(Game),
    Webcam {
        device: String,
        /// Its light is off, and there is nothing to see.
        #[serde(default)]
        off: bool,
        /// Nothing for the best it has.
        #[serde(default)]
        mode: Option<Mode>,
    },
    Picture { file: PathBuf },
    Text(Text),
    /// `seen` is how much of it, from 0 to 1.
    Color {
        rgb: [u8; 3],
        #[serde(default = "one")]
        seen: f32,
    },
    Media(Media),
    Slides(Slides),
    Browser(Page),
    /// Another scene, as large as the canvas.
    Scene { scene: Id },
    Group(Group),
    /// What the computer plays, on the default device or on this one.
    Desktop { device: Option<String> },
    Microphone { device: Option<String> },
    /// What one program plays. Found again like a window.
    Program { program: String, title: String },
}

impl Source {
    /// Whether there is nothing to see of it.
    pub fn is_sound(&self) -> bool {
        matches!(self, Self::Desktop { .. } | Self::Microphone { .. } | Self::Program { .. })
    }

    /// Whether it is mixed.
    pub fn is_heard(&self) -> bool {
        self.is_sound() || matches!(self, Self::Media(_))
    }

    /// Whether it is played from files.
    pub fn is_played(&self) -> bool {
        matches!(self, Self::Media(_) | Self::Slides(_))
    }

    /// Whether it is made of layers of its own.
    pub fn has_layers(&self) -> bool {
        matches!(self, Self::Scene { .. } | Self::Group(_))
    }

    /// The files it is made of.
    pub fn files_mut(&mut self) -> Vec<&mut PathBuf> {
        match self {
            Self::Picture { file } => vec![file],
            Self::Text(text) => text.file.iter_mut().collect(),
            Self::Browser(page) => page.file.iter_mut().collect(),
            Self::Media(Media { files, .. }) | Self::Slides(Slides { files, .. }) => files.iter_mut().collect(),
            _ => Vec::new(),
        }
    }

    /// Forgets files without a name.
    pub(crate) fn drop_empty(&mut self) {
        match self {
            Self::Text(Text { file, .. }) => _ = file.take_if(|f| f.as_os_str().is_empty()),
            Self::Media(Media { files, .. }) | Self::Slides(Slides { files, .. }) => files.retain(|f| !f.as_os_str().is_empty()),
            _ => {}
        }
    }

    /// What one is called until it is given a name.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Display { .. } => "Display Capture",
            Self::Window { .. } => "Window Capture",
            Self::Game(_) => "Game Capture",
            Self::Webcam { .. } => "Video Capture Device",
            Self::Picture { .. } => "Image",
            Self::Text(_) => "Text",
            Self::Color { .. } => "Color Source",
            Self::Media(_) => "Media Source",
            Self::Slides(_) => "Image Slide Show",
            Self::Browser(_) => "Browser",
            Self::Scene { .. } => "Scene",
            Self::Group(_) => "Group",
            Self::Desktop { .. } => "Audio Output Capture",
            Self::Microphone { .. } => "Audio Input Capture",
            Self::Program { .. } => "Application Audio Capture",
        }
    }
}

/// Which game is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    /// The one that fills a display.
    #[default]
    Fullscreen,
    /// Found again by its program and title, or by the program alone.
    Window,
    /// The window in front at the moment that a hotkey is pressed.
    Front,
}

impl Pick {
    pub const ALL: [Self; 3] = [Self::Fullscreen, Self::Window, Self::Front];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fullscreen => "Capture any fullscreen application",
            Self::Window => "Capture specific window",
            Self::Front => "Capture foreground window with hotkey",
        }
    }
}

/// A game. Nothing is put into it: its picture comes from Windows, like that of any window.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub pick: Pick,
    pub program: String,
    pub title: String,
    pub cursor: bool,
}

impl Default for Game {
    fn default() -> Self {
        Self { pick: Pick::default(), program: String::new(), title: String::new(), cursor: true }
    }
}

/// Whether the user hears a sound on the monitoring device, and whether others do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Monitor {
    #[default]
    Off,
    /// Only the user.
    Only,
    Both,
}

/// Something a sound does while a key is held.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Push {
    pub on: bool,
    /// How many milliseconds it goes on after the key is let go.
    pub delay: u32,
}

/// Where a sound goes, and when.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    /// The tracks it is in, a bit for each.
    pub tracks: u8,
    /// How many milliseconds it is put later.
    pub offset: i32,
    /// From 0, only on the left, to 1, only on the right.
    pub balance: f32,
    pub mono: bool,
    pub monitor: Monitor,
    pub talk: Push,
    pub hush: Push,
}

impl Default for Audio {
    fn default() -> Self {
        Self { tracks: ALL_TRACKS, offset: 0, balance: 0.5, mono: false, monitor: Monitor::Off, talk: Push::default(), hush: Push::default() }
    }
}

impl Audio {
    fn mend(&mut self) {
        self.tracks &= ALL_TRACKS;
        self.offset = self.offset.clamp(EARLIEST, LATEST);
        self.balance = if self.balance.is_finite() { self.balance.clamp(0.0, 1.0) } else { 0.5 };
        for push in [&mut self.talk, &mut self.hush] {
            push.delay = push.delay.min(LINGER);
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Input {
    pub id: Id,
    pub name: String,
    pub source: Source,
    /// How loud, 1 for as it comes.
    #[serde(default = "one")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    /// A sound that is heard in every scene, and is in none.
    #[serde(default)]
    pub global: bool,
    #[serde(default)]
    pub audio: Audio,
    /// In the order they are done.
    #[serde(default)]
    pub filters: Vec<Filter>,
}

fn one() -> f32 {
    1.0
}

/// Pixels of the input's picture that are left out on each side.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Crop {
    /// What is left of a picture, as parts of it from 0 to 1. A crop larger than the picture leaves a pixel.
    pub fn window(&self, size: Size) -> Rect {
        let side = |from: u32, to: u32, long: u32| {
            let long = long.max(1);
            let from = from.min(long - 1);
            (from as f32 / long as f32, (long - from - to.min(long - from - 1)) as f32 / long as f32)
        };
        let ((x, w), (y, h)) = (side(self.left, self.right, size.0), side(self.top, self.bottom, size.1));
        Rect { x, y, w, h }
    }
}

/// An input in a scene.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layer {
    pub id: Id,
    pub input: Id,
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    /// The room it has on the canvas.
    pub place: Rect,
    #[serde(default)]
    pub degrees: f32,
    /// Its picture fills the room instead of keeping its shape.
    #[serde(default)]
    pub stretch: bool,
    #[serde(default)]
    pub crop: Crop,
    #[serde(default = "one")]
    pub opacity: f32,
    /// Its picture is mirrored, across and down.
    #[serde(default)]
    pub flip: (bool, bool),
}

impl Layer {
    pub(crate) fn new(id: Id, input: Id, place: Rect) -> Self {
        Self { id, input, visible: true, locked: false, place, degrees: 0.0, stretch: false, crop: Crop::default(), opacity: 1.0, flip: (false, false) }
    }

    /// Takes over how `other` is placed, but not what it shows.
    pub fn place_as(&mut self, other: &Self) {
        *self = Self { id: self.id, input: self.input, visible: self.visible, locked: self.locked, ..other.clone() };
    }

    /// The part of its picture that is seen, from 0 to 1; mirrored, it is drawn backwards.
    pub fn window(&self, picture: Size) -> Rect {
        let mut part = self.crop.window(picture);
        if self.flip.0 {
            (part.x, part.w) = (part.x + part.w, -part.w);
        }
        if self.flip.1 {
            (part.y, part.h) = (part.y + part.h, -part.h);
        }
        part
    }

    /// Its place when what it shows is `now` large and was `before`: as much larger, and the side that a text
    /// is on stays.
    pub fn grown(&self, before: Size, now: Size, to: (Align, Align)) -> Self {
        if before == now {
            return self.clone();
        }
        let was = self.drawn(Some(before));
        let (old, new) = (self.crop.window(before), self.crop.window(now));
        let across = new.w * now.0 as f32 / (old.w * before.0 as f32);
        let down = new.h * now.1 as f32 / (old.h * before.1 as f32);
        let middle = |align: Align, times: f32| match align {
            Align::Start => times / 2.0,
            Align::Middle => 0.5,
            Align::End => 1.0 - times / 2.0,
        };
        let centre = was.at(middle(to.0, across), middle(to.1, down));
        Self { place: Rect::around(centre, (was.rect.w * across).max(1.0), (was.rect.h * down).max(1.0)), ..self.clone() }
    }

    /// Where its picture is drawn if that is `picture` large; unknown, the whole room.
    pub fn drawn(&self, picture: Option<Size>) -> Turned {
        let rect = match picture {
            Some(size) if !self.stretch => {
                let left = self.crop.window(size);
                self.place.fitting(left.w * size.0 as f32, left.h * size.1 as f32)
            }
            _ => self.place,
        };
        Turned { rect, degrees: self.degrees }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Scene {
    pub id: Id,
    pub name: String,
    /// The lowest first.
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// How to come here, if not as to the others.
    #[serde(default)]
    pub transition: Option<Timed>,
}

impl Scene {
    pub fn new(id: Id, name: String) -> Self {
        Self { id, name, layers: Vec::new(), filters: Vec::new(), transition: None }
    }
}

/// Goes to a scene when a window is in front.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Switcher {
    pub on: bool,
    /// Words that are in the title of the window, and its scene.
    pub rules: Vec<(String, Id)>,
    /// For all other windows. Without one the scene stays.
    pub otherwise: Option<Id>,
}

impl Switcher {
    pub fn scene_for(&self, title: &str) -> Option<Id> {
        let title = title.to_lowercase();
        let fits = |words: &str| !words.trim().is_empty() && title.contains(&words.trim().to_lowercase());
        self.rules.iter().find(|(words, _)| fits(words)).map(|(_, scene)| *scene).or(self.otherwise)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub canvas: Size,
    pub inputs: Vec<Input>,
    pub scenes: Vec<Scene>,
    /// The scene that is on; in Studio Mode, the one in the preview.
    pub current: Id,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// The one that is chosen.
    #[serde(default)]
    pub transition: Timed,
    /// The buttons of the Studio Mode.
    #[serde(default)]
    pub quick: Vec<Quick>,
    #[serde(default)]
    pub switcher: Switcher,
    /// Those for something in here. They stay when it is removed: that can be undone.
    #[serde(default)]
    pub hotkeys: Vec<Hotkey>,
    /// The highest number given: none is used again, a step to undo may still have it.
    #[serde(default)]
    last: Id,
}

impl Project {
    /// All files that it is made of, each with the name of what needs it.
    pub fn files_mut(&mut self) -> Vec<(&str, &mut PathBuf)> {
        fn of(filters: &mut [Filter]) -> impl Iterator<Item = &mut PathBuf> {
            filters.iter_mut().filter_map(|f| f.kind.file_mut())
        }
        let mut all = Vec::new();
        for Input { name, source, filters, .. } in &mut self.inputs {
            all.extend(source.files_mut().into_iter().chain(of(filters)).map(|file| (name.as_str(), file)));
        }
        for Scene { name, filters, .. } in &mut self.scenes {
            all.extend(of(filters).map(|file| (name.as_str(), file)));
        }
        for Transition { name, way, .. } in &mut self.transitions {
            if let Way::Stinger { file, .. } = way {
                all.push((name, file));
            }
        }
        all
    }

    pub fn new(canvas: Size) -> Self {
        let mut new = Self { canvas, inputs: Vec::new(), scenes: vec![Scene::new(1, "Scene".into())], current: 1, transitions: Vec::new(), transition: Timed::default(), quick: Vec::new(), switcher: Switcher::default(), hotkeys: Vec::new(), last: 1 };
        new.usual_transitions();
        new
    }

    /// Cut and Fade are always there. Of a project without any transitions, also the usual buttons are missing.
    fn usual_transitions(&mut self) {
        let none = self.transitions.is_empty();
        for (at, way) in [Way::Cut, Way::Fade].into_iter().enumerate() {
            if !self.transitions.iter().any(|t| t.way == way) {
                let id = self.next();
                self.transitions.insert(at, Transition { id, name: way.label().into(), way });
            }
        }
        let id_of = |all: &[Transition], way: &Way| all.iter().find(|t| t.way == *way).map_or(0, |t| t.id);
        let (cut, fade) = (id_of(&self.transitions, &Way::Cut), id_of(&self.transitions, &Way::Fade));
        if none {
            for (transition, black) in [(cut, false), (fade, false), (fade, true)] {
                self.add_quick(Timed { transition, millis: 300 }, black);
            }
        }
        if !self.transitions.iter().any(|t| t.id == self.transition.transition) {
            self.transition = Timed { transition: fade, millis: 300 };
        }
    }

    pub fn add_quick(&mut self, timed: Timed, black: bool) -> Id {
        let id = self.next();
        self.quick.push(Quick { id, timed, black });
        id
    }

    /// Adds a transition and chooses it.
    pub fn add_transition(&mut self, way: Way) -> Id {
        let (id, name) = (self.next(), free_name(way.label(), |n| self.transitions.iter().any(|t| t.name == n)));
        self.transitions.push(Transition { id, name, way });
        self.transition.transition = id;
        id
    }

    /// Takes one away, and everything that uses it goes back to the fade. Cut and Fade stay.
    pub fn remove_transition(&mut self, id: Id) {
        self.transitions.retain(|t| t.id != id || matches!(t.way, Way::Cut | Way::Fade));
        self.quick.retain(|q| self.transitions.iter().any(|t| t.id == q.timed.transition));
        for scene in &mut self.scenes {
            scene.transition.take_if(|t| !self.transitions.iter().any(|o| o.id == t.transition));
        }
        self.usual_transitions();
    }

    pub fn rename_transition(&mut self, id: Id, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        let name = free_name(name.trim(), |n| self.transitions.iter().any(|t| t.id != id && t.name == n));
        self.transitions.iter_mut().filter(|t| t.id == id).for_each(|t| t.name.clone_from(&name));
    }

    pub fn way(&self, id: Id) -> Option<&Way> {
        self.transitions.iter().find(|t| t.id == id).map(|t| &t.way)
    }

    /// How to come to this scene.
    pub fn way_to(&self, scene: Id) -> (Way, u32) {
        let own = self.scenes.iter().find(|s| s.id == scene).and_then(|s| s.transition);
        let known = |t: Timed| Some((self.way(t.transition)?.clone(), t.millis));
        own.and_then(known).or_else(|| known(self.transition)).unwrap_or((Way::Cut, 0))
    }

    /// The filters of an input or a scene.
    pub fn filters(&self, of: Id) -> &[Filter] {
        let scene = || self.scenes.iter().find(|s| s.id == of).map(|s| &s.filters);
        self.input(of).map(|i| &i.filters).or_else(scene).map_or(&[], Vec::as_slice)
    }

    pub fn filters_mut(&mut self, of: Id) -> Option<&mut Vec<Filter>> {
        let input = self.inputs.iter_mut().find(|i| i.id == of).map(|i| &mut i.filters);
        input.or_else(|| self.scenes.iter_mut().find(|s| s.id == of).map(|s| &mut s.filters))
    }

    pub fn add_filter(&mut self, of: Id, name: &str, kind: Kind) -> Option<Id> {
        let id = self.next();
        let filters = self.filters_mut(of)?;
        let name = free_name(if name.trim().is_empty() { kind.label() } else { name.trim() }, |n| filters.iter().any(|f| f.name == n));
        filters.push(Filter { id, name, on: true, kind });
        Some(id)
    }

    pub fn rename_filter(&mut self, of: Id, id: Id, name: &str) {
        let Some(filters) = self.filters_mut(of).filter(|_| !name.trim().is_empty()) else { return };
        let name = free_name(name.trim(), |n| filters.iter().any(|f| f.id != id && f.name == n));
        filters.iter_mut().filter(|f| f.id == id).for_each(|f| f.name.clone_from(&name));
    }

    /// Gives an input or a scene others like these. What it cannot have is left out.
    pub fn paste_filters(&mut self, of: Id, filters: &[Filter]) {
        let (seen, heard) = self.input(of).map_or((true, false), |i| (!i.source.is_sound(), i.source.is_heard()));
        for filter in filters.iter().filter(|f| if f.kind.is_sound() { heard } else { seen }) {
            if let Some(id) = self.add_filter(of, &filter.name, filter.kind.clone()) {
                self.filters_mut(of).into_iter().flatten().filter(|f| f.id == id).for_each(|f| f.on = filter.on);
            }
        }
    }

    pub(crate) fn next(&mut self) -> Id {
        self.last += 1;
        self.last
    }

    pub fn whole(&self) -> Rect {
        Rect::new(0.0, 0.0, self.canvas.0 as f32, self.canvas.1 as f32)
    }

    fn number_of(&self, scene: Id) -> Option<usize> {
        self.scenes.iter().position(|s| s.id == scene)
    }

    /// The scene that is on.
    pub fn scene(&self) -> &Scene {
        &self.scenes[self.number_of(self.current).unwrap_or(0)]
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        let on = self.number_of(self.current).unwrap_or(0);
        &mut self.scenes[on]
    }

    pub fn input(&self, id: Id) -> Option<&Input> {
        self.inputs.iter().find(|i| i.id == id)
    }

    pub fn input_mut(&mut self, id: Id) -> Option<&mut Input> {
        self.inputs.iter_mut().find(|i| i.id == id)
    }

    /// A layer of the current scene, or of a group in it.
    pub fn layer(&self, id: Id) -> Option<&Layer> {
        self.beside(id).iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: Id) -> Option<&mut Layer> {
        self.beside_mut(id).iter_mut().find(|l| l.id == id)
    }

    pub fn sounds(&self) -> impl Iterator<Item = &Input> {
        self.inputs.iter().filter(|i| i.source.is_heard())
    }

    pub(crate) fn new_input(&mut self, name: &str, source: Source) -> Id {
        let (id, name) = (self.next(), free_name(name, |n| self.inputs.iter().any(|i| i.name == n)));
        self.inputs.push(Input { id, name, source, volume: 1.0, muted: false, global: false, audio: Audio::default(), filters: Vec::new() });
        id
    }

    /// Adds an input, on top of the current scene and in `place`. Returns its layer.
    pub fn add_input(&mut self, source: Source, place: Rect) -> Id {
        let id = self.new_input(source.label(), source);
        self.show_input(id, place)
    }

    /// Adds a sound that is heard in every scene.
    pub fn add_global(&mut self, name: &str, source: Source) -> Id {
        let id = self.new_input(name, source);
        self.input_mut(id).expect("just added").global = true;
        id
    }

    /// Puts an input there already is on top of the current scene.
    pub fn show_input(&mut self, input: Id, place: Rect) -> Id {
        let id = self.next();
        self.scene_mut().layers.push(Layer::new(id, input, place));
        id
    }

    /// Puts what was copied on top of the current scene: the same input, or with `anew` another one like it.
    /// If it is gone meanwhile, it is added again. Not if the scene would be in itself then.
    pub fn paste(&mut self, layer: &Layer, input: &Input, anew: bool) -> Option<Id> {
        if !self.can_show(&input.source) {
            return None;
        }
        let shown = match self.input(input.id) {
            Some(same) if !anew && same.source.label() == input.source.label() => input.id,
            _ => {
                let id = self.new_input(&input.name, input.source.clone());
                let new = self.input_mut(id).expect("just added");
                *new = Input { id, name: std::mem::take(&mut new.name), global: false, filters: Vec::new(), ..input.clone() };
                self.number_members(id);
                for filter in &input.filters {
                    self.paste_filters(id, std::slice::from_ref(filter));
                }
                id
            }
        };
        let id = self.show_input(shown, layer.place);
        let new = self.layer_mut(id).expect("just added");
        *new = Layer { id, input: shown, ..layer.clone() };
        Some(id)
    }

    /// Texts whose files say something else now keep the size of their letters.
    pub fn follow_texts(&mut self, size_of: impl Fn(Id) -> Option<Size>) {
        let mut grown = Vec::new();
        for input in &mut self.inputs {
            let (Source::Text(text), Some(now)) = (&mut input.source, size_of(input.id)) else { continue };
            if text.file.is_none() || text.sized == Some(now) {
                continue;
            }
            grown.extend(text.sized.replace(now).map(|before| (input.id, before, now, (text.across, text.down))));
        }
        for (input, before, now, to) in grown {
            self.all_layers_mut().filter(|l| l.input == input).for_each(|l| *l = l.grown(before, now, to));
        }
    }

    /// The layers in a copy of a group get numbers of their own, and go if what they show is gone.
    fn number_members(&mut self, input: Id) {
        let Some(mut layers) = self.group_mut(input).map(|g| std::mem::take(&mut g.layers)) else { return };
        layers.retain(|l| self.input(l.input).is_some());
        layers.iter_mut().for_each(|l| l.id = self.next());
        self.group_mut(input).expect("it is one").layers = layers;
    }

    /// Takes a layer out of the current scene, and its input away if no other scene has it.
    pub fn remove_layer(&mut self, id: Id) {
        self.beside_mut(id).retain(|l| l.id != id);
        self.drop_unused();
    }

    pub fn remove_input(&mut self, id: Id) {
        self.inputs.retain(|i| i.id != id);
        self.scenes.iter_mut().for_each(|s| s.layers.retain(|l| l.input != id));
        for input in &mut self.inputs {
            if let Source::Group(group) = &mut input.source {
                group.layers.retain(|l| l.input != id);
            }
        }
        self.drop_unused();
    }

    fn drop_unused(&mut self) {
        // What was only in a group that goes, goes with it.
        loop {
            let used: std::collections::HashSet<Id> = self.all_layers().map(|l| l.input).collect();
            let before = self.inputs.len();
            self.inputs.retain(|i| i.global || used.contains(&i.id));
            if self.inputs.len() == before {
                return;
            }
        }
    }

    /// Moves a layer to `to` among those beside it, counted from the bottom.
    pub fn move_layer(&mut self, id: Id, to: usize) {
        move_to(self.beside_mut(id), |l| l.id == id, to);
    }

    pub fn add_scene(&mut self) -> Id {
        let (id, name) = (self.next(), free_name("Scene", |n| self.scenes.iter().any(|s| s.name == n)));
        self.scenes.push(Scene::new(id, name));
        self.current = id;
        id
    }

    /// Another scene with the same inputs in the same places.
    pub fn duplicate_scene(&mut self, id: Id) {
        let Some(at) = self.number_of(id) else { return };
        let mut copy = self.scenes[at].clone();
        copy.id = self.next();
        copy.name = free_name(&copy.name, |n| self.scenes.iter().any(|s| s.name == n));
        for layer in &mut copy.layers {
            layer.id = self.next();
        }
        for filter in &mut copy.filters {
            filter.id = self.next();
        }
        self.current = copy.id;
        self.scenes.insert(at + 1, copy);
    }

    /// The last scene stays.
    pub fn remove_scene(&mut self, id: Id) {
        let Some(gone) = self.number_of(id) else { return };
        // If it is on, the one below takes over, or the one above.
        let Some(next) = self.scenes.get(gone + 1).or(gone.checked_sub(1).map(|above| &self.scenes[above])) else { return };
        if id == self.current {
            self.current = next.id;
        }
        self.scenes.remove(gone);
        // It is in no other scene any more either.
        let shown: Vec<Id> = self.inputs.iter().filter(|i| i.source == Source::Scene { scene: id }).map(|i| i.id).collect();
        shown.into_iter().for_each(|input| self.remove_input(input));
        self.drop_unused();
    }

    pub fn move_scene(&mut self, id: Id, to: usize) {
        move_to(&mut self.scenes, |s| s.id == id, to);
    }

    /// An empty name changes nothing; one that is taken gets a number.
    pub fn rename_scene(&mut self, id: Id, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        let name = free_name(name.trim(), |n| self.scenes.iter().any(|s| s.id != id && s.name == n));
        self.scenes.iter_mut().filter(|s| s.id == id).for_each(|s| s.name.clone_from(&name));
    }

    pub fn rename_input(&mut self, id: Id, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        let name = free_name(name.trim(), |n| self.inputs.iter().any(|i| i.id != id && i.name == n));
        self.inputs.iter_mut().filter(|i| i.id == id).for_each(|i| i.name.clone_from(&name));
    }

    /// Takes over what is no step that can be undone: which scene is on, which sounds are heard in all of them and how,
    /// how scenes follow each other or a window, and hotkeys. An undo while live changes the picture that was edited, not these.
    pub fn keep_from(&mut self, now: &Self) {
        if self.number_of(now.current).is_some() {
            self.current = now.current;
        }
        // Or a microphone that was taken away would listen again.
        self.inputs.retain(|i| !i.global || now.input(i.id).is_some());
        let new = now.inputs.iter().filter(|i| i.global && self.input(i.id).is_none()).cloned().collect::<Vec<_>>();
        self.inputs.extend(new);
        for input in &mut self.inputs {
            if let Some(same) = now.input(input.id) {
                (input.volume, input.muted) = (same.volume, same.muted);
                input.audio.clone_from(&same.audio);
            }
        }
        self.transitions.clone_from(&now.transitions);
        self.quick.clone_from(&now.quick);
        self.switcher.clone_from(&now.switcher);
        self.hotkeys.clone_from(&now.hotkeys);
        (self.transition, self.last) = (now.transition, now.last);
    }

    /// Gives the canvas another size, with everything where it was.
    pub fn resize(&mut self, canvas: Size) {
        let old = self.whole();
        self.canvas = canvas;
        let new = self.whole();
        // One scale for both ways: nothing gets another shape.
        let scale = (new.w / old.w).min(new.h / old.h);
        let (dx, dy) = ((new.w - old.w * scale) / 2.0, (new.h - old.h * scale) / 2.0);
        // What is in groups goes along with them.
        for place in self.scenes.iter_mut().flat_map(|s| &mut s.layers).map(|l| &mut l.place) {
            *place = Rect::new(place.x * scale + dx, place.y * scale + dy, place.w * scale, place.h * scale);
        }
    }

    /// Reads a project, and makes what was edited by hand right. Nothing if it is none.
    pub fn parse(json: &[u8]) -> Option<Self> {
        let mut project: Self = serde_json::from_slice(json).ok()?;
        let mut seen = std::collections::HashSet::new();
        project.scenes.retain(|s| seen.insert(s.id));
        project.inputs.retain(|i| seen.insert(i.id));
        if project.scenes.is_empty() {
            return None;
        }
        project.canvas = (project.canvas.0.clamp(64, 7680) & !1, project.canvas.1.clamp(64, 4320) & !1);
        let Self { inputs, scenes, .. } = &mut project;
        inputs.iter_mut().for_each(|i| i.global &= i.source.is_sound());
        let there: Vec<Id> = inputs.iter().filter(|i| !i.global).map(|i| i.id).collect();
        let grouped = inputs.iter_mut().filter_map(|i| if let Source::Group(g) = &mut i.source { Some(&mut g.layers) } else { None });
        for layers in scenes.iter_mut().map(|s| &mut s.layers).chain(grouped) {
            layers.retain(|l| there.contains(&l.input) && seen.insert(l.id));
            for layer in layers {
                let p = &mut layer.place;
                for (value, least, most) in [(&mut p.x, -1e5, 1e5), (&mut p.y, -1e5, 1e5), (&mut p.w, 1.0, 1e5), (&mut p.h, 1.0, 1e5)] {
                    *value = if value.is_finite() { value.clamp(least, most) } else { 100.0 };
                }
                layer.degrees = if layer.degrees.is_finite() { layer.degrees.rem_euclid(360.0) } else { 0.0 };
                layer.opacity = if layer.opacity.is_finite() { layer.opacity.clamp(0.0, 1.0) } else { 1.0 };
            }
        }
        for filters in inputs.iter_mut().map(|i| &mut i.filters).chain(scenes.iter_mut().map(|s| &mut s.filters)) {
            filters.retain(|f| seen.insert(f.id));
            filters.iter_mut().for_each(Filter::mend);
        }
        for input in inputs {
            input.volume = if input.volume.is_finite() { input.volume.clamp(0.0, LOUDEST) } else { 1.0 };
            input.audio.mend();
            match &mut input.source {
                Source::Text(text) => text.mend(),
                Source::Media(media) => media.mend(),
                Source::Slides(slides) => slides.mend(),
                Source::Browser(page) => page.mend(),
                Source::Color { seen, .. } => *seen = if seen.is_finite() { seen.clamp(0.0, 1.0) } else { 1.0 },
                _ => {}
            }
        }
        project.mend_inner();
        project.transitions.retain(|t| seen.insert(t.id));
        project.transitions.iter_mut().for_each(|t| t.way.mend());
        project.quick.retain(|q| seen.insert(q.id));
        let own = project.scenes.iter_mut().filter_map(|s| s.transition.as_mut());
        for timed in own.chain(project.quick.iter_mut().map(|q| &mut q.timed)).chain([&mut project.transition]) {
            timed.millis = timed.millis.clamp(SHORTEST, LONGEST);
        }
        project.hotkeys.retain(|h| h.act.of().is_some_and(|id| seen.contains(&id)));
        let there = |id: &Id| project.scenes.iter().any(|s| s.id == *id);
        project.switcher.rules.retain(|(_, scene)| there(scene));
        project.switcher.otherwise = project.switcher.otherwise.filter(there);
        project.last = seen.iter().copied().max().unwrap_or(1).max(project.last);
        // 0 is none, and there have to be numbers left for what is new.
        if seen.contains(&0) || project.last > Id::MAX / 2 {
            return None;
        }
        project.current = project.scene().id;
        project.usual_transitions();
        // Those that are not there go.
        project.remove_transition(0);
        Some(project)
    }
}

/// Writes a file so that there is always a whole one, the old or the new, whatever happens meanwhile.
pub fn write_whole(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let new = path.with_extension("new");
    let mut file = std::fs::File::create(&new)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(new, path)
}

fn move_to<T>(list: &mut Vec<T>, is: impl Fn(&T) -> bool, to: usize) {
    if let Some(at) = list.iter().position(is) {
        let one = list.remove(at);
        list.insert(to.min(list.len()), one);
    }
}

fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let numbered = (2..).map(|n| format!("{name} {n}"));
    std::iter::once(name.to_owned()).chain(numbered).find(|n| !taken(n)).expect("numbers do not end")
}

/// The steps to undo and to redo: how the project was before and after the present one, in order.
#[derive(Default)]
pub struct History {
    steps: Vec<Project>,
    /// How many of them were before.
    before: usize,
}

impl History {
    /// How many steps are kept.
    const LONG: usize = 100;

    /// A step was taken from `was`. What had been undone is forgotten.
    pub fn push(&mut self, was: Project) {
        self.steps.truncate(self.before);
        self.steps.push(was);
        self.steps.drain(..self.steps.len().saturating_sub(Self::LONG));
        self.before = self.steps.len();
    }

    pub fn can_undo(&self) -> bool {
        self.before > 0
    }

    pub fn can_redo(&self) -> bool {
        self.before < self.steps.len()
    }

    /// `live`: something runs, and the canvas has to stay as large as it is.
    pub fn undo(&mut self, now: &mut Project, live: bool) {
        if self.can_undo() {
            self.before -= 1;
            self.trade(self.before, now, live);
        }
    }

    pub fn redo(&mut self, now: &mut Project, live: bool) {
        if self.can_redo() {
            self.trade(self.before, now, live);
            self.before += 1;
        }
    }

    /// The present project and a step change places.
    fn trade(&mut self, step: usize, now: &mut Project, live: bool) {
        let step = &mut self.steps[step];
        if live && step.canvas != now.canvas {
            step.resize(now.canvas);
        }
        step.keep_from(now);
        std::mem::swap(step, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF: Rect = Rect::new(0.0, 0.0, 960.0, 540.0);

    fn color(n: u8) -> Source {
        Source::Color { rgb: [n; 3], seen: 1.0 }
    }

    #[test]
    fn an_input_goes_with_the_last_scene_that_shows_it() {
        let mut p = Project::new((1920, 1080));
        let first = p.add_input(color(1), HALF);
        let input = p.layer(first).unwrap().input;
        p.add_global("Mic/Aux", Source::Microphone { device: None });
        let scene = p.add_scene();
        let second = p.show_input(input, HALF);
        p.remove_layer(second);
        assert!(p.input(input).is_some(), "the other scene has it");
        p.current = 1;
        p.remove_layer(first);
        assert!(p.input(input).is_none());
        assert_eq!(p.sounds().count(), 1, "a sound needs no scene");
        p.remove_scene(scene);
        p.remove_scene(1);
        assert_eq!(p.scenes.len(), 1, "one stays");
    }

    #[test]
    fn names_are_never_the_same() {
        let mut p = Project::new((1920, 1080));
        for _ in 0..3 {
            p.add_input(color(1), HALF);
        }
        assert_eq!(p.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Color Source", "Color Source 2", "Color Source 3"]);
        let id = p.inputs[2].id;
        p.rename_input(id, " Color Source ");
        assert_eq!(p.inputs[2].name, "Color Source 3");
        p.rename_input(id, "  ");
        assert_eq!(p.inputs[2].name, "Color Source 3");
        p.duplicate_scene(1);
        assert_eq!((p.scene().name.as_str(), p.scene().layers.len(), p.inputs.len()), ("Scene 2", 3, 3));
        assert_ne!(p.scenes[0].layers[0].id, p.scenes[1].layers[0].id);
    }

    #[test]
    fn a_picture_keeps_its_shape_and_its_crop() {
        let mut p = Project::new((1920, 1080));
        let id = p.add_input(color(1), HALF);
        let layer = p.layer_mut(id).unwrap();
        assert_eq!(layer.drawn(Some((100, 100))).rect, Rect::new(210.0, 0.0, 540.0, 540.0));
        layer.crop = Crop { left: 50, ..Crop::default() };
        assert_eq!(layer.crop.window((100, 100)), Rect::new(0.5, 0.0, 0.5, 1.0));
        assert_eq!(layer.drawn(Some((100, 100))).rect, Rect::new(345.0, 0.0, 270.0, 540.0));
        layer.stretch = true;
        assert_eq!(layer.drawn(Some((100, 100))).rect, HALF);
        let all = Crop { left: 500, right: 500, top: 0, bottom: 0 }.window((100, 100));
        assert!(all.w > 0.0 && all.x + all.w <= 1.0);
    }

    #[test]
    fn an_undo_leaves_the_sound_and_the_scene_that_is_on() {
        let mut p = Project::new((1920, 1080));
        let mut history = History::default();
        p.add_global("Desktop Audio", Source::Desktop { device: None });
        let other = p.add_scene();
        let before = p.clone();
        p.current = 1;
        p.add_input(color(1), HALF);
        history.push(before);
        p.current = other;
        p.inputs[0].volume = 0.5;
        history.undo(&mut p, false);
        assert_eq!((p.inputs.len(), p.inputs[0].volume, p.current), (1, 0.5, other));
        history.redo(&mut p, false);
        assert_eq!((p.inputs.len(), p.inputs[0].volume, p.current), (2, 0.5, other));
        assert!(history.can_undo() && !history.can_redo());
        // Nobody is listened to again because something else is undone, and no scene changes by itself.
        let mic = p.add_global("Mic/Aux", Source::Microphone { device: None });
        p.switcher.on = true;
        history.push(p.clone());
        p.remove_input(mic);
        p.switcher.on = false;
        let extra = p.add_global("Mic/Aux 2", Source::Microphone { device: None });
        history.undo(&mut p, false);
        assert!(p.input(mic).is_none() && p.input(extra).is_some() && !p.switcher.on);
        let new = p.add_scene();
        assert!(p.scenes.iter().filter(|s| s.id == new).count() == 1 && p.inputs.iter().all(|i| i.id != new));
    }

    #[test]
    fn a_file_edited_by_hand_is_made_right() {
        let mut p = Project::new((1920, 1080));
        let id = p.add_input(color(1), HALF);
        let good = serde_json::to_value(&p).unwrap();
        assert_eq!(Project::parse(good.to_string().as_bytes()).unwrap(), p);
        let mut bad = good.clone();
        bad["scenes"][0]["layers"][0]["place"]["w"] = (-5).into();
        bad["scenes"][0]["layers"][0]["degrees"] = 725.into();
        bad["scenes"][0]["layers"].as_array_mut().unwrap().push(serde_json::json!({"id": 99, "input": 12345, "visible": true, "place": HALF}));
        bad["current"] = 777.into();
        bad["canvas"] = serde_json::json!([1921, 0]);
        let mended = Project::parse(bad.to_string().as_bytes()).unwrap();
        assert_eq!((mended.canvas, mended.current, mended.scene().layers.len()), ((1920, 64), 1, 1));
        let layer = mended.layer(id).unwrap();
        assert_eq!((layer.place.w, layer.degrees), (1.0, 5.0));
        for id in [0, Id::MAX] {
            let mut bad = good.clone();
            bad["scenes"][0]["id"] = id.into();
            assert_eq!(Project::parse(bad.to_string().as_bytes()), None, "{id} leaves no number for what is new");
        }
        assert!(Project::parse(b"{").is_none() && Project::parse(br#"{"canvas":[2,2],"inputs":[],"scenes":[],"current":1}"#).is_none());
    }

    #[test]
    fn a_sound_is_heard_in_its_scene_or_everywhere() {
        let mut p = Project::new((1920, 1080));
        p.add_global("Mic/Aux", Source::Microphone { device: None });
        let layer = p.add_input(Source::Desktop { device: None }, HALF);
        let heard = |p: &Project| p.inputs.iter().map(|i| crate::transition::Program::new(crate::transition::Shot::of(p, p.current)).heard(i).1 == 1.0).collect::<Vec<_>>();
        assert_eq!(heard(&p), [true, true]);
        p.layer_mut(layer).unwrap().visible = false;
        assert_eq!(heard(&p), [true, false]);
        p.layer_mut(layer).unwrap().visible = true;
        p.add_scene();
        assert_eq!(heard(&p), [true, false]);
        assert_eq!(Project::parse(&serde_json::to_vec(&p).unwrap()).unwrap(), p);
    }

    #[test]
    fn what_is_pasted_is_the_same_or_another_one() {
        let mut p = Project::new((1920, 1080));
        let id = p.add_input(color(1), HALF);
        p.layer_mut(id).unwrap().flip.0 = true;
        let (layer, input) = (p.layer(id).unwrap().clone(), p.inputs[0].clone());
        assert_eq!(layer.window((100, 100)), Rect::new(1.0, 0.0, -1.0, 1.0));
        p.add_scene();
        let same = p.paste(&layer, &input, false).unwrap();
        assert!(p.inputs.len() == 1 && p.layer(same).unwrap().flip.0 && same != id);
        p.paste(&layer, &input, true);
        assert_eq!(p.inputs[1].name, "Color Source 2");
        p.remove_input(input.id);
        p.paste(&layer, &input, false);
        assert_eq!(p.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Color Source 2", "Color Source"]);
    }

    #[test]
    fn another_canvas_keeps_the_shapes() {
        let mut p = Project::new((1920, 1080));
        let id = p.add_input(color(1), Rect::new(0.0, 0.0, 1920.0, 1080.0));
        p.resize((1080, 1920));
        assert_eq!(p.layer(id).unwrap().place, Rect::new(0.0, 656.25, 1080.0, 607.5));
    }

    #[test]
    fn a_file_without_transitions_gets_the_usual_ones() {
        let p = Project::new((1920, 1080));
        let mut old = serde_json::to_value(&p).unwrap();
        for name in ["transitions", "transition", "quick"] {
            old.as_object_mut().unwrap().remove(name);
        }
        let mended = Project::parse(old.to_string().as_bytes()).unwrap();
        assert_eq!(mended.transitions.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Cut", "Fade"]);
        assert_eq!((mended.quick.len(), mended.way_to(mended.current)), (3, (Way::Fade, 300)));
        let mut bad = serde_json::to_value(&p).unwrap();
        bad["scenes"][0]["transition"] = serde_json::json!({"transition": 777, "millis": 5});
        bad["quick"][0]["transition"] = 778.into();
        bad["transition"]["millis"] = 1.into();
        let mended = Project::parse(bad.to_string().as_bytes()).unwrap();
        assert_eq!((mended.scene().transition, mended.quick.len(), mended.transition.millis), (None, 2, SHORTEST));
    }

    #[test]
    fn a_scene_can_have_a_transition_of_its_own() {
        let mut p = Project::new((1920, 1080));
        let own = p.add_transition(Way::Color { rgb: [0; 3], at: 0.5 });
        let fade = p.transitions[1].id;
        p.transition = Timed { transition: fade, millis: 200 };
        p.scenes[0].transition = Some(Timed { transition: own, millis: 700 });
        let other = p.add_scene();
        assert_eq!((p.way_to(1).1, p.way_to(other)), (700, (Way::Fade, 200)));
        p.add_quick(Timed { transition: own, millis: 100 }, false);
        p.remove_transition(own);
        p.remove_transition(fade);
        assert_eq!((p.way_to(1), p.quick.len(), p.transitions.len()), ((Way::Fade, 200), 3, 2));
    }

    #[test]
    fn filters_go_along_with_what_is_copied() {
        let mut p = Project::new((1920, 1080));
        let layer = p.add_input(color(1), HALF);
        let input = p.layer(layer).unwrap().input;
        let first = p.add_filter(input, "", Kind::Sharpen { amount: 0.5 }).unwrap();
        p.add_filter(input, "Sharpen", Kind::Sharpen { amount: 0.1 });
        p.filters_mut(input).unwrap()[0].on = false;
        p.add_filter(1, "", Kind::Delay { millis: 50.0 });
        assert_eq!(p.filters(input).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Sharpen", "Sharpen 2"]);
        p.rename_filter(input, first, "Sharpen 2");
        assert_eq!(p.filters(input)[0].name, "Sharpen 2 2");
        let (one, all) = (p.layer(layer).unwrap().clone(), p.input(input).unwrap().clone());
        p.paste(&one, &all, true);
        p.duplicate_scene(1);
        let mut ids: Vec<Id> = p.inputs.iter().flat_map(|i| &i.filters).chain(p.scenes.iter().flat_map(|s| &s.filters)).map(|f| f.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!((ids.len(), p.inputs[1].filters[0].on, p.inputs[1].filters[0].name.as_str()), (6, false, "Sharpen 2 2"));
        let mic = p.add_global("Mic/Aux", Source::Microphone { device: None });
        p.paste_filters(mic, &all.filters);
        assert!(p.filters(mic).is_empty(), "nothing to sharpen in a sound");
        assert_eq!(Project::parse(&serde_json::to_vec(&p).unwrap()).unwrap(), p);
    }

    #[test]
    fn a_file_is_replaced_whole() {
        let path = std::env::temp_dir().join(format!("umbercast-core-{}.json", std::process::id()));
        write_whole(&path, b"one").unwrap();
        write_whole(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert!(!path.with_extension("new").exists());
        std::fs::remove_file(path).unwrap();
    }
}
