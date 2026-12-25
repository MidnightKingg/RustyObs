//! The mixer: for each sound how loud it is, and how loud it should be, on one scale.

use egui::{CornerRadius, Popup, Rect, Sense, Ui, pos2, vec2};
use rusty_core::mix::{Frame, decibels, from_decibels};
use rusty_core::project::{Id, LOUDEST, Source};

use super::{Desk, Named, quiet, title};
use crate::look::{self, BONE, GLOW, Icon, LICHEN, PATINA, RUST, SUNK};

/// The scale: from here to `decibels(LOUDEST)`.
const LEAST: f32 = -60.0;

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

    fn follow(&mut self, now: Frame, passed: f32) {
        for (level, now) in self.level.iter_mut().zip(now) {
            *level = now.max(from_decibels(decibels(*level) - 26.0 * passed));
        }
        let loudest = now[0].max(now[1]);
        self.stays -= passed;
        if loudest >= self.peak || self.stays < 0.0 {
            (self.peak, self.stays) = (loudest, 1.5);
        }
    }
}

impl Desk {
    pub(super) fn sound(&mut self, ui: &mut Ui) {
        let passed = ui.input(|i| i.stable_dt).min(0.5);
        let levels = self.studio.mixer.levels();
        self.meters.retain(|id, _| self.project.input(*id).is_some());
        title(ui, "Sound", |ui| {
            let add = look::icon_button(ui, Icon::Add, "Add a sound");
            Popup::menu(&add).show(|ui| self.add_sound(ui));
        });
        let sounds: Vec<(Id, String)> = self.project.sounds().map(|i| (i.id, i.name.clone())).collect();
        if sounds.is_empty() {
            ui.label(quiet("Nothing is heard yet. Add the desktop's sound or a microphone with the plus above."));
        }
        egui::ScrollArea::vertical().id_salt("sounds").auto_shrink(false).show(ui, |ui| {
            for (id, name) in sounds {
                self.meters.entry(id).or_default().follow(levels.get(&id).copied().unwrap_or_default(), passed);
                self.strip(ui, id, &name);
            }
        });
    }

    fn add_sound(&mut self, ui: &mut Ui) {
        let found = self.devices.found();
        let whole = self.project.whole();
        let kinds = [("Desktop sound", &found.speakers, Source::Desktop { device: None }), ("Microphone", &found.microphones, Source::Microphone { device: None })];
        for (name, devices, usual) in kinds {
            ui.menu_button(name, |ui| {
                if ui.button("The one Windows uses").clicked() {
                    self.project.add_input(usual.clone(), whole);
                }
                for device in devices {
                    if ui.button(&device.name).clicked() {
                        self.project.add_input(on_device(&usual, Some(device.id.clone())), whole);
                    }
                }
            });
        }
    }

    fn strip(&mut self, ui: &mut Ui, id: Id, name: &str) {
        let Some(input) = self.project.input(id).cloned() else { return };
        ui.horizontal(|ui| {
            let (icon, tip) = if input.muted { (Icon::Silent, "Unmute") } else { (Icon::Heard, "Mute") };
            if look::icon_toggle(ui, icon, &format!("{tip} {name}"), if input.muted { GLOW } else { LICHEN }).clicked()
                && let Some(input) = self.project.input_mut(id)
            {
                input.muted = !input.muted;
            }
            let label = 128f32.min(ui.available_width() * 0.3);
            if !self.name_field(ui, Named::Input(id), label) {
                let (rect, response) = ui.allocate_exact_size(vec2(label, 26.0), Sense::click());
                let trouble = self.troubles.1.get(&id).cloned();
                look::short_text(ui.painter(), rect.left_center(), rect.width(), name, egui::FontId::proportional(14.0), if trouble.is_some() { GLOW } else { BONE });
                if response.double_clicked() {
                    self.rename(Named::Input(id), name);
                }
                response.on_hover_text(trouble.map_or_else(|| name.to_owned(), |why| format!("{name}: {why}")));
            }
            let wide = ui.available_width() - 92.0;
            let mut db = decibels(input.volume);
            if fader(ui, wide, &mut db, self.meters.get(&id).copied().unwrap_or_default(), input.muted, name)
                && let Some(input) = self.project.input_mut(id)
            {
                input.volume = from_decibels(db).min(LOUDEST);
            }
            let text = if db <= LEAST { "off".to_owned() } else if db == 0.0 { "0.0".to_owned() } else { format!("{db:+.1}") };
            ui.add_sized([44.0, 26.0], egui::Label::new(egui::RichText::new(text).font(look::numbers(15.0)).color(LICHEN)));
            let more = look::icon_button(ui, Icon::More, &format!("More for {name}"));
            Popup::menu(&more).show(|ui| self.sound_menu(ui, id, name, &input.source));
        });
    }

    fn sound_menu(&mut self, ui: &mut Ui, id: Id, name: &str, source: &Source) {
        let found = self.devices.found();
        if ui.button("Rename").clicked() {
            self.rename(Named::Input(id), name);
        }
        ui.menu_button("Device", |ui| {
            let (list, mine) = match source {
                Source::Desktop { device } => (&found.speakers, device),
                Source::Microphone { device } => (&found.microphones, device),
                _ => return,
            };
            let choices = std::iter::once((None, "The one Windows uses")).chain(list.iter().map(|d| (Some(d.id.clone()), d.name.as_str())));
            for (choice, name) in choices {
                if ui.selectable_label(*mine == choice, name).clicked()
                    && let Some(input) = self.project.input_mut(id)
                {
                    input.source = on_device(source, choice);
                }
            }
        });
        if ui.button("Back to 0 dB").clicked()
            && let Some(input) = self.project.input_mut(id)
        {
            input.volume = 1.0;
        }
        ui.separator();
        if ui.button("Remove").clicked() {
            self.project.remove_input(id);
        }
    }
}

/// The same kind of sound from another device.
fn on_device(source: &Source, device: Option<String>) -> Source {
    if let Source::Desktop { .. } = source { Source::Desktop { device } } else { Source::Microphone { device } }
}

/// The level as two bars, left above right, and on them a handle for the volume. Returns whether it was
/// moved.
fn fader(ui: &mut Ui, wide: f32, db: &mut f32, meter: Meter, muted: bool, name: &str) -> bool {
    let most = decibels(LOUDEST);
    let (rect, response) = ui.allocate_exact_size(vec2(wide.max(60.0), 26.0), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width() - 12.0, 9.0));
    let along = |db: f32| egui::remap_clamp(db, LEAST..=most, track.left()..=track.right());
    let mut moved = false;
    if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged() || response.clicked()) {
        let to = egui::remap_clamp(at.x, track.left()..=track.right(), LEAST..=most);
        // It stays at 0 easily: that is the sound as it comes.
        *db = if to.abs() < 0.8 { 0.0 } else { (to * 10.0).round() / 10.0 };
        moved = true;
    }
    if response.has_focus() {
        let steps = ui.input(|i| i.key_pressed(egui::Key::ArrowRight) as i32 - i.key_pressed(egui::Key::ArrowLeft) as i32);
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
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
    painter.rect_filled(track.expand(1.5), CornerRadius::same(2), SUNK);
    for (side, level) in meter.level.iter().enumerate() {
        let bar = Rect::from_min_size(track.min + vec2(0.0, side as f32 * 5.0), vec2(track.width(), 4.0));
        let to = along(decibels(*level));
        // Good up to -9, loud up to 0, and too loud above: that is cut off.
        for (from, until, color) in [(LEAST, -9.0, PATINA), (-9.0, 0.0, GLOW), (0.0, most, RUST)] {
            let part = Rect::from_x_y_ranges(along(from)..=to.min(along(until)), bar.y_range());
            if part.width() > 0.0 {
                painter.rect_filled(part, 0, color);
            }
        }
    }
    if decibels(meter.peak) > LEAST {
        let color = if meter.peak >= 1.0 { RUST } else { BONE };
        painter.vline(along(decibels(meter.peak)), track.y_range(), egui::Stroke::new(1.5, color));
    }
    let zero = along(0.0);
    for y in [track.top() - 4.0, track.bottom() + 2.0] {
        painter.vline(zero, y..=y + 2.0, egui::Stroke::new(1.0, LICHEN));
    }
    let hot = response.hovered() || response.dragged() || response.has_focus();
    let handle = Rect::from_center_size(pos2(along(*db), track.center().y), vec2(8.0, 20.0));
    painter.rect_filled(handle.expand(1.5), CornerRadius::same(4), look::PANEL);
    painter.rect_filled(handle, CornerRadius::same(3), if muted { LICHEN.gamma_multiply(0.6) } else if hot { egui::Color32::WHITE } else { BONE });
    response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    moved
}
