//! The settings, all on one page.

use egui::{ComboBox, DragValue, RichText, Slider, TextEdit, Ui, vec2};
use rusty_core::project::Size;
use rusty_win::{ask, desk, secret};

use super::sources::field;
use super::{Desk, Purpose, quiet, title};
use crate::look::{self, GLOW, Icon};
use crate::reel::Phase;
use crate::settings::{Destination, Platform, home};

const CANVASES: [(&str, Size); 6] = [
    ("1920 × 1080", (1920, 1080)),
    ("2560 × 1440", (2560, 1440)),
    ("3840 × 2160", (3840, 2160)),
    ("1280 × 720", (1280, 720)),
    ("1080 × 1920, upright", (1080, 1920)),
    ("1080 × 1350, upright", (1080, 1350)),
];

impl Desk {
    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let wide = ui.available_width().min(720.0);
            let side = (ui.available_width() - wide) / 2.0;
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(wide);
                    look::plate().show(ui, |ui| self.where_to(ui));
                    look::plate().show(ui, |ui| self.stream_settings(ui));
                    look::plate().show(ui, |ui| self.record_settings(ui));
                    look::plate().show(ui, |ui| self.picture_settings(ui));
                    look::plate().show(ui, about);
                });
            });
        });
    }

    fn where_to(&mut self, ui: &mut Ui) {
        title(ui, "Where you stream to", |ui| {
            let add = look::icon_button(ui, Icon::Add, "Add a platform");
            egui::Popup::menu(&add).show(|ui| {
                for platform in Platform::ALL {
                    if ui.button(platform.name()).clicked() {
                        self.settings.add_destination(platform);
                        // It is not streamed to before its key is entered and it is switched on.
                        if let (true, Some(new)) = (self.broadcast.is_some(), self.settings.destinations.last_mut()) {
                            new.on = false;
                        }
                    }
                }
            });
        });
        ui.label(quiet("All that are switched on get the stream at the same time. Windows encrypts the keys so that only you can read them, on this computer."));
        let mut gone = None;
        for at in 0..self.settings.destinations.len() {
            ui.push_id(self.settings.destinations[at].id, |ui| {
                ui.separator();
                let mut destination = self.settings.destinations[at].clone();
                if self.edit_destination(ui, &mut destination) {
                    gone = Some(at);
                }
                self.settings.destinations[at] = destination;
            });
        }
        if let Some(at) = gone {
            let destination = self.settings.destinations.remove(at);
            self.keys.remove(&destination.id);
            if let Some(broadcast) = &mut self.broadcast {
                broadcast.remove(destination.id);
            }
        }
    }

    /// Returns whether it should be removed.
    fn edit_destination(&mut self, ui: &mut Ui, destination: &mut Destination) -> bool {
        let mut gone = false;
        // One that has ended can be put right while the others go on.
        let live = self.broadcast.as_ref().is_some_and(|b| b.channels.iter().any(|c| c.id == destination.id && c.status.lock().unwrap().phase != Phase::Off));
        ui.horizontal(|ui| {
            ui.label(RichText::new(destination.title()).font(look::strong(14.5)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let name = destination.title().to_owned();
                gone = ui.add_enabled_ui(!live, |ui| look::icon_button(ui, Icon::Remove, &format!("Remove {name}"))).inner.clicked();
            });
        });
        ui.add_enabled_ui(!live, |ui| {
            field(ui, "Name", |ui| ui.add(TextEdit::singleline(&mut destination.name).hint_text(destination.platform.name()).desired_width(f32::INFINITY).char_limit(40)));
            field(ui, "Stream key", |ui| {
                let key = self.keys.entry(destination.id).or_default();
                let saved = !destination.sealed.is_empty();
                let hint = if saved { "Saved. Paste another one to replace it" } else { "Paste it here" };
                let wide = ui.available_width() - if saved { 96.0 } else { 0.0 };
                let typed = ui.add(TextEdit::singleline(key).id_salt(destination.id).password(true).hint_text(hint).desired_width(wide).char_limit(500));
                if saved && ui.button("Forget it").clicked() {
                    destination.sealed.clear();
                }
                if typed.lost_focus() {
                    let key = std::mem::take(key);
                    self.keep_key(destination, &key);
                }
                if !typed.has_focus() {
                    // It would still know the key, to undo the typing.
                    ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(typed.id));
                }
                typed
            });
            field(ui, "Server", |ui| ui.add(TextEdit::singleline(&mut destination.server).hint_text(destination.platform.server()).desired_width(f32::INFINITY).char_limit(300)));
        });
        ui.label(quiet(destination.platform.where_is_the_key()));
        let trouble = match destination.address() {
            None if destination.platform == Platform::Other && destination.server.trim().is_empty() => None,
            None => Some("The server has to look like rtmps://live.example.com/app"),
            Some(address) if !address.encrypted => Some("This server is not encrypted: others on the way can read your key and your stream. Use rtmps:// if the platform has it."),
            Some(_) => None,
        };
        if let Some(trouble) = trouble {
            ui.add(egui::Label::new(RichText::new(trouble).color(GLOW).text_style(egui::TextStyle::Small)).wrap());
        }
        gone
    }

    /// Seals a key that was typed. Nothing typed changes nothing.
    fn keep_key(&mut self, destination: &mut Destination, key: &str) {
        if key.trim().is_empty() {
            return;
        }
        match secret::seal(key.trim()) {
            Some(sealed) => destination.sealed = sealed,
            None => self.notice(format!("{}: Windows could not encrypt the stream key, so it was not saved.", destination.title())),
        }
    }

    /// The settings are left: seals what is still in the fields.
    pub(super) fn keep_keys(&mut self) {
        for (id, key) in std::mem::take(&mut self.keys) {
            if let Some(at) = self.settings.destinations.iter().position(|d| d.id == id) {
                let mut destination = self.settings.destinations[at].clone();
                self.keep_key(&mut destination, &key);
                self.settings.destinations[at] = destination;
            }
        }
    }

    fn stream_settings(&mut self, ui: &mut Ui) {
        title(ui, "Stream", |_| {});
        let canvas = self.project.canvas;
        ui.add_enabled_ui(self.broadcast.is_none(), |ui| {
            field(ui, "Picture", |ui| {
                let label = |height: u32| if height == 0 || height >= canvas.1 { "As the canvas".to_owned() } else { format!("{height} lines") };
                ComboBox::from_id_salt("height").width(180.0).selected_text(label(self.settings.stream_height)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.settings.stream_height, 0, label(0));
                    for height in [1440, 1080, 936, 720, 480].into_iter().filter(|h| *h < canvas.1) {
                        ui.selectable_value(&mut self.settings.stream_height, height, label(height));
                    }
                }).response
            });
            field(ui, "Data rate", |ui| {
                let rate = ui.add(DragValue::new(&mut self.settings.stream_rate).range(300..=50_000).speed(20).suffix(" kbit/s"));
                ui.label(quiet("For each platform. 6000 suits most; your upload has to carry all of them."));
                rate
            });
        });
        let on = self.settings.destinations.iter().filter(|d| d.on).count() as u32;
        if on > 1 {
            // With 160 for the sound.
            ui.label(quiet(format!("{on} platforms together need {:.1} Mbit/s of upload.", (on * (self.settings.stream_rate + 160)) as f32 / 1000.0)));
        }
    }

    fn record_settings(&mut self, ui: &mut Ui) {
        title(ui, "Recording", |_| {});
        ui.add_enabled_ui(self.recording.is_none(), |ui| {
            field(ui, "Folder", |ui| {
                let change = ui.button("Change…");
                if change.clicked() {
                    self.ask(Purpose::Folder);
                }
                ui.add(egui::Label::new(self.settings.folder.display().to_string()).truncate());
                change
            });
            field(ui, "Quality", |ui| {
                ui.spacing_mut().slider_width = 220.0;
                let slider = ui.add(Slider::new(&mut self.settings.quality, 20..=95));
                ui.label(quiet(match self.settings.quality {
                    ..=45 => "Small files",
                    46..=75 => "Good, files of medium size",
                    _ => "Hardly any loss, large files",
                }));
                slider
            });
        });
        ui.label(quiet("MP4 with H.264 and AAC. If RustyObs is stopped in the middle, the file can still be played; the last seconds are missing."));
    }

    fn picture_settings(&mut self, ui: &mut Ui) {
        title(ui, "Canvas", |_| {});
        ui.add_enabled_ui(!self.busy(), |ui| {
            field(ui, "Size", |ui| {
                let now = self.project.canvas;
                let label = CANVASES.iter().find(|(_, size)| *size == now).map_or_else(|| format!("{} × {}", now.0, now.1), |(name, _)| (*name).to_owned());
                ComboBox::from_id_salt("canvas").width(180.0).selected_text(label).show_ui(ui, |ui| {
                    for (name, size) in CANVASES {
                        if ui.selectable_label(size == now, name).clicked() && size != now {
                            self.project.resize(size);
                        }
                    }
                }).response
            });
            field(ui, "Pictures", |ui| {
                ComboBox::from_id_salt("fps").width(180.0).selected_text(format!("{} a second", self.settings.fps)).show_ui(ui, |ui| {
                    for fps in [24, 25, 30, 48, 50, 60, 120] {
                        ui.selectable_value(&mut self.settings.fps, fps, format!("{fps} a second"));
                    }
                }).response
            });
        });
        field(ui, "Hide RustyObs", |ui| {
            let switch = look::switch(ui, &mut self.settings.hidden, "Hide RustyObs");
            if switch.changed() {
                desk::hide_from_capture(self.window, self.settings.hidden);
            }
            ui.label(quiet("Leaves this window out of what a display shows."));
            switch
        });
        if self.busy() {
            ui.label(quiet("Size and pictures can be changed when nothing is recorded or streamed."));
        }
    }
}

fn about(ui: &mut Ui) {
    title(ui, "About", |_| {});
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), egui::Sense::hover());
        look::mark(ui.painter(), rect);
        ui.vertical(|ui| {
            ui.label(format!("RustyObs {}", env!("CARGO_PKG_VERSION")));
            ui.label(quiet("Free software under the GNU General Public License, version 3. It comes with no warranty."));
            ui.label(quiet("It is not connected to OBS Studio or the OBS Project."));
        });
    });
    field(ui, "Saved in", |ui| {
        let open = ui.button("Open");
        if open.clicked() {
            ask::open_folder(&home());
        }
        ui.add(egui::Label::new(quiet(home().display().to_string())).truncate());
        open
    });
}
