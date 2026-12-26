//! The mixer: for each sound how loud it is, and how loud it should be.

use egui::{CornerRadius, Popup, Rect, Sense, Stroke, Ui, pos2, vec2};
use rusty_core::mix::{Frame, decibels, from_decibels};
use rusty_core::project::{Input, LOUDEST, Monitor};

use super::audio::Sounds;
use super::canvas::ink;
use super::docks::{hint, with_tools};
use super::{Desk, Named};
use crate::look::{self, Icon, tone};
use crate::settings::Colors;

/// The scale: from here to 0 dB for how loud it is, and to `LOUDEST` for the handle.
const LEAST: f32 = -60.0;
/// How wide a channel is that stands upright.
const WIDE: f32 = 92.0;
/// Good up to here, loud up to there, and nearly too loud above.
const LOUD: f32 = -20.0;
const HOT: f32 = -9.0;

/// What the meter of a sound shows. It falls slower than the sound does, so that it can be read.
#[derive(Clone, Copy, Default)]
pub(super) struct Meter {
    level: Frame,
    /// The loudest of the last moments, and for how long it stays.
    peak: f32,
    stays: f32,
}

impl Meter {
    #[cfg(test)]
    pub(super) fn show_for_test(&mut self, level: f32) {
        *self = Self { level: [level, level * 0.8], peak: level * 1.2, stays: 60.0 };
    }

    /// `falls`: by how many decibels.
    fn follow(&mut self, now: Frame, passed: f32, falls: f32) {
        for (level, now) in self.level.iter_mut().zip(now) {
            *level = now.max(from_decibels(decibels(*level) - falls));
        }
        let loudest = now[0].max(now[1]);
        self.stays -= passed;
        if loudest >= self.peak || self.stays < 0.0 {
            (self.peak, self.stays) = (loudest, 1.5);
        }
    }
}

impl Desk {
    /// Not so of a film without sound, or while that is not known.
    pub(super) fn has_sound(&self, input: &Input) -> bool {
        input.source.is_sound() || self.played(input.id).and_then(|live| Some(live.player()?.sounds())).unwrap_or(false)
    }

    pub(super) fn mixer(&mut self, ui: &mut Ui) {
        let passed = ui.input(|i| i.stable_dt).min(0.5);
        let levels = self.studio.mixer.levels();
        self.meters.retain(|id, _| self.project.input(*id).is_some());
        let sounds: Vec<Input> = self.project.sounds().filter(|i| self.program.heard(i) != (0.0, 0.0) && self.has_sound(i)).cloned().collect();
        for input in &sounds {
            self.meters.entry(input.id).or_default().follow(levels.get(&input.id).copied().unwrap_or_default(), passed, self.prefs.decay.speed() * passed);
        }
        let (list, tools) = with_tools(ui);
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        if sounds.is_empty() {
            hint(ui, list, "Nothing is heard in this scene. Sounds for all scenes are in Settings under Audio.");
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(4.0)), |ui| {
            if self.prefs.mixer_upright {
                egui::ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.horizontal_top(|ui| sounds.iter().for_each(|input| self.upright(ui, input)));
                });
            } else {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| sounds.iter().for_each(|input| self.lying(ui, input)));
            }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            if look::icon_button(ui, Icon::Settings, "Advanced Audio Properties").clicked() {
                self.dialogs.sounds = Some(Sounds::default());
            }
            let more = look::icon_button(ui, Icon::More, "Mixer Menu");
            Popup::menu(&more).show(|ui| {
                ui.checkbox(&mut self.prefs.mixer_upright, "Vertical Layout");
                if ui.button("Audio Settings").clicked() {
                    self.open_settings();
                    self.dialogs.sheet.iter_mut().for_each(|s| s.page = super::settings::Page::Audio);
                }
            });
        });
    }

    /// A channel as high as the dock: name, level, handle, and buttons, from above.
    fn upright(&mut self, ui: &mut Ui, input: &Input) {
        let (rect, _) = ui.allocate_exact_size(vec2(WIDE, ui.available_height().max(120.0)), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(4), tone().panel);
        let mut inside = ui.new_child(egui::UiBuilder::new().id_salt(input.id).max_rect(rect.shrink(5.0)).layout(egui::Layout::top_down(egui::Align::Center)));
        inside.spacing_mut().item_spacing.y = 2.0;
        self.sound_name(&mut inside, input, WIDE - 10.0);
        let db = decibels(input.volume);
        inside.label(egui::RichText::new(shown(db)).font(look::numbers(12.0)).color(tone().dim));
        let room = inside.available_rect_before_wrap();
        let track = Rect::from_min_max(room.min + vec2(4.0, 6.0), pos2(room.right() - 4.0, room.bottom() - 34.0));
        let bars = track.with_max_x(track.left() + 14.0);
        let meter = self.meters.get(&input.id).copied().unwrap_or_default();
        draw_meter(ui.painter(), bars, meter, input.muted, true, &self.prefs.colors);
        scale(ui.painter(), bars, true);
        let slot = track.with_min_x(track.right() - 26.0);
        self.volume(&mut inside, slot, input, true);
        let foot = Rect::from_min_max(pos2(room.left(), room.bottom() - 25.0), room.max);
        inside.scope_builder(egui::UiBuilder::new().max_rect(foot).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space((foot.width() - 50.0) / 2.0);
            self.sound_buttons(ui, input);
        });
    }

    fn lying(&mut self, ui: &mut Ui, input: &Input) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(4), tone().panel);
        let mut inside = ui.new_child(egui::UiBuilder::new().id_salt(input.id).max_rect(rect.shrink2(vec2(8.0, 3.0))));
        let room = inside.max_rect();
        inside.horizontal(|ui| {
            self.sound_name(ui, input, room.width() - 70.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(egui::RichText::new(shown(decibels(input.volume))).font(look::numbers(12.0)).color(tone().dim)));
        });
        let bars = Rect::from_min_size(pos2(room.left(), rect.top() + 26.0), vec2(room.width(), 8.0));
        draw_meter(ui.painter(), bars, self.meters.get(&input.id).copied().unwrap_or_default(), input.muted, false, &self.prefs.colors);
        scale(ui.painter(), bars, false);
        let line = Rect::from_min_max(pos2(room.left(), rect.bottom() - 27.0), pos2(room.right(), rect.bottom() - 2.0));
        self.volume(&mut inside, line.with_max_x(line.right() - 58.0), input, false);
        let buttons = line.with_min_x(line.right() - 52.0);
        inside.scope_builder(egui::UiBuilder::new().max_rect(buttons).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            self.sound_buttons(ui, input);
        });
    }

    fn sound_name(&mut self, ui: &mut Ui, input: &Input, width: f32) {
        if self.name_field(ui, Named::Sound(input.id), width) {
            return;
        }
        let monitor = || self.studio.mixer.monitor_trouble().filter(|_| input.audio.monitor != Monitor::Off).map(|why| format!("It cannot be monitored: {why}"));
        let trouble = self.troubles.1.get(&input.id).filter(|why| !why.is_empty()).cloned().or_else(monitor);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
        look::short_text(ui.painter(), rect.left_center(), rect.width(), &input.name, egui::FontId::proportional(13.0), if trouble.is_some() { tone().warn } else { tone().text });
        if response.double_clicked() {
            self.rename(Named::Sound(input.id), &input.name);
        }
        response.on_hover_text(trouble.map_or_else(|| input.name.clone(), |why| format!("{}: {why}", input.name)));
    }

    pub(super) fn mute_button(&mut self, ui: &mut Ui, input: &Input) {
        let (icon, tip) = if input.muted { (Icon::Silent, "Unmute") } else { (Icon::Heard, "Mute") };
        if look::icon_toggle(ui, icon, &format!("{tip} {}", input.name), if input.muted { tone().live } else { tone().dim }).clicked() {
            self.project.input_mut(input.id).into_iter().for_each(|i| i.muted = !i.muted);
        }
    }

    fn sound_buttons(&mut self, ui: &mut Ui, input: &Input) {
        self.mute_button(ui, input);
        let more = look::icon_button(ui, Icon::More, &format!("More for {}", input.name));
        Popup::menu(&more).show(|ui| {
            if ui.button("Rename").clicked() {
                self.rename(Named::Sound(input.id), &input.name);
            }
            self.filters_menu(ui, input.id);
            if ui.button("Properties").clicked() {
                self.open_properties(input.id);
            }
            if ui.button("Advanced Audio Properties").clicked() {
                self.dialogs.sounds = Some(Sounds::default());
            }
            if ui.button("Reset to 0 dB").clicked() {
                self.project.input_mut(input.id).into_iter().for_each(|i| i.volume = 1.0);
            }
            if input.global {
                ui.separator();
                if ui.button("Remove").clicked() {
                    self.project.remove_input(input.id);
                }
            }
        });
    }

    pub(super) fn volume(&mut self, ui: &mut Ui, room: Rect, input: &Input, upright: bool) {
        let mut db = decibels(input.volume);
        if fader(ui, room, &mut db, input.muted, &input.name, upright) {
            self.project.input_mut(input.id).into_iter().for_each(|i| i.volume = from_decibels(db).min(LOUDEST));
        }
    }
}

pub(super) fn shown(db: f32) -> String {
    if db <= LEAST { "-inf dB".to_owned() } else { format!("{db:.1} dB") }
}

/// Where `db` is on a scale that ends at `most`.
fn along(room: Rect, upright: bool, db: f32, most: f32) -> f32 {
    if upright { egui::remap_clamp(db, LEAST..=most, room.bottom()..=room.top()) } else { egui::remap_clamp(db, LEAST..=most, room.left()..=room.right()) }
}

/// Left and right as two bars beside each other, with the loudest of the last moments.
fn draw_meter(painter: &egui::Painter, room: Rect, meter: Meter, muted: bool, upright: bool, colors: &Colors) {
    let parts = [(LEAST, LOUD, ink(colors.quiet)), (LOUD, HOT, ink(colors.loud)), (HOT, 0.0, ink(colors.hot))];
    for (side, level) in meter.level.iter().enumerate() {
        let half = |from: f32, long: f32| if side == 0 { from..=from + long / 2.0 - 1.0 } else { from + long / 2.0 + 1.0..=from + long };
        for (from, until, color) in parts {
            let color = if muted { tone().dim } else { color };
            let part = |from: f32, to: f32| {
                let (a, b) = (along(room, upright, from, 0.0), along(room, upright, to, 0.0));
                if upright { Rect::from_x_y_ranges(half(room.left(), room.width()), b..=a) } else { Rect::from_x_y_ranges(a..=b, half(room.top(), room.height())) }
            };
            painter.rect_filled(part(from, until), 0, color.gamma_multiply(0.22));
            let to = decibels(*level).min(until);
            if to > from {
                painter.rect_filled(part(from, to), 0, color);
            }
        }
    }
    if decibels(meter.peak) > LEAST {
        let (at, stroke) = (along(room, upright, decibels(meter.peak), 0.0), Stroke::new(1.5, tone().text));
        _ = if upright { painter.hline(room.x_range(), at, stroke) } else { painter.vline(at, room.y_range(), stroke) };
    }
}

/// The numbers beside a meter.
fn scale(painter: &egui::Painter, room: Rect, upright: bool) {
    let long = if upright { room.height() } else { room.width() };
    if long < 24.0 {
        return;
    }
    let every = if long < 110.0 { 20 } else if long < 190.0 { 10 } else { 5 };
    for db in (0..=60).step_by(every) {
        let at = along(room, upright, -(db as f32), 0.0);
        let (place, align) = if upright { (pos2(room.right() + 5.0, at), egui::Align2::LEFT_CENTER) } else { (pos2(at.clamp(room.left() + 6.0, room.right() - 6.0), room.bottom() + 1.0), egui::Align2::CENTER_TOP) };
        painter.text(place, align, -db, look::numbers(9.5), tone().dim);
    }
}

/// A handle for the volume. Returns whether it was moved.
fn fader(ui: &mut Ui, room: Rect, db: &mut f32, muted: bool, name: &str, upright: bool) -> bool {
    let most = decibels(LOUDEST);
    let response = ui.interact(room, ui.scope_id().with("volume"), Sense::click_and_drag());
    let track = if upright { Rect::from_center_size(room.center(), vec2(4.0, room.height() - 12.0)) } else { Rect::from_center_size(room.center(), vec2(room.width() - 12.0, 4.0)) };
    let mut moved = false;
    if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged() || response.clicked()) {
        let to = if upright { egui::remap_clamp(at.y, track.bottom()..=track.top(), LEAST..=most) } else { egui::remap_clamp(at.x, track.left()..=track.right(), LEAST..=most) };
        // It stays at 0 easily: that is the sound as it comes.
        *db = if to.abs() < 0.8 { 0.0 } else { (to * 10.0).round() / 10.0 };
        moved = true;
    }
    if response.has_focus() {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
        let key = |key| ui.input(|i| i32::from(i.key_pressed(key)));
        let steps = key(ArrowRight) + key(ArrowUp) - key(ArrowLeft) - key(ArrowDown);
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
        if steps != 0 {
            *db = (*db + steps as f32).clamp(LEAST, most);
            moved = true;
        }
    }
    if response.double_clicked() {
        *db = 0.0;
        moved = true;
    }
    let value = f64::from(*db);
    response.widget_info(|| egui::WidgetInfo::slider(true, value, format!("Volume of {name}")));
    let painter = ui.painter();
    let at = along(track, upright, *db, most);
    painter.rect_filled(track, CornerRadius::same(2), tone().raised);
    let below = if upright { track.with_min_y(at) } else { track.with_max_x(at) };
    painter.rect_filled(below, CornerRadius::same(2), if muted { tone().dim } else { tone().select });
    let hot = response.hovered() || response.dragged() || response.has_focus();
    let handle = if upright { Rect::from_center_size(pos2(track.center().x, at), vec2(22.0, 11.0)) } else { Rect::from_center_size(pos2(at, track.center().y), vec2(11.0, 20.0)) };
    painter.rect_filled(handle.expand(1.0), CornerRadius::same(4), tone().sunk);
    painter.rect_filled(handle, CornerRadius::same(3), if hot { tone().text } else { tone().dim });
    response.on_hover_cursor(if upright { egui::CursorIcon::ResizeVertical } else { egui::CursorIcon::ResizeHorizontal });
    moved
}
