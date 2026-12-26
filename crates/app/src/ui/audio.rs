//! Everything that can be set for how a sound is heard, for all sounds in one table.

use egui::{Checkbox, ComboBox, DragValue, Grid, RichText, ScrollArea, Slider, Ui};
use umbercast_core::TRACKS;
use umbercast_core::mix::{decibels, from_decibels};
use umbercast_core::project::{EARLIEST, Input, LATEST, LOUDEST, Monitor};

use super::dialogs::{answers, leaves, window};
use super::sound::shown;
use super::{Desk, quiet};
use crate::look::{self, tone};

const MONITORS: [(Monitor, &str); 3] = [(Monitor::Off, "Monitor Off"), (Monitor::Only, "Monitor Only (mute output)"), (Monitor::Both, "Monitor and Output")];

/// The window with them.
#[derive(Clone, Copy)]
pub(super) struct Sounds {
    /// Only those that are heard now.
    active: bool,
}

impl Default for Sounds {
    fn default() -> Self {
        Self { active: true }
    }
}

impl Desk {
    pub(super) fn show_sounds(&mut self, ui: &mut Ui) {
        let Some(mut sounds) = self.dialogs.sounds else { return };
        let (mut open, mut answer) = (true, None);
        let wide = (ui.ctx().content_rect().width() - 40.0).min(940.0);
        window(ui, "Advanced Audio Properties", "sounds", wide).open(&mut open).show(ui.ctx(), |ui| {
            let all: Vec<(Input, bool)> = self.project.sounds().map(|i| (i.clone(), self.program.heard(i) != (0.0, 0.0))).filter(|(i, on)| (*on || !sounds.active) && self.has_sound(i)).collect();
            ScrollArea::both().max_width(wide).max_height(ui.ctx().content_rect().height() * 0.6).show(ui, |ui| {
                Grid::new("sounds").striped(true).spacing([12.0, 6.0]).show(ui, |ui| {
                    for name in ["Name", "Status", "Volume", "Mono", "Balance", "Sync Offset", "Audio Monitoring", "Tracks"] {
                        ui.label(RichText::new(name).font(look::strong(13.0)));
                    }
                    ui.end_row();
                    for (input, on) in &all {
                        self.sound_row(ui, input, *on);
                        ui.end_row();
                    }
                });
            });
            if all.is_empty() {
                ui.label(quiet("Nothing is heard now."));
            }
            if let Some(why) = self.studio.mixer.monitor_trouble() {
                ui.colored_label(tone().warn, format!("What is monitored cannot be played: {why}"));
            }
            ui.checkbox(&mut sounds.active, "Active Sources Only");
            answer = answers(ui, true, &["Close"]);
        });
        self.dialogs.sounds = (open && answer.is_none() && !leaves(ui)).then_some(sounds);
    }

    fn sound_row(&mut self, ui: &mut Ui, input: &Input, on: bool) {
        let (name, mut new) = (&input.name, input.clone());
        let label = |ui: &Ui, id: egui::Id, what: &str| _ = ui.ctx().accesskit_node_builder(id, |node| node.set_label(format!("{what} of {name}")));
        ui.scope(|ui| {
            ui.set_max_width(150.0);
            ui.add(egui::Label::new(name).truncate());
        });
        ui.label(RichText::new(if on { "Active" } else { "Inactive" }).color(if on { tone().text } else { tone().dim }));
        let mut db = decibels(input.volume);
        let volume = ui.add(DragValue::new(&mut db).range(-60.0..=decibels(LOUDEST)).speed(0.1).custom_formatter(|db, _| shown(db as f32)).custom_parser(|text| text.trim().trim_end_matches("dB").trim().parse().ok()));
        label(ui, volume.id, "Volume");
        if volume.changed() {
            new.volume = from_decibels(db).min(LOUDEST);
        }
        let mono = ui.add(Checkbox::without_text(&mut new.audio.mono));
        label(ui, mono.id, "Mono");
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = 74.0;
            ui.label(quiet("L"));
            let balance = ui.add(Slider::new(&mut new.audio.balance, 0.0..=1.0).show_value(false));
            label(ui, balance.id, "Balance");
            // It stays in the middle easily, and goes there with a double click.
            if balance.double_clicked() || (new.audio.balance - 0.5).abs() < 0.03 {
                new.audio.balance = 0.5;
            }
            ui.label(quiet("R"));
        });
        let offset = ui.add(DragValue::new(&mut new.audio.offset).range(EARLIEST..=LATEST).suffix(" ms"));
        label(ui, offset.id, "Sync Offset");
        let mine = MONITORS.iter().find(|(m, _)| *m == new.audio.monitor).map_or("", |(_, name)| name);
        let monitor = ComboBox::from_id_salt(("monitor", input.id)).width(186.0).selected_text(mine).show_ui(ui, |ui| {
            for (one, name) in MONITORS {
                ui.selectable_value(&mut new.audio.monitor, one, name);
            }
        });
        label(ui, monitor.response.id, "Audio Monitoring");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            tracks(ui, &mut new.audio.tracks, name);
        });
        if new != *input
            && let Some(old) = self.project.input_mut(input.id)
        {
            *old = new;
        }
    }
}

/// Which of the tracks something has.
pub(super) fn tracks(ui: &mut Ui, bits: &mut u8, of: &str) {
    for n in 0..TRACKS {
        let mut on = *bits >> n & 1 == 1;
        let one = ui.checkbox(&mut on, (n + 1).to_string());
        ui.ctx().accesskit_node_builder(one.id, |node| node.set_label(format!("Track {} of {of}", n + 1)));
        if one.changed() {
            *bits ^= 1 << n;
        }
    }
}
