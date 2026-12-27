//! The window's contents. `Desk` holds what the user works on; each part of the window is a file here.

mod acts;
mod audio;
mod bar;
mod camera;
mod canvas;
mod chat;
mod deck;
mod dialogs;
mod docks;
mod filters;
mod hotkeys;
mod import;
mod menus;
mod missing;
mod logs;
mod looks;
mod news;
mod outputs;
mod pages;
mod played;
mod projectors;
mod properties;
mod remote;
mod scenes;
mod settings;
mod sound;
mod sources;
mod studio;
mod tools;
mod updates;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use dialogs::Sure;
use egui::{CornerRadius, Frame, Key, KeyboardShortcut, Margin, Modifiers, Panel, Popup, Response, RichText, TextureId, Ui};
use umbercast_core::filter::{Filter, Kind};
use umbercast_core::keys::{Act, Combo};
use umbercast_core::project::{History, Id, Input, Layer, Media, Page, Project, Size, Source};
use umbercast_core::transition::Program;
use umbercast_win::gpu::Picture;
use umbercast_win::encode::Backend;
use umbercast_win::{ask, desk, draw, ffmpeg, keys, sound as devices, webcam};

use crate::accounts::{Accounts, Web};
use crate::chat::Room;
use crate::library::Shelf;
use crate::log::Log;
use crate::look::{self, Icon, tone};
use crate::mixer::Tuning;
use crate::record::{Recording, Replay};
use crate::settings::{Prefs, Saver, Settings};
use crate::stage::{Studio, View, whole};
use crate::stream::Broadcast;

/// The picture of the program, among those that the window shows; the others have the numbers of their
/// scenes, which begin at 1.
const PROGRAM: u64 = 0;
/// Added to the numbers of the inputs whose pictures are shown.
const INPUTS: u64 = 1 << 32;
/// The picture of the scene that is made ready, in the Studio Mode.
const PREVIEW: u64 = 1 << 33;
/// The web page that is clicked in.
const TOUCHED: u64 = 1 << 34;

/// Added to the numbers of the projectors for what they show.
const FULL: u64 = 1 << 35;

pub use docks::Layout;
pub use projectors::Projector;

/// What a file is asked for.
enum Purpose {
    PictureOf(Id),
    TextOf(Id),
    /// A page in a file.
    PageOf(Id),
    /// Files to be played by an input, or a folder with pictures.
    FilesOf(Id),
    FolderOf(Id),
    /// For a stinger.
    FilmOf(Id),
    /// Of what the filter is, and which one.
    FilterFile(Id, Id),
    /// In place of one that is not there, or a folder to look through for all of them.
    Lost(Option<usize>),
    Folder,
    Ffmpeg,
    Import(Shelf),
    Export(Shelf),
    ImportTheme,
    ExportTheme(look::Theme),
    /// The settings of an OBS.
    Obs,
}

/// A name that is being typed.
struct Naming {
    of: Named,
    text: String,
    begun: bool,
    /// Its field was there in this picture. If not, as after another scene was chosen, nobody types any more.
    shown: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    Scene(Id),
    Input(Id),
    /// An input in the mixer: it can be in the list of the sources too.
    Sound(Id),
    /// Of what it is, and which one.
    Filter(Id, Id),
}

pub struct Desk {
    pub studio: Studio,
    pub project: Project,
    /// The profile that is used.
    pub settings: Settings,
    pub prefs: Prefs,
    pub full_screen: bool,
    pub projectors: Vec<Projector>,
    /// Ctrl+V was pressed. The interface library only says so if there is a text to paste.
    pub pasting: bool,
    /// The pictures that the window shows, by the numbers they have in it.
    pub pictures: HashMap<u64, Picture>,
    /// The project as it was after the last finished step, and as the studio and the disk know it.
    settled: Project,
    followed: (Project, Program, bool),
    saved: (Prefs, Project, Settings),
    changed: Option<Instant>,
    history: History,
    saver: Saver,
    /// Where OBS keeps its scene collections.
    obs: PathBuf,
    accounts: Arc<Accounts>,
    chat: Room,
    /// What is written for the chat, and not sent yet.
    writing: String,
    pub window: isize,
    chosen: Option<Id>,
    /// Others that are chosen with it.
    also: Vec<Id>,
    /// The layers of groups whose insides are not in the list.
    folded: std::collections::HashSet<Id>,
    /// What is played got its first files, and its size is not known yet.
    unsized_yet: std::collections::HashSet<Id>,
    /// The web pages in docks, with the addresses they were opened with, and where they are now.
    docked: HashMap<u32, (String, umbercast_win::page::Page)>,
    page_rooms: Vec<(u32, egui::Rect, egui::LayerId)>,
    copied: Option<(Layer, Input)>,
    copied_filters: Vec<Filter>,
    /// What viewers see.
    program: Program,
    /// The scene they saw before, until the transition is over.
    left: Option<Id>,
    bar: studio::Bar,
    /// A layer to place others as.
    copied_place: Option<Layer>,
    sight: canvas::Look,
    dialogs: dialogs::Dialogs,
    drag: Option<canvas::Drag>,
    /// The canvas or a source in the list has the focus: arrows and Delete are for what is chosen.
    focused: bool,
    /// When the buttons for the stream, the recording, the replay buffer, the camera and the delay were pressed last.
    pressed: [Option<Instant>; 5],
    /// Umbercast is the program that the user works with, as far as the window knows.
    pub in_front: bool,
    /// Keys are for a text now, or for a hotkey that is chosen.
    typing: bool,
    /// Looks after the keys of the hotkeys, and which those are.
    pub watch: Option<keys::Watch>,
    watched: Vec<u16>,
    /// Keys that do something for as long as they are held.
    holding: Vec<(u16, Act)>,
    /// Asks which keys are pressed, when hotkeys are chosen.
    any_key: fn() -> Option<Combo>,
    open_camera: camera::OpenCamera,
    prepare_camera: fn() -> Option<camera::Coming>,
    camera_comes: Option<camera::Coming>,
    /// The newest version, while it is looked for without being asked.
    newer: Option<updates::Found>,
    /// Whether the setup can replace this program, and how it is started. Tests start none.
    installed: fn() -> bool,
    start_update: fn(PathBuf) -> std::io::Result<()>,
    /// For the programs that control Umbercast.
    remote: remote::Remote,
    wake: Option<crate::remote::Wake>,
    /// The timers of the stream and of the recording.
    countdowns: [tools::Countdown; 2],
    /// When it was looked at last which window is in front, and what says so: its title, if it is another program's.
    switched: Option<Instant>,
    front: fn() -> Option<String>,
    naming: Option<Naming>,
    devices: Devices,
    asking: Option<(Purpose, Receiver<Vec<PathBuf>>)>,
    checking: Option<missing::Check>,
    recording: Option<Recording>,
    broadcast: Option<Broadcast>,
    replay: Option<Replay>,
    /// While everything is hidden from viewers.
    cover: Option<acts::Cover>,
    /// What the mixer was told last about all sounds.
    tuned: Tuning,
    log: Log,
    written: logs::Written,
    notices: Vec<String>,
    meters: HashMap<Id, sound::Meter>,
    troubles: (Instant, HashMap<Id, String>),
    /// Whose controls the bar below the preview has.
    bar_for: Option<Id>,
    numbers: outputs::Numbers,
    paces: HashMap<u64, outputs::Pace>,
    /// What was done last, for the line at the bottom.
    said: String,
    /// How much the disk of the recordings still takes.
    room: Option<u64>,
    /// Streams that say goodbye, and files that are written.
    ending: Vec<std::thread::JoinHandle<acts::Said>>,
    view: View,
    closed: bool,
    /// The theme that is on, and how long things take to move.
    dressed: Option<(look::Theme, f32)>,
    slide: docks::Slide,
    /// Beside the name of the panel that is drawn: the room for its buttons.
    head: egui::Rect,
}

/// A strip that says something. Returns which of its buttons was clicked; the first is at the right end.
fn said(ui: &mut Ui, text: &str, buttons: &[&str]) -> Option<usize> {
    let mut clicked = None;
    strip(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (n, name) in buttons.iter().enumerate() {
                clicked = clicked.or(ui.button(*name).clicked().then_some(n));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(text).wrap()));
        });
    });
    clicked
}

impl Desk {
    pub fn new(studio: Studio, (prefs, project, settings): (Prefs, Project, Settings), log: Log, home: PathBuf, window: isize, mut notices: Vec<String>, web: Arc<dyn Web>) -> Self {
        desk::hide_from_capture(window, prefs.hidden);
        ffmpeg::choose(&prefs.ffmpeg);
        let mut devices = Devices::default();
        // It has to be known when the first stream begins.
        devices.backend();
        let accounts = Accounts::open(home.join("accounts.dat"), web, &mut notices);
        if log.crashed_before() {
            notices.push("Umbercast crashed the last time. What is known about it is in the menu Help, Crash Reports.".into());
        }
        notices.iter().for_each(|text| log.say(text));
        let mut this = Self {
            studio,
            pictures: HashMap::new(),
            settled: project.clone(),
            followed: (project.clone(), whole(&project), false),
            program: whole(&project),
            left: None,
            bar: Default::default(),
            copied_filters: Vec::new(),
            saved: (prefs.clone(), project.clone(), settings.clone()),
            project,
            settings,
            prefs,
            full_screen: false,
            projectors: Vec::new(),
            pasting: false,
            changed: None,
            history: History::default(),
            chat: Room::new(accounts.clone()),
            writing: String::new(),
            accounts,
            saver: Saver::new(home),
            obs: crate::obs::installed(),
            window,
            chosen: None,
            also: Vec::new(),
            folded: Default::default(),
            unsized_yet: Default::default(),
            docked: HashMap::new(),
            page_rooms: Vec::new(),
            copied: None,
            copied_place: None,
            sight: Default::default(),
            dialogs: Default::default(),
            drag: None,
            focused: false,
            pressed: [None; 5],
            in_front: false,
            typing: false,
            watch: None,
            watched: Vec::new(),
            holding: Vec::new(),
            any_key: keys::any,
            open_camera: umbercast_win::camera::Camera::start,
            prepare_camera: umbercast_win::camera::prepare,
            camera_comes: None,
            newer: None,
            installed: crate::update::installed,
            start_update: crate::update::begin,
            remote: Default::default(),
            wake: None,
            countdowns: Default::default(),
            switched: None,
            front: desk::in_front,
            naming: None,
            devices,
            asking: None,
            checking: None,
            recording: None,
            broadcast: None,
            replay: None,
            cover: None,
            tuned: Tuning::default(),
            log,
            written: Default::default(),
            notices,
            meters: HashMap::new(),
            troubles: (Instant::now(), HashMap::new()),
            bar_for: None,
            numbers: Default::default(),
            paces: HashMap::new(),
            said: String::new(),
            room: None,
            ending: Vec::new(),
            view: View::default(),
            closed: false,
            dressed: None,
            slide: Default::default(),
            head: egui::Rect::NOTHING,
        };
        this.open_projectors();
        this.look_for_missing(false);
        this
    }

    /// The user wants to close the window. Returns whether it may.
    pub fn close(&mut self) -> bool {
        if self.busy() {
            self.dialogs.sure = Some(Sure::Close);
        } else {
            self.closed = true;
        }
        self.closed
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    /// While the window is minimized: what cannot wait until it is seen again.
    pub fn unseen(&mut self) {
        self.look();
        self.watch_troubles();
        self.answered();
        self.watch_missing();
        self.watch_outputs();
        self.watch_chat();
        self.follow_front();
        self.direct();
        self.serve();
        if self.changed.is_some_and(|at| at.elapsed() > Duration::from_secs(1)) {
            self.save();
        }
    }

    /// Something is recorded, kept for replays, or streamed.
    pub fn busy(&self) -> bool {
        self.recording.is_some() || self.replay.is_some() || self.broadcast.is_some()
    }

    /// Draws the window and does what the user asks.
    pub fn show(&mut self, ui: &mut Ui) {
        self.look();
        self.dress(ui.ctx());
        self.watch_troubles();
        self.answered();
        self.watch_missing();
        self.watch_outputs();
        self.watch_chat();
        self.follow_front();
        self.serve();
        self.choose_keys(ui.ctx());
        if let Some(why) = self.saver.trouble() {
            self.notice(why);
        }
        self.shortcuts(ui.ctx());
        (self.focused, self.pasting) = (false, false);
        let gap = docks::gap() as i8;
        let bare = |x: i8, y: i8| Frame::new().fill(tone().window).inner_margin(Margin::symmetric(x, y));
        Panel::top("menus").frame(bare(gap, 0)).show_separator_line(false).exact_size(36.0).show(ui, |ui| self.header(ui));
        if self.prefs.status_bar {
            Panel::bottom("status").frame(bare(gap, 0)).show_separator_line(false).exact_size(24.0).show(ui, |ui| self.status_bar(ui));
        }
        self.notices(ui);
        let below = if self.prefs.status_bar { 0 } else { gap };
        egui::CentralPanel::default().frame(Frame::new().fill(tone().window).inner_margin(Margin { left: gap, right: gap, top: 0, bottom: below })).show(ui, |ui| self.docks(ui));
        self.show_dialogs(ui);
        self.place_pages(ui.ctx());
        if let Some(naming) = &mut self.naming
            && !std::mem::take(&mut naming.shown)
        {
            self.naming = None;
        }
        self.typing = ui.ctx().text_edit_focused() || self.naming.is_some() || self.dialogs.interact.is_some() || self.dialogs.sheet.as_ref().is_some_and(|s| s.choosing());
        self.settle(ui.ctx());
    }

    /// Takes the newest pictures of the stage.
    fn look(&mut self) {
        self.view = self.studio.view();
        self.pictures.clear();
        self.pictures.extend(self.view.program.clone().map(|p| (PROGRAM, p)));
        self.pictures.extend(self.view.preview.clone().map(|p| (PREVIEW, p)));
        self.pictures.extend(self.view.thumbs.iter().map(|(id, p)| (u64::from(*id), p.clone())));
        self.pictures.extend(self.view.inputs.iter().map(|(id, p)| (INPUTS + u64::from(*id), p.clone())));
        self.follow_projectors();
    }

    /// Puts on the theme and the size that are chosen. While the settings are open, what is chosen there.
    fn dress(&mut self, ctx: &egui::Context) {
        let prefs = self.dialogs.sheet.as_ref().map_or(&self.prefs, |s| &s.prefs);
        let wanted = Some((prefs.look(), prefs.motion().seconds()));
        if self.dressed != wanted {
            self.dressed = wanted;
            let Some((theme, motion)) = &self.dressed else { return };
            look::dress(ctx, theme, *motion);
            let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()];
            desk::dress(self.window, rgb(tone().window), rgb(tone().text), look::is_dark(tone().window));
        }
        ctx.set_zoom_factor(self.prefs.zoom as f32 / 100.0);
    }

    /// What went wrong, until the user has seen it.
    fn notices(&mut self, ui: &mut Ui) {
        let known = self.notices.len();
        let texts: Vec<String> = self.notices.iter().chain(&self.view.trouble).cloned().collect();
        let cover = self.covered();
        let lost = self.dialogs.missing.as_ref().filter(|m| !m.open).map(|m| m.files.len());
        if texts.is_empty() && cover.is_none() && lost.is_none() {
            return;
        }
        let frame = Frame::new().fill(tone().window).inner_margin(Margin::symmetric(4, 3));
        Panel::bottom("notices").frame(frame).show_separator_line(false).show(ui, |ui| {
            if let Some((text, act)) = &cover
                && said(ui, text, &[act.name()]).is_some()
            {
                self.act(*act);
            }
            if let Some(count) = lost {
                let text = if count == 1 { "1 file of these scenes is not there.".into() } else { format!("{count} files of these scenes are not there.") };
                match said(ui, &text, &["Got it", "Find Them…"]) {
                    Some(0) => self.dialogs.missing = None,
                    Some(_) => self.dialogs.missing.iter_mut().for_each(|m| m.open = true),
                    None => {}
                }
            }
            for (n, text) in texts.iter().enumerate() {
                if said(ui, text, if n < known { &["Got it"] } else { &[] }).is_some() {
                    self.notices.remove(n);
                }
            }
        });
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notices.contains(&text) {
            self.log.say(&text);
            self.notices.push(text);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // What is typed, or meant for a dialog or an open menu, is not for here.
        if ctx.text_edit_focused() || self.naming.is_some() || Popup::is_any_open(ctx) || self.dialogs.in_front() {
            return;
        }
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)));
        if pressed(Modifiers::COMMAND, Key::Y) || pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
            self.travel(History::redo);
        } else if pressed(Modifiers::COMMAND, Key::Z) {
            self.travel(History::undo);
        }
        if pressed(Modifiers::NONE, Key::F11) {
            self.full_screen = !self.full_screen;
        }
        if self.pasting {
            self.paste(false);
        }
        if ctx.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|e| *e != egui::Event::Copy);
            i.events.len() < before
        }) {
            self.copy();
        }
        // Another button or slider has a use of its own for these keys.
        if !self.focused && ctx.memory(|m| m.focused()).is_some() {
            return;
        }
        let Some(id) = self.chosen else { return };
        if pressed(Modifiers::NONE, Key::Escape) {
            self.choose(None);
        }
        for (modifiers, key, order) in menus::ORDER_KEYS {
            if pressed(modifiers, key) {
                self.order(id, order);
            }
        }
        let Some(layer) = self.project.layer(id) else { return };
        if layer.locked {
            return;
        }
        if pressed(Modifiers::NONE, Key::Delete) {
            self.dialogs.sure = Some(Sure::RemoveSources);
            return;
        }
        for (key, change) in menus::CHANGE_KEYS {
            if pressed(Modifiers::COMMAND, key) {
                self.change_all(change);
            }
        }
        if pressed(Modifiers::COMMAND, Key::E) {
            self.edit_transform(id);
        }
        if self.sight.locked {
            return;
        }
        let way = |back: Key, forth: Key| {
            [(Modifiers::SHIFT, 10.0), (Modifiers::NONE, 1.0)].map(|(held, far)| far * (f32::from(pressed(held, forth)) - f32::from(pressed(held, back)))).iter().sum::<f32>()
        };
        let (dx, dy) = (way(Key::ArrowLeft, Key::ArrowRight), way(Key::ArrowUp, Key::ArrowDown));
        for id in self.all_chosen() {
            if let Some(layer) = self.project.layer_mut(id).filter(|l| !l.locked) {
                layer.place.x += dx;
                layer.place.y += dy;
            }
        }
    }

    fn copy(&mut self) {
        let layer = self.chosen.and_then(|id| self.project.layer(id)).cloned();
        if let Some((layer, input)) = layer.and_then(|l| Some((l.clone(), self.project.input(l.input)?.clone()))) {
            self.copied = Some((layer, input));
        }
    }

    /// `anew`: as a source of its own, and not the same one once more.
    fn paste(&mut self, anew: bool) {
        if let Some((layer, input)) = self.copied.clone() {
            match self.project.paste(&layer, &input, anew) {
                Some(id) => self.choose(Some(id)),
                None => self.notice(format!("\"{}\" cannot be in this scene: it shows the scene itself.", input.name)),
            }
        }
    }

    fn choose(&mut self, layer: Option<Id>) {
        self.chosen = layer;
        self.also.clear();
    }

    /// Chooses one more, or no longer if it was chosen.
    fn also_choose(&mut self, layer: Id) {
        if self.chosen == Some(layer) {
            self.chosen = self.also.pop();
        } else if let Some(at) = self.also.iter().position(|id| *id == layer) {
            self.also.remove(at);
        } else {
            self.also.extend(self.chosen.replace(layer));
        }
    }

    fn is_chosen(&self, layer: Id) -> bool {
        self.chosen == Some(layer) || self.also.contains(&layer)
    }

    fn all_chosen(&self) -> Vec<Id> {
        self.chosen.iter().chain(&self.also).copied().collect()
    }

    fn remove_layer(&mut self, id: Id) {
        self.project.remove_layer(id);
        if self.is_chosen(id) {
            self.also_choose(id);
        }
    }

    /// Those that are chosen, without what is locked.
    fn removable(&self) -> Vec<Id> {
        self.all_chosen().into_iter().filter(|id| self.project.layer(*id).is_some_and(|l| !l.locked)).collect()
    }

    /// Undo or redo.
    fn travel(&mut self, how: fn(&mut History, &mut Project, bool)) {
        // What was changed just now is a step of its own.
        self.step();
        how(&mut self.history, &mut self.project, self.recording.is_some() || self.replay.is_some() || self.broadcast.is_some());
        self.settled = self.project.clone();
        self.drag = None;
    }

    /// Makes what changed since the last step one that can be undone.
    fn step(&mut self) {
        if self.project == self.settled {
            return;
        }
        let (sizes, canvas) = (&self.view.sizes, self.project.canvas);
        self.project.fit_groups(|input| picture_size(input, canvas, sizes));
        let mut before = std::mem::replace(&mut self.settled, self.project.clone());
        before.keep_from(&self.project);
        if before != self.project {
            self.history.push(before);
        }
    }

    /// Goes along with sizes that changed by themselves, as that of a text from a file does. It is no step
    /// that can be undone.
    fn follow_sizes(&mut self) {
        self.size_played();
        let (sizes, canvas) = (&self.view.sizes, self.project.canvas);
        // Not before it is known how large all of them are: groups would change their size with each.
        let known = |l: &Layer| self.project.input(l.input).is_none_or(|i| i.source.is_sound() || i.source.is_played() || matches!(i.source, Source::Color { .. } | Source::Browser(_)) || picture_size(i, canvas, sizes).is_some() || self.troubles.1.contains_key(&i.id));
        let known = self.project.inputs.iter().filter_map(|i| self.project.group(i.id)).flat_map(|g| &g.layers).all(known);
        for project in [&mut self.project, &mut self.settled] {
            project.follow_texts(|id| sizes.get(&id).copied());
            if known {
                project.fit_groups(|input| picture_size(input, canvas, sizes));
            }
        }
    }

    /// Passes on what changed: to the studio at once, to the steps that can be undone when the hand is
    /// off the mouse and the keys, and to the disk a little later.
    fn settle(&mut self, ctx: &egui::Context) {
        // A menu closes by itself at a click, but not when something in it was chosen with a key.
        let chosen = self.project != self.followed.0 || (&self.prefs, &self.settings) != (&self.saved.0, &self.saved.2) || self.naming.is_some() || self.asking.is_some();
        if chosen && ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)) {
            Popup::close_all(ctx);
        }
        self.direct();
        if (&self.prefs, &self.settings) != (&self.saved.0, &self.saved.2) && self.changed.is_none() {
            self.changed = Some(Instant::now());
        }
        if !self.busy() {
            self.studio.set_fps(self.settings.fps);
        }
        let tuning = Tuning { tracks: self.settings.tracks.clone(), monitor: self.settings.monitor.clone() };
        if tuning != self.tuned {
            self.studio.mixer.tune(tuning.clone());
            self.tuned = tuning;
        }
        let keys = self.watched_keys();
        if let Some(watch) = self.watch.as_ref().filter(|_| keys != self.watched) {
            watch.set(keys.clone());
            self.watched = keys;
        }
        if !ctx.input(|i| i.pointer.any_down() || !i.keys_down.is_empty()) && !ctx.text_edit_focused() {
            self.step();
            self.follow_sizes();
        }
        let gone = |id: &Id| self.project.layer(*id).is_none();
        if self.chosen.as_ref().is_some_and(gone) {
            self.chosen = None;
        }
        if self.also.iter().any(gone) {
            self.also = self.also.iter().copied().filter(|id| self.project.layer(*id).is_some()).collect();
        }
        if self.changed.is_some_and(|at| at.elapsed() > Duration::from_secs(1)) {
            self.save();
        }
    }

    pub fn save(&mut self) {
        self.changed = None;
        let now = (self.prefs.clone(), self.project.clone(), self.settings.clone());
        if now != self.saved {
            self.saver.save(&now.0, &now.1, &now.2);
            self.saved = now;
        }
    }

    /// Ends everything that runs, and waits for it.
    pub fn finish(&mut self) {
        self.save();
        self.leave_programs();
        if let Some(recording) = &self.recording {
            recording.stop();
        }
        self.broadcast = None;
        self.recording = None;
        self.replay = None;
        for one in self.ending.drain(..) {
            _ = one.join();
        }
        // The system may end the program as soon as this is done.
        self.saver.wait();
    }

    fn ask(&mut self, purpose: Purpose) {
        const JSON: (&str, &str) = ("Umbercast", "*.json");
        let what = match &purpose {
            Purpose::Folder | Purpose::FolderOf(_) | Purpose::Obs | Purpose::Lost(None) => ask::What::Folder,
            Purpose::FilesOf(id) if matches!(self.project.input(*id).map(|i| &i.source), Some(Source::Slides(_))) => ask::What::Files("Images", played::IMAGES),
            Purpose::FilesOf(_) => ask::What::Files("Media Files", played::FILMS),
            Purpose::FilmOf(_) => ask::What::File("Video Files", played::FILMS),
            Purpose::Ffmpeg => ask::What::File("FFmpeg", umbercast_win::ffmpeg::NAME),
            Purpose::FilterFile(of, id) if matches!(self.project.filters(*of).iter().find(|f| f.id == *id).map(|f| &f.kind), Some(Kind::Lut { .. })) => ask::What::File("Color Tables", "*.cube;*.png"),
            Purpose::PictureOf(_) | Purpose::FilterFile(..) => ask::What::File("Images", played::IMAGES),
            Purpose::Lost(Some(_)) => ask::What::File("All Files", "*.*"),
            Purpose::TextOf(_) => ask::What::File("Texts", "*.txt"),
            Purpose::PageOf(_) => ask::What::File("Web Pages", pages::PAGES),
            Purpose::Import(Shelf::Scenes) => ask::What::File("Scene Collections and Overlay Packs", "*.json;*.lua"),
            Purpose::Import(Shelf::Profiles) | Purpose::ImportTheme => ask::What::File(JSON.0, JSON.1),
            Purpose::ExportTheme(theme) => ask::What::Save(JSON.0, "json", crate::library::clean(&theme.name).unwrap_or_else(|| "Theme".into())),
            Purpose::Export(shelf) => ask::What::Save(JSON.0, "json", self.name_on(*shelf).to_owned()),
        };
        if self.asking.is_none() {
            self.asking = Some((purpose, ask::ask(self.window, what)));
        }
    }

    fn answered(&mut self) {
        let Some((_, answer)) = &self.asking else { return };
        let mut paths = match answer.try_recv() {
            Ok(paths) => paths,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Vec::new(),
        };
        let purpose = self.asking.take().map(|(purpose, _)| purpose);
        if let Some(Purpose::FilesOf(id) | Purpose::FolderOf(id)) = purpose {
            return self.add_files(id, paths);
        }
        let path = paths.pop();
        match (purpose, path) {
            (Some(Purpose::Folder), Some(path)) => self.dialogs.sheet.iter_mut().for_each(|s| s.settings.folder.clone_from(&path)),
            (Some(Purpose::Lost(one)), Some(path)) => self.found_missing(one, path),
            (Some(Purpose::Ffmpeg), Some(path)) => self.dialogs.sheet.iter_mut().for_each(|s| s.prefs.ffmpeg.clone_from(&path)),
            (Some(Purpose::PictureOf(id)), Some(path)) => self.change_picture(id, path),
            (Some(Purpose::FilmOf(id)), Some(path)) => self.project.transitions.iter_mut().filter(|t| t.id == id).for_each(|t| {
                if let umbercast_core::transition::Way::Stinger { file, .. } = &mut t.way {
                    file.clone_from(&path);
                }
            }),
            (Some(Purpose::TextOf(id)), Some(path)) => self.change_text(id, path),
            (Some(Purpose::PageOf(id)), Some(path)) => {
                if let Some(Source::Browser(page)) = self.project.input_mut(id).map(|i| &mut i.source) {
                    page.file = Some(path);
                }
            }
            (Some(Purpose::FilterFile(of, id)), Some(path)) => self.set_filter(of, id, |f| f.kind.file_mut().into_iter().for_each(|file| file.clone_from(&path))),
            (Some(Purpose::Import(shelf)), Some(path)) => self.import(shelf, &path),
            (Some(Purpose::Export(shelf)), Some(path)) => self.export(shelf, &path),
            (Some(Purpose::ImportTheme), Some(path)) => self.import_theme(&path),
            (Some(Purpose::ExportTheme(theme)), Some(path)) => self.saver.write(path, &theme),
            (Some(Purpose::Obs), Some(path)) => self.look_for_obs(path),
            _ => {}
        }
    }

    /// Files that were dropped on the window.
    pub fn dropped(&mut self, file: PathBuf) {
        if played::is_one(played::FILMS, &file) {
            let id = self.project.add_input(Source::Media(Media::default()), self.project.whole());
            self.choose(Some(id));
            let input = self.project.layer(id).map(|l| l.input);
            return input.into_iter().for_each(|input| self.add_files(input, vec![file.clone()]));
        }
        if played::is_one(pages::PAGES, &file) {
            let page = Page { file: Some(file), ..Page::default() };
            let place = self.as_large(page.size);
            let id = self.project.add_input(Source::Browser(page), place);
            return self.choose(Some(id));
        }
        match draw::picture_size(&file) {
            Ok(size) => {
                let place = self.as_large(size);
                let id = self.project.add_input(Source::Picture { file }, place);
                self.choose(Some(id));
            }
            Err(_) => self.notice(format!("{} is not something that Umbercast can show or play.", file.display())),
        }
    }

    /// A field for a name that is being typed, if it is `of`; otherwise nothing. Enter keeps it, Escape
    /// does not.
    fn name_field(&mut self, ui: &mut Ui, of: Named, width: f32) -> bool {
        let Some(naming) = self.naming.as_mut().filter(|n| n.of == of) else { return false };
        naming.shown = true;
        let field = ui.add_sized([width, 24.0], egui::TextEdit::singleline(&mut naming.text).char_limit(60));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "New name"));
        if !naming.begun {
            field.request_focus();
            naming.begun = true;
        } else if field.lost_focus() {
            let (text, dropped) = (naming.text.clone(), ui.input(|i| i.key_pressed(Key::Escape)));
            self.naming = None;
            match of {
                _ if dropped => {}
                Named::Scene(id) => self.project.rename_scene(id, &text),
                Named::Input(id) | Named::Sound(id) => self.project.rename_input(id, &text),
                Named::Filter(of, id) => self.project.rename_filter(of, id, &text),
            }
        }
        true
    }

    fn rename(&mut self, of: Named, name: &str) {
        self.naming = Some(Naming { of, text: name.into(), begun: false, shown: true });
    }
}

/// How large the picture of an input is, as far as that is known. The stage may be a little behind.
fn picture_size(input: &Input, canvas: Size, sizes: &HashMap<Id, Size>) -> Option<Size> {
    match &input.source {
        Source::Group(group) if !input.filters.iter().any(|f| f.on) => Some(group.size),
        Source::Scene { .. } if !input.filters.iter().any(|f| f.on) => sizes.get(&input.id).copied().or(Some(canvas)),
        _ => sizes.get(&input.id).copied(),
    }
}

/// The menu of something in the window: with the right mouse button, or with the menu key or Shift+F10
/// while it has the focus.
fn context_menu(ui: &Ui, response: &Response) -> Popup<'static> {
    let by_key = response.id.with("by key");
    let asked = response.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Menu) || i.consume_key(Modifiers::SHIFT, Key::F10));
    if asked || response.secondary_clicked() {
        ui.data_mut(|d| d.insert_temp(by_key, asked));
    }
    if ui.data(|d| d.get_temp(by_key)).unwrap_or(false) {
        // There is no pointer to show it at.
        Popup::menu(response).open_memory(asked.then_some(egui::SetOpenCommand::Bool(true)))
    } else {
        Popup::context_menu(response)
    }
}

/// A line that has to be seen.
fn strip(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let frame = Frame::new().fill(tone().panel).stroke(egui::Stroke::new(1.0, tone().warn)).corner_radius(look::corners()).inner_margin(Margin::symmetric(10, 5));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
            look::icon(ui.painter(), rect, Icon::Warning, tone().warn);
            contents(ui);
        });
    });
}

fn quiet(text: impl Into<String>) -> RichText {
    RichText::new(text).text_style(egui::TextStyle::Small).color(tone().dim)
}

/// One of the pictures of the window, or what is there while there is none.
fn show_picture(ui: &Ui, rect: egui::Rect, id: u64, there: bool) {
    round_picture(ui, rect, id, there, CornerRadius::ZERO);
}

fn round_picture(ui: &Ui, rect: egui::Rect, id: u64, there: bool, corners: CornerRadius) {
    let all = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    let shape = egui::epaint::RectShape::filled(rect, corners, if there { egui::Color32::WHITE } else { tone().sunk });
    ui.painter().add(if there { shape.with_texture(TextureId::User(id), all) } else { shape });
}

/// What there is to choose from. Looked up in the background: some devices take their time to answer.
#[derive(Default)]
struct Devices {
    found: Arc<Mutex<Arc<Found>>>,
    asked: Option<Instant>,
    /// Looked up once.
    backend: Arc<OnceLock<Arc<Backend>>>,
    looking: bool,
}

#[derive(Default)]
struct Found {
    displays: Vec<desk::Display>,
    windows: Vec<desk::Window>,
    /// Those whose sound can be heard.
    programs: Vec<desk::Window>,
    webcams: Vec<webcam::Device>,
    speakers: Vec<devices::Device>,
    microphones: Vec<devices::Device>,
    fonts: Vec<String>,
}

impl Found {
    /// What there is to listen to: devices that play, or those that record.
    fn heard(&self, plays: bool) -> &[devices::Device] {
        // macOS gives the sound of all programs, whichever device they play on.
        if !plays { &self.microphones } else if cfg!(target_os = "macos") { &[] } else { &self.speakers }
    }
}

impl Devices {
    /// The encoders, once they are found.
    fn backend(&mut self) -> Option<Arc<Backend>> {
        if !std::mem::replace(&mut self.looking, true) {
            let out = self.backend.clone();
            std::thread::spawn(move || _ = out.get_or_init(|| Arc::new(Backend::look())));
        }
        self.backend.get().cloned()
    }

    /// The same, and waits for it.
    fn backend_now(&self) -> Arc<Backend> {
        self.backend.get_or_init(|| Arc::new(Backend::look())).clone()
    }

    /// They may be others now.
    fn look_again(&mut self) {
        (self.backend, self.looking) = Default::default();
    }

    /// Those found last.
    fn known(&self) -> Arc<Found> {
        self.found.lock().unwrap().clone()
    }

    /// The same, and looks again if that was a while ago.
    fn found(&mut self) -> Arc<Found> {
        if self.asked.is_none_or(|at| at.elapsed() > Duration::from_secs(3)) {
            self.asked = Some(Instant::now());
            let out = self.found.clone();
            std::thread::spawn(move || {
                // These do not come and go.
                let fonts = out.lock().unwrap().fonts.clone();
                let found = Found {
                    displays: desk::displays(),
                    windows: desk::windows(),
                    programs: devices::programs(),
                    webcams: webcam::devices(),
                    speakers: devices::devices(devices::Kind::Desktop),
                    microphones: devices::devices(devices::Kind::Microphone),
                    fonts: if fonts.is_empty() { draw::fonts() } else { fonts },
                };
                *out.lock().unwrap() = Arc::new(found);
            });
        }
        self.known()
    }
}
