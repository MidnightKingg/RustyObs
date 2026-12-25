//! What the scene shows, the topmost first, and below it everything about the one that is chosen.

use std::path::PathBuf;

use egui::{ComboBox, CornerRadius, DragValue, Popup, Rect, Response, RichText, Sense, Slider, TextEdit, Ui, pos2, vec2};
use rusty_core::geometry::{Handle, Rect as Room};
use rusty_core::project::{Id, Layer, Source, Text};
use rusty_win::draw;

use super::{Desk, Named, Purpose, context_menu, quiet, title};
use crate::look::{self, BONE, GLOW, Icon, LICHEN, PATINA, RAISED};

const ROW: f32 = 30.0;

fn icon_of(source: &Source) -> Icon {
    match source {
        Source::Display { .. } => Icon::Display,
        Source::Window { .. } => Icon::Window,
        Source::Webcam { .. } => Icon::Webcam,
        Source::Picture { .. } => Icon::Picture,
        Source::Text(_) => Icon::Text,
        Source::Color { .. } => Icon::Color,
        Source::Desktop { .. } => Icon::Heard,
        Source::Microphone { .. } => Icon::Microphone,
    }
}

impl Desk {
    pub(super) fn sources(&mut self, ui: &mut Ui) {
        look::plate().show(ui, |ui| {
            title(ui, "Sources", |ui| {
                let add = look::icon_button(ui, Icon::Add, "Add a source");
                Popup::menu(&add).show(|ui| self.add_menu(ui));
            });
            let rows = self.project.scene().layers.len();
            let list = (rows as f32 * ROW).clamp(ROW * 3.0, (ui.available_height() * 0.45).max(ROW * 3.0));
            egui::ScrollArea::vertical().id_salt("list").auto_shrink(false).max_height(list).show(ui, |ui| self.list(ui));
            ui.add_space(4.0);
            ui.separator();
            egui::ScrollArea::vertical().id_salt("chosen").auto_shrink(false).show(ui, |ui| match self.chosen {
                Some(id) => self.inspect(ui, id),
                None => {
                    ui.label(quiet(if rows == 0 { "Sources are what a scene shows: a display, a window, a webcam, a picture, a text." } else { "Choose a source here or on the canvas to change it." }));
                }
            });
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let layers: Vec<Layer> = self.project.scene().layers.iter().rev().cloned().collect();
        let top = ui.cursor().top();
        let mut moved = None;
        for layer in &layers {
            let Some(input) = self.project.input(layer.input) else { continue };
            let (name, icon) = (input.name.clone(), icon_of(&input.source));
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
            let chosen = self.chosen == Some(layer.id);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, chosen, &name));
            if chosen || response.hovered() || response.has_focus() {
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), if chosen { RAISED } else { RAISED.gamma_multiply(0.5) });
            }
            if chosen {
                ui.painter().rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 5.0), vec2(3.0, ROW - 10.0)), CornerRadius::same(1), PATINA);
            }
            let trouble = self.troubles.1.get(&layer.input).cloned();
            let ink = if trouble.is_some() { GLOW } else if layer.visible { BONE } else { LICHEN.gamma_multiply(0.7) };
            look::icon(ui.painter(), Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(16.0, 16.0)), icon, ink);
            let words = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top()), pos2(rect.right() - 58.0, rect.bottom()));
            let naming = self.naming.as_ref().is_some_and(|n| n.of == Named::Input(layer.input)) && chosen;
            if naming {
                ui.scope_builder(egui::UiBuilder::new().max_rect(words.shrink2(vec2(0.0, 3.0))), |ui| self.name_field(ui, Named::Input(layer.input), words.width()));
            } else {
                look::short_text(ui.painter(), words.left_center(), words.width(), &name, egui::FontId::proportional(14.0), ink);
            }
            let buttons = Rect::from_min_max(pos2(rect.right() - 56.0, rect.top() + 2.0), rect.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(buttons).layout(egui::Layout::left_to_right(egui::Align::Min)), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let (icon, tip) = if layer.visible { (Icon::Seen, "Hide") } else { (Icon::Hidden, "Show") };
                let see = look::icon_toggle(ui, icon, &format!("{tip} {name}"), if layer.visible { LICHEN } else { LICHEN.gamma_multiply(0.6) });
                let (icon, tip) = if layer.locked { (Icon::Locked, "Unlock") } else { (Icon::Open, "Lock") };
                let lock = look::icon_toggle(ui, icon, &format!("{tip} {name}"), if layer.locked { GLOW } else { LICHEN.gamma_multiply(0.6) });
                if let Some(layer) = self.project.layer_mut(layer.id) {
                    layer.visible ^= see.clicked();
                    layer.locked ^= lock.clicked();
                }
            });
            if response.clicked() || response.secondary_clicked() || response.drag_started() {
                self.chosen = Some(layer.id);
            }
            if response.has_focus() {
                self.focused = true;
                // The arrows move what is chosen, not the focus.
                let arrows = egui::EventFilter { horizontal_arrows: chosen, vertical_arrows: chosen, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
            }
            if response.double_clicked() || response.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
                self.chosen = Some(layer.id);
                self.rename(Named::Input(layer.input), &name);
            }
            if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                // Counted from the bottom in the scene, from the top here.
                let row = ((at.y - top) / ROW).floor().clamp(0.0, (layers.len() - 1) as f32) as usize;
                moved = Some((layer.id, layers.len() - 1 - row));
            }
            let id = layer.id;
            let input = layer.input;
            let response = match trouble {
                Some(why) => response.on_hover_text(why),
                None => response,
            };
            context_menu(ui, &response).show(|ui| {
                if ui.button("Rename").clicked() {
                    self.rename(Named::Input(input), &name);
                }
                self.layer_menu(ui, id);
            });
        }
        if let Some((id, to)) = moved {
            self.project.move_layer(id, to);
        }
    }

    fn add_menu(&mut self, ui: &mut Ui) {
        let found = self.devices.found();
        ui.menu_button("Display", |ui| {
            for display in &found.displays {
                if ui.button(&display.label).clicked() {
                    self.add(Source::Display { device: display.device.clone(), cursor: true }, None);
                }
            }
        });
        ui.menu_button("Window", |ui| {
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for window in &found.windows {
                    let mut label: String = window.title.chars().take(60).collect();
                    if label.len() < window.title.len() {
                        label.push('…');
                    }
                    if ui.button(label).on_hover_text(&window.program).clicked() {
                        self.add(Source::Window { program: window.program.clone(), title: window.title.clone(), cursor: true }, None);
                    }
                }
                if found.windows.is_empty() {
                    ui.label(quiet("No window is open."));
                }
            });
        });
        ui.menu_button("Webcam", |ui| {
            for webcam in &found.webcams {
                if ui.button(&webcam.name).clicked() {
                    let whole = self.project.whole();
                    let (w, h) = (whole.w / 3.0, whole.h / 3.0);
                    self.add(Source::Webcam { device: webcam.id.clone() }, Some(Room::new(whole.w - w, whole.h - h, w, h)));
                }
            }
            if found.webcams.is_empty() {
                ui.label(quiet("No webcam is connected."));
            }
        });
        if ui.button("Picture…").clicked() {
            self.ask(Purpose::NewPicture);
        }
        if ui.button("Text").clicked() {
            let text = Text::default();
            let place = draw::text_size(&text).ok().map(|(w, h)| Room::around(self.project.whole().centre(), w as f32, h as f32));
            self.add(Source::Text(text), place);
        }
        if ui.button("Color").clicked() {
            self.add(Source::Color { rgb: [0x6F, 0xB8, 0xA2] }, None);
        }
        let others: Vec<(Id, String)> = self.project.inputs.iter().filter(|i| !i.source.is_sound()).map(|i| (i.id, i.name.clone())).collect();
        if !others.is_empty() {
            ui.separator();
            ui.menu_button("One there already is", |ui| {
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    for (id, name) in others {
                        if ui.button(name).clicked() {
                            let place = self.project.scenes.iter().flat_map(|s| &s.layers).find(|l| l.input == id).map(|l| l.place);
                            self.chosen = Some(self.project.show_input(id, place.unwrap_or(self.project.whole())));
                        }
                    }
                });
            });
        }
    }

    /// Puts something new on top of the scene; without a place, over the whole canvas.
    pub(super) fn add(&mut self, source: Source, place: Option<Room>) {
        let place = place.unwrap_or(self.project.whole());
        self.chosen = self.project.add_input(source, place).or(self.chosen);
    }

    pub(super) fn add_picture(&mut self, file: PathBuf) {
        let whole = self.project.whole();
        match draw::picture_size(&file) {
            Ok((w, h)) => {
                let (w, h) = (w as f32, h as f32);
                // As large as it is, or as fits.
                let place = if w > whole.w || h > whole.h { whole.fitting(w, h) } else { Room::around(whole.centre(), w, h) };
                self.add(Source::Picture { file }, Some(place));
            }
            Err(e) => self.notice(format!("{} cannot be shown: {}", file.display(), rusty_win::say(&e))),
        }
    }

    pub(super) fn change_picture(&mut self, id: Id, new: PathBuf) {
        if let Some(input) = self.project.input_mut(id)
            && let Source::Picture { file } = &mut input.source
        {
            *file = new;
        }
    }

    fn inspect(&mut self, ui: &mut Ui, id: Id) {
        let Some(input) = self.project.layer(id).and_then(|l| self.project.input(l.input)).cloned() else { return };
        ui.spacing_mut().slider_width = (ui.available_width() - 170.0).max(60.0);
        if let Some(why) = self.troubles.1.get(&input.id) {
            ui.add(egui::Label::new(RichText::new(why).color(GLOW).text_style(egui::TextStyle::Small)).wrap());
        }
        let mut source = input.source.clone();
        self.inspect_source(ui, input.id, &mut source);
        if source != input.source {
            if let (Source::Text(old), Source::Text(new)) = (&input.source, &source) {
                self.keep_scale(input.id, old, new);
            }
            if let Some(input) = self.project.input_mut(input.id) {
                input.source = source;
            }
        }
        ui.add_space(6.0);
        self.inspect_place(ui, id);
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

    fn inspect_source(&mut self, ui: &mut Ui, id: Id, source: &mut Source) {
        let found = self.devices.found();
        let wide = ui.available_width();
        match source {
            Source::Display { device, cursor } => {
                let mine = found.displays.iter().find(|d| d.device == *device).map_or("Not connected", |d| d.label.as_str());
                field(ui, "Display", |ui| {
                    ComboBox::from_id_salt("display").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
                        for display in &found.displays {
                            ui.selectable_value(device, display.device.clone(), &display.label);
                        }
                    }).response
                });
                field(ui, "Mouse pointer", |ui| look::switch(ui, cursor, "Mouse pointer"));
            }
            Source::Window { program, title, cursor } => {
                field(ui, "Window", |ui| {
                    ComboBox::from_id_salt("window").width(ui.available_width()).selected_text(title.as_str()).truncate().show_ui(ui, |ui| {
                        ui.set_max_width(420.0);
                        for window in &found.windows {
                            if ui.selectable_label(window.program == *program && window.title == *title, &window.title).clicked() {
                                program.clone_from(&window.program);
                                title.clone_from(&window.title);
                            }
                        }
                    }).response
                });
                field(ui, "Mouse pointer", |ui| look::switch(ui, cursor, "Mouse pointer"));
            }
            Source::Webcam { device } => {
                let mine = found.webcams.iter().find(|d| d.id == *device).map_or("Not connected", |d| d.name.as_str());
                field(ui, "Webcam", |ui| {
                    ComboBox::from_id_salt("webcam").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
                        for webcam in &found.webcams {
                            ui.selectable_value(device, webcam.id.clone(), &webcam.name);
                        }
                    }).response
                });
            }
            Source::Picture { file } => {
                let name = file.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                field(ui, "File", |ui| {
                    let button = ui.add(egui::Button::new(name).truncate().min_size(vec2(ui.available_width(), 26.0))).on_hover_text(file.display().to_string());
                    if button.clicked() {
                        self.ask(Purpose::PictureOf(id));
                    }
                    button
                });
            }
            Source::Text(text) => {
                let label = ui.label(quiet("What it says"));
                // One of its own for each source, or undoing would bring back the text of another.
                ui.add(TextEdit::multiline(&mut text.text).id_salt(id).desired_width(wide).desired_rows(2).char_limit(4000)).labelled_by(label.id);
                field(ui, "Font", |ui| {
                    ComboBox::from_id_salt("font").width(ui.available_width()).selected_text(text.font.as_str()).truncate().show_ui(ui, |ui| {
                        for font in &found.fonts {
                            ui.selectable_value(&mut text.font, font.clone(), font);
                        }
                    }).response
                });
                field(ui, "Size", |ui| ui.add(DragValue::new(&mut text.size).range(4.0..=2000.0).speed(1.0).max_decimals(0)));
                field(ui, "Bold", |ui| look::switch(ui, &mut text.bold, "Bold"));
                field(ui, "Italic", |ui| look::switch(ui, &mut text.italic, "Italic"));
                field(ui, "Color", |ui| ui.color_edit_button_srgb(&mut text.rgb));
            }
            Source::Color { rgb } => field(ui, "Color", |ui| ui.color_edit_button_srgb(rgb)),
            Source::Desktop { .. } | Source::Microphone { .. } => {}
        }
    }

    fn inspect_place(&mut self, ui: &mut Ui, id: Id) {
        let Some(mut layer) = self.project.layer(id).cloned() else { return };
        let size = self.size_of(&layer);
        ui.add_enabled_ui(!layer.locked, |ui| {
            let number = |ui: &mut Ui, value: &mut f32, name: &str, least: f32| {
                let text = ui.label(quiet(name));
                ui.add(DragValue::new(value).range(least..=99_999.0).speed(1.0).max_decimals(0)).labelled_by(text.id);
            };
            egui::Grid::new("place").num_columns(4).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                number(ui, &mut layer.place.x, "Left", -99_999.0);
                number(ui, &mut layer.place.y, "Top", -99_999.0);
                ui.end_row();
                number(ui, &mut layer.place.w, "Width", 1.0);
                number(ui, &mut layer.place.h, "Height", 1.0);
                ui.end_row();
            });
            field(ui, "Turned", |ui| ui.add(Slider::new(&mut layer.degrees, 0.0..=360.0).suffix("°").max_decimals(0)));
            let mut seen = layer.opacity * 100.0;
            field(ui, "Opacity", |ui| ui.add(Slider::new(&mut seen, 0.0..=100.0).suffix("%").max_decimals(0)));
            if seen != layer.opacity * 100.0 {
                layer.opacity = (seen / 100.0).clamp(0.0, 1.0);
            }
            if let Some(size) = size {
                field(ui, "Stretch", |ui| look::switch(ui, &mut layer.stretch, "Stretch").on_hover_text("Fills its place, whatever that does to its shape"));
                egui::Grid::new("crop").num_columns(4).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                    let cut = |ui: &mut Ui, value: &mut u32, name: &str, most: u32| {
                        let text = ui.label(quiet(name));
                        // A picture that is smaller for a moment does not change what was set.
                        let field = DragValue::new(value).range(0..=most.saturating_sub(1)).clamp_existing_to_range(false).speed(1.0);
                        ui.add(field).labelled_by(text.id);
                    };
                    cut(ui, &mut layer.crop.left, "Cut left", size.0.saturating_sub(layer.crop.right));
                    cut(ui, &mut layer.crop.right, "Cut right", size.0.saturating_sub(layer.crop.left));
                    ui.end_row();
                    cut(ui, &mut layer.crop.top, "Cut top", size.1.saturating_sub(layer.crop.bottom));
                    cut(ui, &mut layer.crop.bottom, "Cut bottom", size.1.saturating_sub(layer.crop.top));
                    ui.end_row();
                });
                ui.label(quiet("On the canvas: Shift lets the shape go, Alt cuts, Ctrl does not snap."));
            }
        });
        if let Some(old) = self.project.layer_mut(id) {
            *old = layer;
        }
    }
}

/// A name on the left, and what it is on the right.
pub(super) fn field(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui) -> Response) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(92.0, 26.0), Sense::hover());
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let label = left.add(egui::Label::new(RichText::new(name).size(13.5).color(LICHEN)).truncate());
        contents(ui).labelled_by(label.id);
    });
}
