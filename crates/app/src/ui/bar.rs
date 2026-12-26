//! The bar below the preview: what is needed most of the source that is chosen, without opening its properties.

use egui::{ComboBox, DragValue, Label, Rect, Sense, TextEdit, Ui, vec2};
use umbercast_core::keys::Act;
use umbercast_core::mix::decibels;
use umbercast_core::project::{Game, Input, Pick, Source};

use super::menus::Change;
use super::properties::{color_and_opacity, device_list, window_label, window_list};
use super::settings::Page;
use super::sound::shown;
use super::{Desk, Found, Purpose, quiet};
use crate::look::{self, Icon, tone};

/// The bar is narrow below this: its buttons have no words then.
const NARROW: f32 = 640.0;

/// A list as wide as fits, but not wider than it can be read.
fn list(ui: &mut Ui, name: &str, mine: &str, beside: f32, rows: impl FnOnce(&mut Ui)) {
    let width = (ui.available_width() - beside).clamp(90.0, 380.0);
    ui.scope(|ui| {
        // Or a long name makes it wider.
        ui.set_max_width(width);
        ComboBox::from_id_salt(name).width(width).selected_text(mine).truncate().show_ui(ui, rows).response.on_hover_text(name);
    });
}

impl Desk {
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        let room = ui.max_rect();
        ui.painter().rect_filled(room, 4, tone().panel);
        ui.set_clip_rect(room.intersect(ui.clip_rect()));
        ui.add_space(8.0);
        let chosen = self.chosen.and_then(|id| self.project.layer(id)).and_then(|l| self.project.input(l.input)).cloned();
        let Some(input) = chosen else {
            self.bar_for = None;
            ui.label(quiet("No source selected"));
            return;
        };
        let trouble = self.troubles.1.get(&input.id).filter(|why| !why.is_empty()).cloned();
        let ink = if trouble.is_some() { tone().warn } else { tone().dim };
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
        look::icon(ui.painter(), rect, super::sources::icon_of(&input.source), ink);
        let narrow = room.width() < NARROW;
        let (rect, name) = ui.allocate_exact_size(vec2(if narrow { room.width() * 0.2 } else { 150.0 }, 24.0), Sense::hover());
        look::short_text(ui.painter(), Rect::left_center(&rect), rect.width(), &input.name, look::plain(13.0), tone().text);
        name.on_hover_text(trouble.as_ref().map_or_else(|| input.name.clone(), |why| format!("{}: {why}", input.name)));
        let button = |ui: &mut Ui, icon, name: &str| if narrow { look::icon_button(ui, icon, name).clicked() } else { ui.button(name).clicked() };
        if ui.add_enabled_ui(!input.source.has_layers(), |ui| button(ui, Icon::Settings, "Properties")).inner {
            self.open_properties(input.id);
        }
        if button(ui, Icon::Filters, "Filters") {
            self.open_filters(input.id);
        }
        if !input.source.is_sound() && ui.add_enabled_ui(self.chosen.is_some_and(|id| self.can_place(id)), |ui| look::icon_button(ui, Icon::Fit, "Fit to Screen")).inner.clicked() {
            self.change_all(Change::Fit);
        }
        ui.separator();
        let mut source = input.source.clone();
        ui.push_id(("bar", input.id), |ui| self.at_hand(ui, &input, &mut source));
        self.change_source(&input, source);
        if let Some(why) = trouble.filter(|_| ui.available_width() > 60.0) {
            ui.add(Label::new(egui::RichText::new(why).size(12.0).color(tone().warn)).truncate());
        }
    }

    /// What only this kind of source has.
    fn at_hand(&mut self, ui: &mut Ui, input: &Input, source: &mut Source) {
        // To look for devices takes a while: once for each source, and while a list is open.
        let known = if self.bar_for.replace(input.id) == Some(input.id) { self.devices.known() } else { self.devices.found() };
        let id = input.id;
        match source {
            Source::Game(game) => self.quick_game(ui, input, game),
            Source::Window { program, title, .. } | Source::Program { program, title } => {
                let heard = input.source.is_sound();
                list(ui, "Window", &window_label(program, title), if heard { 230.0 } else { 0.0 }, |ui| {
                    let found = self.devices.found();
                    window_list(ui, if heard { &found.programs } else { &found.windows }, program, title);
                });
                if heard {
                    self.quick_sound(ui, input);
                }
            }
            Source::Display { device, .. } => {
                let mine = known.displays.iter().find(|d| d.device == *device).map_or("Not connected", |d| d.label.as_str());
                list(ui, "Display", mine, 0.0, |ui| {
                    for display in &self.devices.found().displays {
                        ui.selectable_value(device, display.device.clone(), &display.label);
                    }
                });
            }
            Source::Webcam { device, off, mode } => {
                let mine = known.webcams.iter().find(|d| d.id == *device).map_or("Not connected", |d| d.name.as_str());
                list(ui, "Device", mine, 100.0, |ui| {
                    for webcam in &self.devices.found().webcams {
                        if ui.selectable_value(device, webcam.id.clone(), &webcam.name).changed() {
                            *mode = None;
                        }
                    }
                });
                if ui.button(if *off { "Activate" } else { "Deactivate" }).clicked() {
                    *off = !*off;
                }
            }
            Source::Desktop { device } | Source::Microphone { device } => {
                let speakers = matches!(input.source, Source::Desktop { .. });
                let of = |found: &Found| found.heard(speakers).to_vec();
                let mine = match device {
                    None => "Default".to_owned(),
                    Some(id) => of(&known).into_iter().find(|d| d.id == *id).map_or("Not connected".into(), |d| d.name),
                };
                list(ui, "Device", &mine, 230.0, |ui| device_list(ui, &of(&self.devices.found()), device));
                self.quick_sound(ui, input);
            }
            Source::Picture { file } => self.quick_file(ui, Purpose::PictureOf(id), file),
            Source::Text(text) => {
                ui.color_edit_button_srgb(&mut text.rgb).on_hover_text("Color");
                ui.add(DragValue::new(&mut text.size).range(4.0..=2000.0).speed(1.0).max_decimals(0)).on_hover_text("Size");
                if let Some(file) = &text.file {
                    self.quick_file(ui, Purpose::TextOf(id), file);
                } else if text.text.contains('\n') {
                    ui.add(Label::new(quiet("It has several lines. Edit them in Properties.")).truncate());
                } else {
                    let typed = ui.add(TextEdit::singleline(&mut text.text).id_salt(id).desired_width((ui.available_width() - 8.0).min(480.0)).char_limit(4000));
                    ui.ctx().accesskit_node_builder(typed.id, |node| node.set_label("Text to Show"));
                }
            }
            Source::Color { rgb, seen } => _ = color_and_opacity(ui, "Color", rgb, seen),
            Source::Browser(page) => {
                if ui.button("Interact").clicked() {
                    self.dialogs.interact = Some(id);
                }
                if ui.button("Refresh").clicked() {
                    self.refresh_page(id);
                }
                let (icon, tip) = if page.mute { (Icon::Silent, "Unmute Page") } else { (Icon::Heard, "Mute Page") };
                if look::icon_toggle(ui, icon, tip, if page.mute { tone().live } else { tone().dim }).clicked() {
                    page.mute = !page.mute;
                }
            }
            Source::Media(_) | Source::Slides(_) => {
                if self.has_sound(input) {
                    self.mute_button(ui, input);
                }
                if let Some(player) = self.played(id).as_ref().and_then(|live| live.player()) {
                    self.deck(ui, player, matches!(input.source, Source::Media(_)));
                }
            }
            Source::Scene { .. } | Source::Group(_) => {}
        }
    }

    /// The ways to choose a game and the windows that are open are one list here.
    fn quick_game(&mut self, ui: &mut Ui, input: &Input, game: &mut Game) {
        let mine = if game.pick == Pick::Window { window_label(&game.program, &game.title) } else { game.pick.name().to_owned() };
        list(ui, "Game", &mine, if game.pick == Pick::Front { 170.0 } else { 0.0 }, |ui| {
            ui.set_min_width(300.0);
            for pick in [Pick::Fullscreen, Pick::Front] {
                ui.selectable_value(&mut game.pick, pick, pick.name());
            }
            ui.separator();
            if window_list(ui, &self.devices.found().windows, &mut game.program, &mut game.title) {
                game.pick = Pick::Window;
            }
        });
        if game.pick != Pick::Front {
            return;
        }
        if ui.button("Hotkeys").on_hover_text("Choose the keys that capture the window in front, and let go of it").clicked() {
            self.open_settings();
            self.dialogs.sheet.iter_mut().for_each(|s| (s.page, s.wanted) = (Page::Hotkeys, input.name.clone()));
        }
        if self.can(Act::LetGo(input.id)) && ui.button("Deactivate").clicked() {
            self.act(Act::LetGo(input.id));
        }
    }

    fn quick_sound(&mut self, ui: &mut Ui, input: &Input) {
        self.mute_button(ui, input);
        let (room, _) = ui.allocate_exact_size(vec2((ui.available_width() - 70.0).clamp(40.0, 140.0), 24.0), Sense::hover());
        self.volume(ui, room, input, false);
        ui.label(egui::RichText::new(shown(decibels(input.volume))).font(look::numbers(12.0)).color(tone().dim));
    }

    fn quick_file(&mut self, ui: &mut Ui, what: Purpose, file: &std::path::Path) {
        if ui.button("Browse").clicked() {
            self.ask(what);
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        ui.add(Label::new(quiet(name)).truncate()).on_hover_text(file.display().to_string());
    }
}
