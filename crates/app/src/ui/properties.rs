//! What a source shows, and from where.

use std::path::PathBuf;

use egui::{ComboBox, DragValue, Rect, RichText, Sense, TextEdit, Ui, vec2};
use rusty_core::geometry::{Handle, Rect as Room};
use rusty_core::project::{Id, Input, Source, Text};
use rusty_win::draw;

use super::dialogs::{answers, leaves, window};
use super::sources::field;
use super::{Desk, Purpose, quiet};
use crate::look::{self, tone};

pub(super) struct Properties {
    input: Id,
    /// How it was, and the places of its layers.
    was: Input,
    places: Vec<(Id, Room)>,
    /// It was added just now, as this layer: cancelled, it is gone again.
    pub new: Option<Id>,
}

/// The same kind of sound from another device.
fn on_device(source: &Source, device: Option<String>) -> Source {
    if let Source::Desktop { .. } = source { Source::Desktop { device } } else { Source::Microphone { device } }
}

impl Desk {
    pub(super) fn open_properties(&mut self, id: Id) {
        let Some(input) = self.project.input(id).cloned() else { return };
        let layers = self.project.scenes.iter().flat_map(|s| &s.layers).filter(|l| l.input == id);
        self.dialogs.properties = Some(Properties { input: id, was: input, places: layers.map(|l| (l.id, l.place)).collect(), new: None });
    }

    pub(super) fn show_properties(&mut self, ui: &mut Ui) {
        let Some(properties) = self.dialogs.properties.take() else { return };
        let Some(input) = self.project.input(properties.input).cloned() else { return };
        let mut source = input.source.clone();
        let (mut open, mut answer) = (true, None);
        window(ui, &format!("Properties for \"{}\"", input.name), "properties", 460.0).open(&mut open).show(ui.ctx(), |ui| {
            if !source.is_sound() {
                let (room, _) = ui.allocate_exact_size(vec2(ui.available_width(), 200.0), Sense::hover());
                self.input_picture(ui, &input, room);
                ui.add_space(4.0);
            }
            if let Some(why) = self.troubles.1.get(&input.id).filter(|why| !why.is_empty()) {
                ui.add(egui::Label::new(RichText::new(why).color(tone().warn)).wrap());
            }
            self.edit_source(ui, input.id, &mut source);
            ui.add_space(4.0);
            ui.separator();
            answer = answers(ui, true, &["OK", "Cancel", "Defaults"]);
        });
        if answer == Some(2) {
            source = usual(&source);
        }
        self.change_source(&input, source);
        let cancelled = answer == Some(1) || !open || leaves(ui);
        if cancelled {
            if let Some(layer) = properties.new {
                self.remove_layer(layer);
            } else {
                self.project.input_mut(input.id).into_iter().for_each(|i| i.source.clone_from(&properties.was.source));
                for layer in self.project.scenes.iter_mut().flat_map(|s| &mut s.layers) {
                    if let Some((_, place)) = properties.places.iter().find(|(id, _)| *id == layer.id) {
                        layer.place = *place;
                    }
                }
            }
        } else if answer != Some(0) {
            self.dialogs.properties = Some(properties);
        }
    }

    fn change_source(&mut self, input: &Input, new: Source) {
        if new == input.source {
            return;
        }
        if let (Source::Text(old), Source::Text(new)) = (&input.source, &new) {
            self.keep_scale(input.id, old, new);
        }
        self.project.input_mut(input.id).into_iter().for_each(|i| i.source = new.clone());
    }

    /// Letters stay as large as they were made on the canvas when the text gets longer or shorter.
    pub(super) fn keep_scale(&mut self, input: Id, old: &Text, new: &Text) {
        let (Ok(old), Ok(new)) = (draw::text_size(old), draw::text_size(new)) else { return };
        for layer in self.project.scenes.iter_mut().flat_map(|s| &mut s.layers).filter(|l| l.input == input) {
            let was = layer.drawn(Some(old));
            let (before, after) = (layer.crop.window(old), layer.crop.window(new));
            let across = after.w * new.0 as f32 / (before.w * old.0 as f32);
            let down = after.h * new.1 as f32 / (before.h * old.1 as f32);
            layer.place = was.pulled(Handle(1, 1), was.at(across, down), false);
        }
    }

    pub(super) fn change_picture(&mut self, id: Id, new: PathBuf) {
        let size = draw::picture_size(&new).ok();
        let Some(Source::Picture { file }) = self.project.input_mut(id).map(|i| &mut i.source) else { return };
        // The first one decides how large it is.
        let first = std::mem::replace(file, new).as_os_str().is_empty();
        if let Some(size) = size.filter(|_| first) {
            let place = self.as_large(size);
            self.project.scenes.iter_mut().flat_map(|s| &mut s.layers).filter(|l| l.input == id).for_each(|l| l.place = place);
        }
    }

    fn edit_source(&mut self, ui: &mut Ui, id: Id, source: &mut Source) {
        let found = self.devices.found();
        let choose = |ui: &mut Ui, name: &str, mine: &str, list: &mut dyn FnMut(&mut Ui)| {
            field(ui, name, |ui| ComboBox::from_id_salt(name).width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| list(ui)).response);
        };
        let before = source.clone();
        match source {
            Source::Display { device, cursor } => {
                let mine = found.displays.iter().find(|d| d.device == *device).map_or("Not connected", |d| d.label.as_str());
                choose(ui, "Display", mine, &mut |ui| {
                    for display in &found.displays {
                        ui.selectable_value(device, display.device.clone(), &display.label);
                    }
                });
                field(ui, "", |ui| ui.checkbox(cursor, "Capture Cursor"));
            }
            Source::Window { program, title, cursor } => {
                choose_window(ui, &found.windows, program, title);
                field(ui, "", |ui| ui.checkbox(cursor, "Capture Cursor"));
            }
            Source::Program { program, title } => choose_window(ui, &found.windows, program, title),
            Source::Webcam { device } => {
                let mine = found.webcams.iter().find(|d| d.id == *device).map_or("Not connected", |d| d.name.as_str());
                choose(ui, "Device", mine, &mut |ui| {
                    for webcam in &found.webcams {
                        ui.selectable_value(device, webcam.id.clone(), &webcam.name);
                    }
                    if found.webcams.is_empty() {
                        ui.label(quiet("No webcam is connected."));
                    }
                });
            }
            Source::Picture { file } => {
                field(ui, "Image File", |ui| {
                    let browse = 82.0;
                    let mut shown = file.display().to_string();
                    ui.add(TextEdit::singleline(&mut shown).interactive(false).desired_width(ui.available_width() - browse - 6.0));
                    let button = ui.add(egui::Button::new("Browse").min_size(vec2(browse, 24.0)));
                    if button.clicked() {
                        self.ask(Purpose::PictureOf(id));
                    }
                    button
                });
            }
            Source::Text(text) => {
                field(ui, "Text", |ui| {
                    // One of its own for each source, or undoing would bring back the text of another.
                    ui.add(TextEdit::multiline(&mut text.text).id_salt(id).desired_width(ui.available_width()).desired_rows(3).char_limit(4000))
                });
                choose(ui, "Font", &text.font.clone(), &mut |ui| {
                    for font in &found.fonts {
                        ui.selectable_value(&mut text.font, font.clone(), font);
                    }
                });
                field(ui, "Size", |ui| {
                    let size = ui.add(DragValue::new(&mut text.size).range(4.0..=2000.0).speed(1.0).max_decimals(0));
                    ui.checkbox(&mut text.bold, "Bold");
                    ui.checkbox(&mut text.italic, "Italic");
                    size
                });
                field(ui, "Color", |ui| ui.color_edit_button_srgb(&mut text.rgb));
            }
            Source::Color { rgb } => _ = field(ui, "Color", |ui| ui.color_edit_button_srgb(rgb)),
            Source::Desktop { device } | Source::Microphone { device } => {
                let list = if let Source::Desktop { .. } = before { &found.speakers } else { &found.microphones };
                device_choice(ui, list, device);
            }
        }
    }
}

fn choose_window(ui: &mut Ui, windows: &[rusty_win::desk::Window], program: &mut String, title: &mut String) {
    let mine = if program.is_empty() { "Choose a window".to_owned() } else { format!("[{program}]: {title}") };
    let mut list = |ui: &mut Ui| {
        ui.set_max_width(460.0);
        for window in windows {
            let label = format!("[{}]: {}", window.program, window.title);
            if ui.add(egui::Button::selectable(window.program == *program && window.title == *title, label).truncate()).clicked() {
                program.clone_from(&window.program);
                title.clone_from(&window.title);
            }
        }
        if windows.is_empty() {
            ui.label(quiet("No window is open."));
        }
    };
    field(ui, "Window", |ui| ComboBox::from_id_salt("window").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, &mut list).response);
}

/// Which device a sound comes from.
pub(super) fn device_choice(ui: &mut Ui, list: &[rusty_win::sound::Device], device: &mut Option<String>) {
    let mine = match device {
        None => "Default",
        Some(id) => list.iter().find(|d| d.id == *id).map_or("Not connected", |d| d.name.as_str()),
    };
    field(ui, "Device", |ui| {
        ComboBox::from_id_salt("device").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
            ui.selectable_value(device, None, "Default");
            for one in list {
                ui.selectable_value(device, Some(one.id.clone()), &one.name);
            }
        }).response
    });
}

/// As one is before anything is set. What was chosen to be shown stays.
fn usual(source: &Source) -> Source {
    match source {
        Source::Display { device, .. } => Source::Display { device: device.clone(), cursor: true },
        Source::Window { program, title, .. } => Source::Window { program: program.clone(), title: title.clone(), cursor: true },
        Source::Text(text) => Source::Text(Text { text: text.text.clone(), ..Text::default() }),
        Source::Color { .. } => Source::Color { rgb: [0x5C, 0x8B, 0xFF] },
        Source::Desktop { .. } | Source::Microphone { .. } => on_device(source, None),
        Source::Webcam { .. } | Source::Picture { .. } | Source::Program { .. } => source.clone(),
    }
}

/// The strip below the preview: the source that is chosen.
impl Desk {
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        ui.painter().rect_filled(ui.max_rect(), 4, tone().panel);
        ui.add_space(8.0);
        let chosen = self.chosen.and_then(|id| self.project.layer(id)).and_then(|l| self.project.input(l.input)).cloned();
        let Some(input) = chosen else {
            ui.label(quiet("No source selected"));
            return;
        };
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
        look::icon(ui.painter(), rect, super::sources::icon_of(&input.source), tone().dim);
        let (rect, _) = ui.allocate_exact_size(vec2(170f32.min(ui.available_width() * 0.4), 24.0), Sense::hover());
        look::short_text(ui.painter(), Rect::left_center(&rect), rect.width(), &input.name, egui::FontId::proportional(13.0), tone().text);
        if ui.button("Properties").clicked() {
            self.open_properties(input.id);
        }
        if ui.button("Filters").clicked() {
            self.open_filters(input.id);
        }
    }
}
