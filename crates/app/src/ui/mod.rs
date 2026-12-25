//! The window's contents. `Desk` holds what the user works on; each part of the window is a file here.

mod canvas;
mod outputs;
mod scenes;
mod settings;
mod sound;
mod sources;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{CornerRadius, Frame, Key, KeyboardShortcut, Margin, Modifiers, Panel, Popup, Response, RichText, TextureId, Ui};
use rusty_core::project::{History, Id, Project};
use rusty_win::gpu::Picture;
use rusty_win::{ask, desk, draw, sound as devices, webcam};

use crate::look::{self, BONE, ENAMEL, GLOW, Icon, LICHEN, PANEL, SUNK};
use crate::record::Recording;
use crate::settings::{Saver, Settings};
use crate::stage::{Studio, View};
use crate::stream::Broadcast;

/// The picture of the program, among those that the window shows; the others have the numbers of their
/// scenes, which begin at 1.
const PROGRAM: u64 = 0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Studio,
    Settings,
}

/// What a file is asked for.
enum Purpose {
    NewPicture,
    PictureOf(Id),
    Folder,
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
}

pub struct Desk {
    pub studio: Studio,
    pub project: Project,
    pub settings: Settings,
    /// The pictures that the window shows, by the numbers they have in it.
    pub pictures: HashMap<u64, Picture>,
    /// The project as it was after the last finished step, and as the studio and the disk know it.
    settled: Project,
    followed: Project,
    saved: (Project, Settings),
    changed: Option<Instant>,
    history: History,
    saver: Saver,
    window: isize,
    page: Page,
    chosen: Option<Id>,
    drag: Option<canvas::Drag>,
    /// The canvas or a source in the list has the focus: arrows and Delete are for what is chosen.
    focused: bool,
    /// When the two large buttons were pressed last.
    pressed: [Option<Instant>; 2],
    naming: Option<Naming>,
    devices: Devices,
    asking: Option<(Purpose, Receiver<PathBuf>)>,
    recording: Option<Recording>,
    broadcast: Option<Broadcast>,
    notices: Vec<String>,
    meters: HashMap<Id, sound::Meter>,
    troubles: (Instant, HashMap<Id, String>),
    /// Keys as they are typed. They are sealed and forgotten when their field or the settings are left.
    keys: HashMap<u64, String>,
    paces: HashMap<u64, outputs::Pace>,
    last_recording: Option<PathBuf>,
    /// How much the disk of the recordings still takes.
    room: Option<u64>,
    /// Streams that say goodbye.
    ending: Vec<std::thread::JoinHandle<()>>,
    view: View,
    closing: Closing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Closing {
    No,
    /// Something runs: the user is asked.
    Asked,
    Yes,
}

impl Desk {
    pub fn new(studio: Studio, project: Project, settings: Settings, home: PathBuf, window: isize, notices: Vec<String>) -> Self {
        desk::hide_from_capture(window, settings.hidden);
        Self {
            studio,
            pictures: HashMap::new(),
            settled: project.clone(),
            followed: project.clone(),
            saved: (project.clone(), settings.clone()),
            project,
            settings,
            changed: None,
            history: History::default(),
            saver: Saver::new(home),
            window,
            page: Page::Studio,
            chosen: None,
            drag: None,
            focused: false,
            pressed: [None; 2],
            naming: None,
            devices: Devices::default(),
            asking: None,
            recording: None,
            broadcast: None,
            notices,
            meters: HashMap::new(),
            troubles: (Instant::now(), HashMap::new()),
            keys: HashMap::new(),
            paces: HashMap::new(),
            last_recording: None,
            room: None,
            ending: Vec::new(),
            view: View::default(),
            closing: Closing::No,
        }
    }

    /// The user wants to close the window. Returns whether it may.
    pub fn close(&mut self) -> bool {
        if self.closing == Closing::No {
            self.closing = if self.busy() { Closing::Asked } else { Closing::Yes };
        }
        self.closing == Closing::Yes
    }

    pub fn closed(&self) -> bool {
        self.closing == Closing::Yes
    }

    /// While the window is minimized: what cannot wait until it is seen again.
    pub fn unseen(&mut self) {
        self.answered();
        self.watch_outputs();
        if self.changed.is_some_and(|at| at.elapsed() > Duration::from_secs(1)) {
            self.save();
        }
    }

    /// Something is recorded or streamed.
    pub fn busy(&self) -> bool {
        self.recording.is_some() || self.broadcast.is_some()
    }

    /// Draws the window and does what the user asks.
    pub fn show(&mut self, ui: &mut Ui) {
        self.view = self.studio.view();
        self.pictures.clear();
        self.pictures.extend(self.view.program.clone().map(|p| (PROGRAM, p)));
        self.pictures.extend(self.view.thumbs.iter().map(|(id, p)| (u64::from(*id), p.clone())));
        if self.troubles.0.elapsed() > Duration::from_millis(500) {
            self.troubles = (Instant::now(), self.studio.troubles());
            self.room = if self.recording.is_some() { ask::room(&self.settings.folder) } else { None };
        }
        self.answered();
        self.watch_outputs();
        if let Some(why) = self.saver.trouble() {
            self.notice(why);
        }
        self.shortcuts(ui.ctx());
        self.focused = false;
        let bare = Frame::new().fill(ENAMEL).inner_margin(Margin::symmetric(8, 4));
        Panel::top("header").frame(bare).show_separator_line(false).show(ui, |ui| self.header(ui));
        match self.page {
            Page::Studio => {
                Panel::bottom("bottom").frame(bare).show_separator_line(false).exact_size(176.0).show(ui, |ui| self.bottom(ui));
                self.notices(ui);
                Panel::left("scenes").frame(bare).show_separator_line(false).default_size(190.0).size_range(130.0..=340.0).show(ui, |ui| self.scenes(ui));
                Panel::right("sources").frame(bare).show_separator_line(false).default_size(290.0).size_range(240.0..=460.0).show(ui, |ui| self.sources(ui));
                egui::CentralPanel::default().frame(Frame::new().fill(ENAMEL).inner_margin(Margin::symmetric(0, 4))).show(ui, |ui| self.canvas(ui));
            }
            Page::Settings => {
                self.notices(ui);
                egui::CentralPanel::default().frame(bare).show(ui, |ui| self.settings_page(ui));
            }
        }
        if let Some(naming) = &mut self.naming
            && !std::mem::take(&mut naming.shown)
        {
            self.naming = None;
        }
        self.settle(ui.ctx());
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
            look::mark(ui.painter(), rect);
            ui.label(RichText::new("RustyObs").font(look::strong(17.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.page == Page::Settings {
                    if ui.button("Back to the studio").clicked() {
                        self.page = Page::Studio;
                        self.keep_keys();
                    }
                    return;
                }
                if look::icon_button(ui, Icon::Settings, "Settings").clicked() {
                    self.page = Page::Settings;
                }
                ui.add_space(8.0);
                if ui.add_enabled_ui(self.history.can_redo(), |ui| look::icon_button(ui, Icon::Redo, "Redo (Ctrl+Y)")).inner.clicked() {
                    self.travel(History::redo);
                }
                if ui.add_enabled_ui(self.history.can_undo(), |ui| look::icon_button(ui, Icon::Undo, "Undo (Ctrl+Z)")).inner.clicked() {
                    self.travel(History::undo);
                }
            });
        });
    }

    fn bottom(&mut self, ui: &mut Ui) {
        let rect = ui.available_rect_before_wrap();
        let wide = 400f32.min(rect.width() * 0.45);
        let (left, right) = rect.split_left_right_at_x(rect.right() - wide);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left.with_max_x(left.right() - 8.0)), |ui| look::plate().show(ui, |ui| self.sound(ui)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| look::plate().show(ui, |ui| self.outputs(ui)));
    }

    /// What went wrong, until the user has seen it, and what has to be decided.
    fn notices(&mut self, ui: &mut Ui) {
        let mut texts = self.notices.clone();
        texts.extend(self.view.trouble.clone());
        let known = self.notices.len();
        let frame = Frame::new().fill(ENAMEL).inner_margin(Margin::symmetric(8, 3));
        if self.closing == Closing::Asked {
            Panel::bottom("closing").frame(frame).show_separator_line(false).show(ui, |ui| {
                strip(ui, |ui| {
                    let what = match (self.recording.is_some(), self.broadcast.is_some()) {
                        (true, true) => "You are live and recording.",
                        (true, false) => "You are recording.",
                        _ => "You are live.",
                    };
                    ui.label(what);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Keep going").clicked() {
                            self.closing = Closing::No;
                        }
                        if ui.button("Stop and close").clicked() {
                            self.closing = Closing::Yes;
                        }
                    });
                });
            });
            // It ended while the question was open. If something went wrong, that has to be read first.
            if self.closing == Closing::Asked && !self.busy() {
                self.closing = if self.notices.is_empty() { Closing::Yes } else { Closing::No };
            }
        }
        if !texts.is_empty() {
            Panel::bottom("notices").frame(frame).show_separator_line(false).show(ui, |ui| {
                for (n, text) in texts.iter().enumerate() {
                    strip(ui, |ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if n < known && ui.button("Got it").clicked() {
                                self.notices.remove(n);
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(text).wrap());
                            });
                        });
                    });
                }
            });
        }
    }

    fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notices.contains(&text) {
            self.notices.push(text);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // What is typed, or meant for an open menu, is not for here.
        if ctx.text_edit_focused() || self.naming.is_some() || Popup::is_any_open(ctx) {
            return;
        }
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)));
        if pressed(Modifiers::CTRL, Key::Y) || pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Z) {
            self.travel(History::redo);
        } else if pressed(Modifiers::CTRL, Key::Z) {
            self.travel(History::undo);
        }
        // Another button or slider has a use of its own for these keys.
        if !self.focused && ctx.memory(|m| m.focused()).is_some() {
            return;
        }
        let Some(id) = self.chosen.filter(|_| self.page == Page::Studio) else { return };
        let Some(layer) = self.project.layer(id) else { return };
        if pressed(Modifiers::NONE, Key::Escape) {
            self.chosen = None;
        }
        if layer.locked {
            return;
        }
        if pressed(Modifiers::NONE, Key::Delete) {
            self.remove_layer(id);
            return;
        }
        let way = |back: Key, forth: Key| {
            [(Modifiers::SHIFT, 10.0), (Modifiers::NONE, 1.0)].map(|(held, far)| far * (f32::from(pressed(held, forth)) - f32::from(pressed(held, back)))).iter().sum::<f32>()
        };
        let (dx, dy) = (way(Key::ArrowLeft, Key::ArrowRight), way(Key::ArrowUp, Key::ArrowDown));
        if let Some(layer) = self.project.layer_mut(id) {
            layer.place.x += dx;
            layer.place.y += dy;
        }
    }

    fn remove_layer(&mut self, id: Id) {
        self.project.remove_layer(id);
        self.chosen = self.chosen.filter(|c| *c != id);
    }

    /// Undo or redo.
    fn travel(&mut self, how: fn(&mut History, &mut Project, bool)) {
        // What was changed just now is a step of its own.
        self.step();
        how(&mut self.history, &mut self.project, self.recording.is_some() || self.broadcast.is_some());
        self.settled = self.project.clone();
        self.drag = None;
    }

    /// Makes what changed since the last step one that can be undone.
    fn step(&mut self) {
        if self.project == self.settled {
            return;
        }
        let mut before = std::mem::replace(&mut self.settled, self.project.clone());
        // The scene that is on and how loud something is are not steps.
        if before.scenes.iter().any(|s| s.id == self.project.current) {
            before.current = self.project.current;
        }
        for input in &mut before.inputs {
            if let Some(now) = self.project.input(input.id) {
                (input.volume, input.muted) = (now.volume, now.muted);
            }
        }
        if before != self.project {
            self.history.push(before);
        }
    }

    /// Passes on what changed: to the studio at once, to the steps that can be undone when the hand is
    /// off the mouse and the keys, and to the disk a little later.
    fn settle(&mut self, ctx: &egui::Context) {
        // A menu closes by itself at a click, but not when something in it was chosen with a key.
        let chosen = self.project != self.followed || self.settings != self.saved.1 || self.naming.is_some() || self.asking.is_some();
        if chosen && ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)) {
            Popup::close_all(ctx);
        }
        if self.project != self.followed {
            self.studio.follow(&self.project);
            self.followed = self.project.clone();
            self.changed = Some(Instant::now());
        }
        if self.settings != self.saved.1 && self.changed.is_none() {
            self.changed = Some(Instant::now());
        }
        if !self.busy() {
            self.studio.set_fps(self.settings.fps);
        }
        if !ctx.input(|i| i.pointer.any_down() || !i.keys_down.is_empty()) && !ctx.text_edit_focused() {
            self.step();
        }
        if self.project.layer(self.chosen.unwrap_or(0)).is_none() {
            self.chosen = None;
        }
        if self.changed.is_some_and(|at| at.elapsed() > Duration::from_secs(1)) {
            self.save();
        }
    }

    pub fn save(&mut self) {
        self.changed = None;
        let now = (self.project.clone(), self.settings.clone());
        if now != self.saved {
            self.saver.save(&now.0, &now.1);
            self.saved = now;
        }
    }

    /// Ends everything that runs, and waits for it.
    pub fn finish(&mut self) {
        self.keep_keys();
        self.save();
        if let Some(recording) = &self.recording {
            recording.stop();
        }
        self.broadcast = None;
        self.recording = None;
        for one in self.ending.drain(..) {
            _ = one.join();
        }
    }

    fn ask(&mut self, purpose: Purpose) {
        let what = match purpose {
            Purpose::Folder => ask::What::Folder,
            Purpose::NewPicture | Purpose::PictureOf(_) => ask::What::File("Pictures", "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.tif;*.tiff"),
        };
        if self.asking.is_none() {
            self.asking = Some((purpose, ask::ask(self.window, what)));
        }
    }

    fn answered(&mut self) {
        let Some((_, answer)) = &self.asking else { return };
        let path = match answer.try_recv() {
            Ok(path) => Some(path),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let purpose = self.asking.take().map(|(purpose, _)| purpose);
        match (purpose, path) {
            (Some(Purpose::Folder), Some(path)) => self.settings.folder = path,
            (Some(Purpose::NewPicture), Some(path)) => self.add_picture(path),
            (Some(Purpose::PictureOf(id)), Some(path)) => self.change_picture(id, path),
            _ => {}
        }
    }

    /// Files that were dropped on the window.
    pub fn dropped(&mut self, file: PathBuf) {
        if draw::picture_size(&file).is_ok() {
            self.add_picture(file);
        } else {
            self.notice(format!("{} is not a picture that Windows can read.", file.display()));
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
                Named::Input(id) => self.project.rename_input(id, &text),
            }
        }
        true
    }

    fn rename(&mut self, of: Named, name: &str) {
        self.naming = Some(Naming { of, text: name.into(), begun: false, shown: true });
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
    let frame = Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0, GLOW)).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(10, 5));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
            look::icon(ui.painter(), rect, Icon::Warning, GLOW);
            contents(ui);
        });
    });
}

/// The title of a part of the window, and what can be added to it.
fn title(ui: &mut Ui, text: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).font(look::strong(15.0)).color(BONE));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

fn quiet(text: impl Into<String>) -> RichText {
    RichText::new(text).text_style(egui::TextStyle::Small).color(LICHEN)
}

/// Where a picture of the window is drawn while there is none.
fn show_picture(ui: &Ui, rect: egui::Rect, id: u64, there: bool) {
    if there {
        let all = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(TextureId::User(id), rect, all, egui::Color32::WHITE);
    } else {
        ui.painter().rect_filled(rect, 0, SUNK);
    }
}

/// What there is to choose from. Looked up in the background: some devices take their time to answer.
#[derive(Default)]
struct Devices {
    found: Arc<Mutex<Arc<Found>>>,
    asked: Option<Instant>,
}

#[derive(Default)]
struct Found {
    displays: Vec<desk::Display>,
    windows: Vec<desk::Window>,
    webcams: Vec<webcam::Device>,
    speakers: Vec<devices::Device>,
    microphones: Vec<devices::Device>,
    fonts: Vec<String>,
}

impl Devices {
    /// Those found last, and looks again if that was a while ago.
    fn found(&mut self) -> Arc<Found> {
        if self.asked.is_none_or(|at| at.elapsed() > Duration::from_secs(3)) {
            self.asked = Some(Instant::now());
            let out = self.found.clone();
            std::thread::spawn(move || {
                let fonts = out.lock().unwrap().fonts.clone();
                let found = Found {
                    displays: desk::displays(),
                    windows: desk::windows(),
                    webcams: webcam::devices(),
                    speakers: devices::devices(devices::Kind::Desktop),
                    microphones: devices::devices(devices::Kind::Microphone),
                    fonts: if fonts.is_empty() { draw::fonts() } else { fonts },
                };
                *out.lock().unwrap() = Arc::new(found);
            });
        }
        self.found.lock().unwrap().clone()
    }
}
