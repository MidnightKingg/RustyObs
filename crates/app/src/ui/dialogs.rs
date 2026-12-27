//! What is in front of the window: questions, adding a source, its place in numbers, and what Umbercast is.

use egui::{Button, DragValue, Id as Key, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, pos2, vec2};
use umbercast_core::geometry::Rect as Room;
use umbercast_core::group::Group;
use umbercast_core::project::{Id, Input, Layer, Source, Text};
use umbercast_win::draw;

use super::audio::Sounds;
use super::docks::hint;
use super::filters::Sieves;
use super::import::{Arrival, Moving, Told};
use super::pages::{PageDock, Typed};
use super::properties::Properties;
use super::settings::Sheet;
use super::sources::{field, icon_of};
use super::studio::Setting;
use super::{Desk, INPUTS, quiet, show_picture};
use crate::library::Shelf;
use crate::look::{self, tone};
use crate::settings::LiveDelay;

#[derive(Default)]
pub(super) struct Dialogs {
    pub sheet: Option<Sheet>,
    pub question: Option<Question>,
    /// Why the answer to the question cannot be taken.
    pub wrong: Option<String>,
    pub sure: Option<Sure>,
    pub about: bool,
    pub adding: Option<Adding>,
    pub properties: Option<Properties>,
    pub transform: Option<Placing>,
    pub filters: Option<Sieves>,
    pub transition: Option<Setting>,
    /// The advanced audio properties.
    pub sounds: Option<Sounds>,
    /// The web page that is clicked and written in.
    pub interact: Option<Id>,
    /// The address in the properties of a web page, while they are open.
    pub typed: Typed,
    /// The ID of an app at a platform, in the settings.
    pub setup: Option<super::chat::Setup>,
    /// What of an OBS is imported.
    pub moving: Option<Moving>,
    /// About what was imported.
    pub told: Option<Told>,
    pub missing: Option<super::missing::Missing>,
    /// Scenes from a file that open something.
    pub arrival: Option<Arrival>,
    /// The web pages in docks, while they are edited.
    pub page_docks: Option<Vec<PageDock>>,
    /// What the virtual camera shows.
    pub camera: bool,
    /// The server for programs that control Umbercast.
    pub remote: Option<super::remote::Serving>,
    pub timers: bool,
    pub switcher: bool,
    /// About a newer version.
    pub update: Option<super::updates::Update>,
    /// The plugins, while they are set.
    pub plugins: Option<LiveDelay>,
    pub news: bool,
    /// The log or the report that is read.
    pub log: Option<super::logs::Reading>,
}

impl Dialogs {
    /// Whether keys are meant for one of them.
    pub fn in_front(&self) -> bool {
        self.sheet.is_some() || self.question.is_some() || self.sure.is_some() || self.about || self.missing.as_ref().is_some_and(|m| m.open) || self.adding.is_some() || self.properties.is_some() || self.transform.is_some() || self.filters.is_some() || self.transition.is_some() || self.sounds.is_some() || self.interact.is_some() || self.page_docks.is_some() || self.moving.is_some() || self.told.is_some() || self.arrival.is_some() || self.camera || self.remote.is_some() || self.timers || self.switcher || self.update.is_some() || self.plugins.is_some() || self.news || self.log.is_some()
    }

    /// Closes those about something in the scenes: they are other ones now.
    pub fn leave_scenes(&mut self) {
        (self.adding, self.properties, self.transform, self.filters, self.transition, self.interact) = Default::default();
    }
}

/// About a profile or a scene collection.
#[derive(Clone)]
pub(super) struct Question {
    pub shelf: Shelf,
    pub act: Act,
    pub name: String,
    pub begun: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Act {
    New,
    Duplicate,
    Rename,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Sure {
    Close,
    StartStream,
    StopStream,
    StopRecording,
    RemoveScene(Id),
    /// Those that are chosen.
    RemoveSources,
}

/// A source that is about to be added.
pub(super) struct Adding {
    /// One of the kind.
    kind: Source,
    name: String,
    /// Not a new one, but one there already is; of scenes, the one that is shown.
    old: Option<Id>,
    visible: bool,
}

/// A layer whose place is edited, and how it was.
pub(super) struct Placing {
    layer: Id,
    was: Layer,
}

fn kinds() -> Vec<Source> {
    vec![
        Source::Program { program: String::new(), title: String::new() },
        Source::Microphone { device: None },
        Source::Desktop { device: None },
        Source::Browser(Default::default()),
        Source::Color { rgb: [0x5C, 0x8B, 0xFF], seen: 1.0 },
        Source::Display { device: String::new(), cursor: true },
        Source::Game(Default::default()),
        Source::Picture { file: Default::default() },
        Source::Slides(Default::default()),
        Source::Media(Default::default()),
        Source::Text(Text::default()),
        Source::Webcam { device: String::new(), off: false, mode: None },
        Source::Window { program: String::new(), title: String::new(), cursor: true },
        Source::Scene { scene: 0 },
        Source::Group(Group { size: (1, 1), layers: Vec::new() }),
    ]
}

/// A window in front of everything, with the rest behind a veil. Returns whether Escape was pressed.
pub(super) fn modal(ui: &Ui, title: &str, width: f32, contents: impl FnOnce(&mut Ui)) -> bool {
    bare_modal(ui, title, 16, |ui| {
        ui.set_width(width.min(ui.ctx().content_rect().width() - 56.0));
        ui.label(RichText::new(title).font(look::strong(15.0)));
        ui.add_space(6.0);
        // In a low window, or with everything enlarged, the buttons at the end have to be reached.
        let room = ui.ctx().content_rect().height() - 90.0;
        if room < 600.0 { egui::ScrollArea::vertical().max_height(room).show(ui, contents).inner } else { contents(ui) }
    })
}

/// The same without its name in it. `margin`: around what it has.
pub(super) fn bare_modal(ui: &Ui, title: &str, margin: i8, contents: impl FnOnce(&mut Ui)) -> bool {
    let frame = egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(margin));
    let shown = egui::Modal::new(Key::unique(title)).frame(frame).show(ui.ctx(), contents);
    // Beside it nothing happens: a click there should not throw away what was entered.
    shown.is_top_modal && !shown.any_popup_open && ui.input(|i| i.key_pressed(egui::Key::Escape))
}

/// Buttons at the right end of a line. The first one is the usual answer. Returns the one that was pressed.
pub(super) fn answers(ui: &mut Ui, can: bool, names: &[&str]) -> Option<usize> {
    let mut pressed = None;
    ui.add_space(6.0);
    // As high as they are: a window around them should not be higher.
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        for (n, name) in names.iter().enumerate().rev() {
            let mut button = Button::new(*name).min_size(vec2(82.0, 26.0));
            if n == 0 {
                button = button.fill(tone().select);
            }
            if ui.add_enabled(can || n > 0, button).clicked() {
                pressed = Some(n);
            }
        }
    });
    pressed
}

impl Desk {
    pub(super) fn show_dialogs(&mut self, ui: &mut Ui) {
        self.show_properties(ui);
        self.show_transform(ui);
        self.show_filters(ui);
        self.show_transition(ui);
        self.show_sounds(ui);
        self.show_interact(ui);
        self.show_adding(ui);
        self.show_page_docks(ui);
        self.camera_dialog(ui);
        self.remote_dialog(ui);
        self.timers_dialog(ui);
        self.switcher_dialog(ui);
        self.plugins_dialog(ui);
        self.news_dialog(ui);
        self.log_dialog(ui);
        self.show_sheet(ui);
        self.show_question(ui);
        self.show_sure(ui);
        self.show_moving(ui);
        self.show_told(ui);
        self.missing_dialog(ui);
        self.show_arrival(ui);
        self.show_update(ui);
        if self.dialogs.about && modal(ui, "About Umbercast", 420.0, |ui| self.about(ui)) {
            self.dialogs.about = false;
        }
    }

    fn show_question(&mut self, ui: &mut Ui) {
        let Some(mut question) = self.dialogs.question.clone() else { return };
        let one = question.shelf.one();
        let (title, button) = match question.act {
            Act::New => (format!("New {one}"), "Create"),
            Act::Duplicate => (format!("Duplicate {one}"), "Duplicate"),
            Act::Rename => (format!("Rename {one}"), "Rename"),
            Act::Remove => (format!("Remove {one}"), "Remove"),
        };
        let mut answer = None;
        let left = modal(ui, &title, 360.0, |ui| {
            if question.act == Act::Remove {
                ui.label(format!("\"{}\" will be deleted. This cannot be undone.", question.name));
            } else {
                let label = ui.label(quiet("Name"));
                let typed = ui.add(TextEdit::singleline(&mut question.name).desired_width(f32::INFINITY).char_limit(80)).labelled_by(label.id);
                if !std::mem::replace(&mut question.begun, true) {
                    typed.request_focus();
                } else if typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    answer = Some(0);
                }
            }
            if let Some(wrong) = &self.dialogs.wrong {
                ui.colored_label(tone().warn, wrong);
            }
            answer = answer.or(answers(ui, !question.name.trim().is_empty(), &[button, "Cancel"]));
        });
        self.dialogs.question = Some(question.clone());
        if left || answer == Some(1) {
            (self.dialogs.question, self.dialogs.wrong) = (None, None);
        } else if answer == Some(0) {
            self.dialogs.wrong = self.arrange(&question).err();
            if self.dialogs.wrong.is_none() {
                self.dialogs.question = None;
            }
        }
    }

    fn show_sure(&mut self, ui: &mut Ui) {
        let Some(sure) = self.dialogs.sure else { return };
        // What it is about can be over by itself.
        let live = self.broadcast.is_some();
        if sure == Sure::StartStream && live || sure == Sure::StopStream && !live || sure == Sure::StopRecording && self.recording.is_none() {
            self.dialogs.sure = None;
            return;
        }
        if sure == Sure::Close && !self.busy() {
            self.dialogs.sure = None;
            // Why it ended should be read first.
            self.closed = self.notices.is_empty();
            return;
        }
        let named = |id: Id| self.project.scenes.iter().find(|s| s.id == id).map_or(String::new(), |s| format!("\"{}\" and what is in it will be removed. Sources that are in other scenes too stay there.", s.name));
        let gone = self.removable();
        if matches!(sure, Sure::RemoveScene(id) if named(id).is_empty()) || sure == Sure::RemoveSources && gone.is_empty() {
            self.dialogs.sure = None;
            return;
        }
        let these = match &gone[..] {
            [one] => format!("\"{}\" will be removed from this scene.", self.project.layer(*one).and_then(|l| self.project.input(l.input)).map_or("It", |i| &i.name)),
            all => format!("{} sources will be removed from this scene.", all.len()),
        };
        let running: String = [
            (self.broadcast.is_some(), "The stream ends on all platforms. "),
            (self.recording.is_some(), "The recording ends, and is saved. "),
            (self.replay.is_some(), "The replay buffer ends, and what was not saved of it is lost."),
        ].iter().filter(|(on, _)| *on).map(|(_, text)| *text).collect();
        let (title, text, names) = match sure {
            Sure::Close => ("Exit Umbercast?", running.as_str(), ["Stop and Exit", "Keep Going"]),
            Sure::StartStream => ("Go live?", "Your viewers will see and hear what is in the program from now on.", ["Yes, Go Live", "Cancel"]),
            Sure::StopStream => ("End the stream?", "It ends on all platforms.", ["Yes, End It", "Keep Going"]),
            Sure::StopRecording => ("Stop Recording?", "What was recorded up to now is saved.", ["Stop Recording", "Keep Going"]),
            Sure::RemoveScene(id) => ("Remove Scene?", &*named(id), ["Remove", "Cancel"]),
            Sure::RemoveSources => ("Remove Source?", these.as_str(), ["Remove", "Cancel"]),
        };
        let mut answer = None;
        let left = modal(ui, title, 380.0, |ui| {
            ui.label(text);
            answer = answers(ui, true, &names);
        });
        if left || answer.is_some() {
            self.dialogs.sure = None;
        }
        if answer == Some(0) {
            match sure {
                Sure::Close => self.closed = true,
                Sure::StartStream => self.go_live(),
                Sure::StopStream => self.leave_stream(),
                Sure::StopRecording => self.recording.iter().for_each(crate::record::Recording::stop),
                Sure::RemoveScene(id) => self.project.remove_scene(id),
                Sure::RemoveSources => gone.into_iter().for_each(|id| self.remove_layer(id)),
            }
        }
    }

    fn about(&mut self, ui: &mut Ui) {
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            look::mark(ui.painter(), rect);
            ui.vertical(|ui| {
                ui.label(format!("Umbercast {}", env!("CARGO_PKG_VERSION")));
                ui.label("Free software under the GNU General Public License, version 3. It comes with no warranty.");
                ui.label("It is not connected to OBS Studio or the OBS Project.");
                ui.horizontal(|ui| {
                    for (name, page) in [("Source code", env!("CARGO_PKG_REPOSITORY")), ("Leave a tip", look::TIP)] {
                        if ui.link(name).on_hover_text(page).clicked() {
                            self.accounts.browse(page);
                        }
                    }
                });
            });
        });
        if answers(ui, true, &["Close"]).is_some() {
            self.dialogs.about = false;
        }
    }

    pub(super) fn add_source(&mut self) {
        let kind = Source::Display { device: String::new(), cursor: true };
        self.dialogs.adding = Some(Adding { name: String::new(), kind, old: None, visible: true });
    }

    fn show_adding(&mut self, ui: &mut Ui) {
        let Some(mut adding) = self.dialogs.adding.take() else { return };
        // They are looked up now, so that they are there when one is chosen.
        self.devices.found();
        let scenes = matches!(adding.kind, Source::Scene { .. });
        let mut same: Vec<(Id, String)> = self.project.inputs.iter().filter(|i| !i.global && i.source.label() == adding.kind.label() && self.project.can_show(&i.source)).map(|i| (i.id, i.name.clone())).collect();
        if scenes {
            same = self.project.scenes.iter().filter(|s| self.project.can_hold(s.id)).map(|s| (s.id, s.name.clone())).collect();
        }
        let mut answer = None;
        let left = modal(ui, "Add Source", 620.0, |ui| {
            let room = ui.available_rect_before_wrap();
            let high = 8.0 + 28.0 * kinds().len() as f32;
            let (left, right) = (room.with_max_x(room.left() + 216.0).with_max_y(room.top() + high), room.with_min_x(room.left() + 228.0).with_max_y(room.top() + high));
            ui.allocate_rect(room.with_max_y(left.bottom()), Sense::hover());
            ui.painter().rect_filled(left, look::corners(), tone().sunk);
            ui.scope_builder(egui::UiBuilder::new().max_rect(left.shrink(4.0)), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for kind in kinds() {
                    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                    let on = kind.label() == adding.kind.label();
                    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, kind.label()));
                    if on || response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect, look::corners(), if on { tone().select } else { tone().raised });
                    }
                    look::icon(ui.painter(), Rect::from_center_size(rect.left_center() + vec2(15.0, 0.0), vec2(16.0, 16.0)), icon_of(&kind), tone().text);
                    look::short_text(ui.painter(), rect.left_center() + vec2(30.0, 0.0), rect.width() - 34.0, kind.label(), look::plain(13.0), tone().text);
                    if response.double_clicked() {
                        answer = Some(0);
                    }
                    if response.clicked() && !on {
                        (adding.kind, adding.old) = (kind, None);
                    }
                }
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
                if scenes {
                    ui.label("Which scene to show in this one");
                } else {
                    let new = ui.radio(adding.old.is_none(), "Create new");
                    if new.clicked() {
                        adding.old = None;
                    }
                    let typed = ui.add_enabled(adding.old.is_none(), TextEdit::singleline(&mut adding.name).hint_text(adding.kind.label()).desired_width(f32::INFINITY).char_limit(60)).labelled_by(new.id);
                    if typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        answer = Some(0);
                    }
                    ui.add_space(6.0);
                    ui.label("Add one there already is");
                }
                let list = ui.available_rect_before_wrap().with_max_y(right.bottom());
                ui.painter().rect_filled(list, look::corners(), tone().sunk);
                if same.is_empty() {
                    hint(ui, list, if scenes { "There is no other scene that can be in this one." } else { "Sources of this kind that are in your scenes show up here." });
                }
                ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(4.0)), |ui| {
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (id, name) in &same {
                                let on = adding.old == Some(*id);
                                let (rect, response) = ui.allocate_exact_size(vec2(116.0, 88.0), Sense::click());
                                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, format!("Existing {name}")));
                                ui.painter().rect_filled(rect, look::corners(), if on { tone().select } else if response.hovered() { tone().raised } else { tone().panel });
                                let room = Rect::from_min_max(rect.min + vec2(4.0, 4.0), pos2(rect.right() - 4.0, rect.bottom() - 22.0));
                                match self.project.input(*id) {
                                    Some(input) => self.input_picture(ui, input, room),
                                    None => self.scene_picture(ui, *id, room),
                                }
                                look::short_text(ui.painter(), pos2(rect.left() + 5.0, rect.bottom() - 11.0), rect.width() - 10.0, name, look::plain(12.0), tone().text);
                                if response.clicked() {
                                    adding.old = Some(*id);
                                }
                                if response.double_clicked() {
                                    answer = Some(0);
                                }
                            }
                        });
                    });
                });
            });
            ui.add_space(4.0);
            ui.checkbox(&mut adding.visible, "Make source visible");
            answer = answer.or(answers(ui, !scenes || adding.old.is_some(), &["Add", "Cancel"]));
        });
        let nothing = adding.old.is_none() && matches!(adding.kind, Source::Scene { .. });
        match answer {
            Some(0) if !nothing => self.added(&adding),
            Some(0) => self.dialogs.adding = Some(adding),
            _ if left || answer.is_some() => {}
            _ => self.dialogs.adding = Some(adding),
        }
    }

    /// The picture of an input, or its icon.
    pub(super) fn input_picture(&self, ui: &Ui, input: &Input, room: Rect) {
        ui.painter().rect_filled(room, 0, egui::Color32::BLACK);
        let id = INPUTS + u64::from(input.id);
        if let Some(size) = self.view.sizes.get(&input.id) {
            let fits = Room::new(room.left(), room.top(), room.width(), room.height()).fitting(size.0 as f32, size.1 as f32);
            show_picture(ui, Rect::from_min_size(pos2(fits.x, fits.y), vec2(fits.w, fits.h)), id, true);
        } else if self.view.inputs.contains_key(&input.id) {
            // A colour that filters changed.
            show_picture(ui, room, id, true);
        } else if let Source::Color { rgb: [r, g, b], seen } = input.source {
            ui.painter().rect_filled(room, 0, egui::Color32::from_rgb(r, g, b).gamma_multiply(seen));
        } else {
            look::icon(ui.painter(), room, icon_of(&input.source), tone().dim);
        }
    }

    fn added(&mut self, adding: &Adding) {
        let whole = self.project.whole();
        if let Source::Scene { .. } = adding.kind {
            let Some(scene) = adding.old.filter(|id| self.project.can_hold(*id)) else { return };
            let source = Source::Scene { scene };
            let there = self.project.inputs.iter().find(|i| i.source == source).map(|i| i.id);
            let name = self.project.scenes.iter().find(|s| s.id == scene).map(|s| s.name.clone()).unwrap_or_default();
            let id = match there {
                Some(input) => self.project.show_input(input, whole),
                None => self.project.add_input(source, whole),
            };
            let input = self.project.layer(id).map_or(0, |l| l.input);
            if there.is_none() {
                self.project.rename_input(input, &name);
            }
            self.choose(Some(id));
        } else if let Some(old) = adding.old {
            let place = self.project.all_layers().find(|l| l.input == old).map(|l| l.place);
            let id = self.project.show_input(old, place.unwrap_or(whole));
            self.choose(Some(id));
        } else if let Source::Group(_) = adding.kind {
            let id = self.project.make_group(&[]);
            let input = self.project.layer(id).map_or(0, |l| l.input);
            self.project.rename_input(input, &adding.name);
            self.choose(Some(id));
        } else {
            let (source, place) = self.ready(&adding.kind);
            let id = self.project.add_input(source, place);
            let input = self.project.layer(id).map_or(0, |l| l.input);
            self.project.rename_input(input, &adding.name);
            self.choose(Some(id));
            self.open_properties(input);
            self.dialogs.properties.iter_mut().for_each(|p| p.new = Some(id));
        }
        if let Some(layer) = self.chosen.and_then(|id| self.project.layer_mut(id)) {
            layer.visible = adding.visible;
        }
    }

    /// A new one of this kind with what suits most, and where it goes.
    fn ready(&mut self, kind: &Source) -> (Source, Room) {
        let found = self.devices.found();
        let whole = self.project.whole();
        let first = |list: &[umbercast_win::webcam::Device]| list.first().map(|d| d.id.clone()).unwrap_or_default();
        match kind {
            Source::Display { cursor, .. } => {
                // Not from the list: it may not be there yet.
                let device = umbercast_win::desk::displays().into_iter().find(|d| d.primary).map(|d| d.device).unwrap_or_default();
                (Source::Display { device, cursor: *cursor }, whole)
            }
            Source::Window { cursor, .. } => {
                let (program, title) = found.windows.first().map(|w| (w.program.clone(), w.title.clone())).unwrap_or_default();
                (Source::Window { program, title, cursor: *cursor }, whole)
            }
            Source::Program { .. } => {
                let (program, title) = found.programs.first().map(|w| (w.program.clone(), w.title.clone())).unwrap_or_default();
                (Source::Program { program, title }, whole)
            }
            Source::Webcam { .. } => {
                let (w, h) = (whole.w / 3.0, whole.h / 3.0);
                (Source::Webcam { device: first(&found.webcams), off: false, mode: None }, Room::new(whole.w - w, whole.h - h, w, h))
            }
            Source::Text(text) => {
                let place = draw::text_size(text).map_or(whole, |size| self.as_large(size));
                (kind.clone(), place)
            }
            Source::Browser(page) => (kind.clone(), self.as_large(page.size)),
            _ => (kind.clone(), whole),
        }
    }

    /// In the middle, as large as it is, or as fits.
    pub(super) fn as_large(&self, size: umbercast_core::project::Size) -> Room {
        let (whole, w, h) = (self.project.whole(), size.0 as f32, size.1 as f32);
        if w > whole.w || h > whole.h { whole.fitting(w, h) } else { Room::around(whole.centre(), w, h) }
    }

    pub(super) fn edit_transform(&mut self, id: Id) {
        self.dialogs.transform = self.project.layer(id).map(|l| Placing { layer: id, was: l.clone() });
    }

    fn show_transform(&mut self, ui: &mut Ui) {
        let Some(placing) = self.dialogs.transform.take() else { return };
        let Some(mut layer) = self.project.layer(placing.layer).cloned() else { return };
        let Some(name) = self.project.input(layer.input).map(|i| i.name.clone()) else { return };
        let size = self.size_of(&layer);
        let (mut open, mut answer) = (true, None);
        window(ui, &format!("Edit Transform for \"{name}\""), "transform", 330.0).open(&mut open).show(ui.ctx(), |ui| {
            ui.add_enabled_ui(!layer.locked, |ui| transform(ui, &mut layer, size));
            answer = answers(ui, true, &["Close", "Reset"]);
        });
        if let Some(old) = self.project.layer_mut(placing.layer) {
            *old = if answer == Some(1) { placing.was.clone() } else { layer };
        }
        if open && answer != Some(0) && !leaves(ui) {
            self.dialogs.transform = Some(placing);
        }
    }
}

/// A window that leaves what is behind it as it is.
pub(super) fn window(ui: &Ui, title: &str, id: &str, width: f32) -> egui::Window<'static> {
    let whole = ui.ctx().content_rect();
    egui::Window::new(title.to_owned()).id(Key::unique(id)).collapsible(false).resizable(false).default_width(width).default_pos(pos2(whole.right() - width - 60.0, whole.top() + 60.0))
}

/// Escape was pressed, and nothing else has a use for it.
pub(super) fn leaves(ui: &Ui) -> bool {
    !egui::Popup::is_any_open(ui.ctx()) && !ui.ctx().text_edit_focused() && ui.input(|i| i.key_pressed(egui::Key::Escape))
}

fn transform(ui: &mut Ui, layer: &mut Layer, size: Option<umbercast_core::project::Size>) {
    let number = |ui: &mut Ui, value: &mut f32, name: &str, least: f32| ui.add(DragValue::new(value).range(least..=99_999.0).speed(1.0).max_decimals(1).prefix(format!("{name}  ")));
    field(ui, "Position", |ui| {
        let first = number(ui, &mut layer.place.x, "X", -99_999.0);
        number(ui, &mut layer.place.y, "Y", -99_999.0);
        first
    });
    field(ui, "Size", |ui| {
        let first = number(ui, &mut layer.place.w, "W", 1.0);
        number(ui, &mut layer.place.h, "H", 1.0);
        first
    });
    field(ui, "Rotation", |ui| ui.add(DragValue::new(&mut layer.degrees).range(-360.0..=360.0).speed(1.0).max_decimals(1).suffix("°")));
    let mut seen = layer.opacity * 100.0;
    if field(ui, "Opacity", |ui| ui.add(egui::Slider::new(&mut seen, 0.0..=100.0).suffix("%").max_decimals(0))).changed() {
        layer.opacity = (seen / 100.0).clamp(0.0, 1.0);
    }
    let Some(size) = size else { return };
    field(ui, "Flip", |ui| {
        let first = ui.checkbox(&mut layer.flip.0, "Horizontal");
        ui.checkbox(&mut layer.flip.1, "Vertical");
        first
    });
    field(ui, "Shape", |ui| ui.checkbox(&mut layer.stretch, "Stretch to the size above"));
    let cut = |ui: &mut Ui, value: &mut u32, name: &str, most: u32| {
        // A picture that is smaller for a moment does not change what was set.
        ui.add(DragValue::new(value).range(0..=most.saturating_sub(1)).clamp_existing_to_range(false).speed(1.0).prefix(format!("{name}  ")))
    };
    let was = layer.crop;
    field(ui, "Crop", |ui| {
        let first = cut(ui, &mut layer.crop.left, "Left", size.0.saturating_sub(was.right));
        cut(ui, &mut layer.crop.right, "Right", size.0.saturating_sub(was.left));
        first
    });
    field(ui, "", |ui| {
        let first = cut(ui, &mut layer.crop.top, "Top", size.1.saturating_sub(was.bottom));
        cut(ui, &mut layer.crop.bottom, "Bottom", size.1.saturating_sub(was.top));
        first
    });
    ui.label(quiet("In the preview: Shift lets the shape go, Alt crops, Ctrl does not snap."));
}
