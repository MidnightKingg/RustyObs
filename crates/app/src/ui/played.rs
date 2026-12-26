//! What is played from files: the list of them, its settings, and the buttons below the preview.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{CornerRadius, DragValue, ScrollArea, Sense, Slider, Ui, vec2};
use rusty_core::project::{Id, Media, Slides, Source};
use rusty_win::clock::SECOND;
use rusty_win::player::{Order, Phase, Player};

use super::docks::hint;
use super::sources::field;
use super::{Desk, Purpose};
use crate::look::{self, Icon, tone};
use crate::sources::Live;

/// What Windows can play, if it has a decoder for what is in it.
pub(super) const FILMS: &str = "*.mp4;*.m4v;*.mov;*.mkv;*.webm;*.avi;*.wmv;*.ts;*.mts;*.m2ts;*.mpg;*.mpeg;*.3gp;*.gif;*.mp3;*.m4a;*.aac;*.wav;*.flac;*.ogg;*.opus;*.wma";
pub(super) const IMAGES: &str = "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.tif;*.tiff";

/// Whether a file has one of these endings.
pub(super) fn is_one(endings: &str, file: &std::path::Path) -> bool {
    file.extension().and_then(|e| e.to_str()).is_some_and(|e| endings.split(';').any(|one| one.trim_start_matches("*.").eq_ignore_ascii_case(e)))
}

/// As a clock: `1:02:03` or `2:03`.
fn clock(time: i64) -> String {
    let all = time / SECOND;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

impl Desk {
    /// What plays an input, if it is one from files.
    pub(super) fn played(&self, input: Id) -> Option<Arc<Live>> {
        self.studio.sources.open().inputs.get(&input).filter(|live| live.player().is_some()).cloned()
    }

    pub(super) fn command(&self, input: Id, order: Order) {
        self.played(input).iter().filter_map(|live| live.player()).for_each(|player| player.order(order));
    }

    /// Those that were chosen for one that plays files.
    pub(super) fn add_files(&mut self, id: Id, new: Vec<PathBuf>) {
        let Some(input) = self.project.input_mut(id) else { return };
        let (Source::Media(Media { files, .. }) | Source::Slides(Slides { files, .. })) = &mut input.source else { return };
        if files.is_empty() {
            self.unsized_yet.insert(id);
        }
        files.extend(new);
    }

    /// The first picture of one that was empty decides how large it is.
    pub(super) fn size_played(&mut self) {
        let sizes: Vec<_> = self.unsized_yet.iter().filter_map(|id| Some((*id, *self.view.sizes.get(id)?))).collect();
        for (id, size) in sizes {
            self.unsized_yet.remove(&id);
            let place = self.as_large(size);
            for project in [&mut self.project, &mut self.settled] {
                project.all_layers_mut().filter(|l| l.input == id).for_each(|l| l.place = place);
            }
        }
    }

    pub(super) fn edit_media(&mut self, ui: &mut Ui, id: Id, media: &mut Media) {
        self.file_list(ui, id, "Local Files", &mut media.files, false);
        field(ui, "", |ui| ui.checkbox(&mut media.looped, "Loop"));
        field(ui, "", |ui| ui.checkbox(&mut media.restart, "Restart playback when source becomes active"));
        field(ui, "", |ui| ui.checkbox(&mut media.vanish, "Show nothing when playback ends"));
        field(ui, "Speed", |ui| ui.add(DragValue::new(&mut media.speed).range(Media::SPEEDS).speed(1.0).suffix("%")));
    }

    pub(super) fn edit_slides(&mut self, ui: &mut Ui, id: Id, slides: &mut Slides) {
        self.file_list(ui, id, "Image Files", &mut slides.files, true);
        field(ui, "Time Between Slides", |ui| ui.add(DragValue::new(&mut slides.every).range(50..=3_600_000).speed(20.0).suffix(" ms")));
        field(ui, "Transition Speed", |ui| ui.add(DragValue::new(&mut slides.fade).range(0..=slides.every.min(20_000)).speed(10.0).suffix(" ms")));
        field(ui, "", |ui| ui.checkbox(&mut slides.looped, "Loop"));
        field(ui, "", |ui| ui.checkbox(&mut slides.shuffled, "Randomize Playback"));
        field(ui, "", |ui| ui.checkbox(&mut slides.restart, "Restart when source becomes active"));
    }

    /// Files that are played one after another, and buttons to change which.
    fn file_list(&mut self, ui: &mut Ui, id: Id, name: &str, files: &mut Vec<PathBuf>, folders: bool) {
        let key = ui.scope_id().with(("file", id));
        let mut chosen: usize = ui.data(|d| d.get_temp(key)).unwrap_or(0).min(files.len().saturating_sub(1));
        let last = files.len().saturating_sub(1);
        field(ui, name, |ui| {
            ui.vertical(|ui| {
                let (room, all) = ui.allocate_exact_size(vec2(ui.available_width(), 112.0), Sense::hover());
                ui.painter().rect_filled(room, CornerRadius::same(4), tone().sunk);
                if files.is_empty() {
                    hint(ui, room, "Click the + button below to choose files.");
                }
                ui.scope_builder(egui::UiBuilder::new().max_rect(room.shrink(3.0)), |ui| {
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (n, file) in files.iter().enumerate() {
                            let short = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
                            let row = ui.add_sized([ui.available_width(), 22.0], egui::Button::selectable(n == chosen, short).truncate());
                            if row.on_hover_text(file.display().to_string()).clicked() {
                                chosen = n;
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let mut button = |icon: Icon, tip: &str, can: bool| ui.add_enabled_ui(can, |ui| look::icon_button(ui, icon, tip)).inner.clicked();
                    if button(Icon::Add, "Add Files", true) {
                        self.ask(Purpose::FilesOf(id));
                    }
                    if folders && button(Icon::Folder, "Add Folder", true) {
                        self.ask(Purpose::FolderOf(id));
                    }
                    if button(Icon::Remove, "Remove File", !files.is_empty()) {
                        files.remove(chosen);
                    }
                    if button(Icon::Up, "Move File Up", chosen > 0) {
                        files.swap(chosen, chosen - 1);
                        chosen -= 1;
                    }
                    if button(Icon::Down, "Move File Down", chosen < last) {
                        files.swap(chosen, chosen + 1);
                        chosen += 1;
                    }
                });
                all
            })
            .inner
        });
        ui.data_mut(|d| d.insert_temp(key, chosen));
    }

    /// The buttons for what is played: as on a tape deck.
    pub(super) fn deck(&self, ui: &mut Ui, player: &Player, film: bool) {
        let status = player.status();
        ui.separator();
        ui.spacing_mut().item_spacing.x = 2.0;
        let playing = status.phase == Phase::Playing;
        let mut button = |icon: Icon, tip: &str, order: Order| {
            if look::icon_button(ui, icon, tip).clicked() {
                player.order(order);
            }
        };
        if status.of > 1 {
            button(Icon::Back, "Previous File", Order::Previous);
        }
        if playing {
            button(Icon::Pause, "Pause", Order::Pause);
        } else {
            button(Icon::Play, "Play", Order::Play);
        }
        button(Icon::Restart, "Restart", Order::Restart);
        button(Icon::Stop, "Stop", Order::Stop);
        if status.of > 1 {
            button(Icon::Forward, "Next File", Order::Next);
        }
        if !film {
            return;
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        let idle = matches!(status.phase, Phase::Stopped | Phase::Ended);
        let times = format!("{} / {}", clock(status.at), if status.long > 0 { clock(status.long) } else { "--:--".into() });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(times).font(look::numbers(12.0)).color(tone().dim));
            ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(20.0);
            let mut at = status.at as f64 / SECOND as f64;
            let slider = ui.add_enabled(status.long > 0 && !idle, Slider::new(&mut at, 0.0..=status.long.max(1) as f64 / SECOND as f64).show_value(false));
            slider.widget_info(|| egui::WidgetInfo::slider(true, at, "Position"));
            if slider.changed() {
                player.order(Order::Seek((at * SECOND as f64) as i64));
            }
        });
    }
}
