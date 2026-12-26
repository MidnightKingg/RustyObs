//! The filters of a source, a sound or a scene.

use egui::{ComboBox, CornerRadius, Popup, Rect, RichText, ScrollArea, Sense, Slider, TextEdit, Ui, pos2, vec2};
use rusty_core::filter::{Filter, Kind, Mask};
use rusty_core::project::{Id, Input};

use super::dialogs::{answers, leaves, window};
use super::docks::{hint, with_tools};
use super::sources::field;
use super::{Desk, Named, Purpose, context_menu, show_picture};
use crate::look::{self, Icon, tone};

const WIDE: f32 = 740.0;
const HIGH: f32 = 440.0;
const LIST: f32 = 224.0;
const ROW: f32 = 26.0;

pub(super) struct Sieves {
    /// The input or the scene they belong to.
    of: Id,
    chosen: Option<Id>,
}

/// The colours that screens behind people have.
const SCREENS: [(&str, [u8; 3]); 3] = [("Green", [0, 255, 0]), ("Blue", [0, 0, 255]), ("Magenta", [255, 0, 255])];

impl Desk {
    pub(super) fn open_filters(&mut self, of: Id) {
        self.dialogs.filters = Some(Sieves { of, chosen: None });
    }

    pub(super) fn copy_filters(&mut self, of: Id) {
        self.copied_filters = self.project.filters(of).to_vec();
    }

    /// The items of a menu about all filters of something.
    pub(super) fn filters_menu(&mut self, ui: &mut Ui, of: Id) {
        if ui.button("Filters").clicked() {
            self.open_filters(of);
        }
        if ui.add_enabled(!self.project.filters(of).is_empty(), egui::Button::new("Copy Filters")).clicked() {
            self.copy_filters(of);
        }
        if ui.add_enabled(self.fit(of), egui::Button::new("Paste Filters")).clicked() {
            self.paste_filters(of);
        }
    }

    /// Whether there are copied filters that this can have.
    pub(super) fn fit(&self, of: Id) -> bool {
        let (seen, heard) = self.project.input(of).map_or((true, false), |i| (!i.source.is_sound(), i.source.is_heard()));
        self.copied_filters.iter().any(|f| if f.kind.is_sound() { heard } else { seen })
    }

    pub(super) fn paste_filters(&mut self, of: Id) {
        self.project.paste_filters(of, &self.copied_filters);
    }

    pub(super) fn show_filters(&mut self, ui: &mut Ui) {
        let Some(mut sieves) = self.dialogs.filters.take() else { return };
        let of = sieves.of;
        let input = self.project.input(of).cloned();
        let scene = || self.project.scenes.iter().find(|s| s.id == of).map(|s| s.name.clone());
        let Some(name) = input.as_ref().map(|i| i.name.clone()).or_else(scene) else { return };
        let list = self.project.filters(of).to_vec();
        if !list.iter().any(|f| Some(f.id) == sieves.chosen) {
            sieves.chosen = list.first().map(|f| f.id);
        }
        let (mut open, mut answer) = (true, None);
        window(ui, &format!("Filters for \"{name}\""), "filters", WIDE).open(&mut open).show(ui.ctx(), |ui| {
            let (all, _) = ui.allocate_exact_size(vec2(WIDE, HIGH.min(ui.ctx().content_rect().height() - 160.0)), Sense::hover());
            let (left, right) = (all.with_max_x(all.left() + LIST), all.with_min_x(all.left() + LIST + 10.0));
            ui.scope_builder(egui::UiBuilder::new().id_salt("list").max_rect(left), |ui| self.filter_list(ui, &mut sieves, input.as_ref(), &list));
            ui.scope_builder(egui::UiBuilder::new().id_salt(("settings", sieves.chosen)).max_rect(right), |ui| {
                if !input.as_ref().is_some_and(|i| i.source.is_sound()) {
                    let (room, _) = ui.allocate_exact_size(vec2(ui.available_width(), 210.0), Sense::hover());
                    match &input {
                        Some(input) => self.input_picture(ui, input, room),
                        None => self.scene_picture(ui, of, room),
                    }
                    ui.add_space(4.0);
                }
                let Some(filter) = list.iter().find(|f| Some(f.id) == sieves.chosen) else { return };
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 10.0);
                    let mut kind = filter.kind.clone();
                    self.edit_filter(ui, of, filter.id, &mut kind);
                    if kind != filter.kind {
                        self.set_filter(of, filter.id, |f| f.kind = kind);
                    }
                });
            });
            ui.separator();
            answer = answers(ui, true, &["Close", "Defaults"]);
        });
        if let (Some(1), Some(id)) = (answer, sieves.chosen) {
            self.set_filter(of, id, |f| f.kind = f.kind.usual());
        }
        if open && answer != Some(0) && !(self.naming.is_none() && leaves(ui)) {
            self.dialogs.filters = Some(sieves);
        }
    }

    pub(super) fn set_filter(&mut self, of: Id, id: Id, how: impl FnOnce(&mut Filter)) {
        if let Some(filter) = self.project.filters_mut(of).and_then(|all| all.iter_mut().find(|f| f.id == id)) {
            how(filter);
        }
    }

    pub(super) fn scene_picture(&self, ui: &Ui, scene: Id, room: Rect) {
        ui.painter().rect_filled(room, 0, egui::Color32::BLACK);
        let whole = self.project.whole();
        let scale = (room.width() / whole.w).min(room.height() / whole.h);
        show_picture(ui, Rect::from_center_size(room.center(), vec2(whole.w, whole.h) * scale), u64::from(scene), self.view.thumbs.contains_key(&scene));
    }

    fn filter_list(&mut self, ui: &mut Ui, sieves: &mut Sieves, input: Option<&Input>, filters: &[Filter]) {
        let of = sieves.of;
        let (seen, heard) = input.map_or((true, false), |i| (!i.source.is_sound(), i.source.is_heard()));
        let (list, tools) = with_tools(ui);
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        if filters.is_empty() {
            hint(ui, list, "There are no filters yet. Click the + button below to add one. They are done from the top down.");
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(3.0)), |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                filters.iter().for_each(|filter| self.filter_row(ui, sieves, filter));
            });
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let add = look::icon_button(ui, Icon::Add, "Add Filter");
            Popup::menu(&add).show(|ui| {
                let kinds = Kind::for_sounds().into_iter().filter(|_| heard).chain(Kind::for_pictures().into_iter().filter(|_| seen));
                for (n, mut kind) in kinds.enumerate() {
                    if seen && heard && (n == 0 || n == Kind::for_sounds().len()) {
                        ui.label(super::quiet(if n == 0 { "Audio Filters" } else { "Video Filters" }));
                    }
                    if ui.button(kind.label()).clicked() {
                        if let Kind::Scale { width, height, .. } = &mut kind {
                            // As large as it is now, to begin with.
                            let (w, h) = self.view.sizes.get(&of).copied().unwrap_or(self.project.canvas);
                            (*width, *height) = (w as f32, h as f32);
                        }
                        sieves.chosen = self.project.add_filter(of, "", kind);
                    }
                }
            });
            let at = filters.iter().position(|f| Some(f.id) == sieves.chosen);
            let mut button = |icon: Icon, tip: &str, can: bool| ui.add_enabled_ui(can, |ui| look::icon_button(ui, icon, tip)).inner.clicked();
            let gone = button(Icon::Remove, "Remove Filter", at.is_some());
            let up = button(Icon::Up, "Move Filter Up", at.is_some_and(|at| at > 0));
            let down = button(Icon::Down, "Move Filter Down", at.is_some_and(|at| at + 1 < filters.len()));
            if let (Some(at), Some(all)) = (at, self.project.filters_mut(of)) {
                if gone {
                    all.remove(at);
                } else if up {
                    all.swap(at, at - 1);
                } else if down {
                    all.swap(at, at + 1);
                }
            }
        });
    }

    fn filter_row(&mut self, ui: &mut Ui, sieves: &mut Sieves, filter: &Filter) {
        let named = Named::Filter(sieves.of, filter.id);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let chosen = sieves.chosen == Some(filter.id);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, chosen, &filter.name));
        if chosen || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, CornerRadius::same(3), if chosen { tone().select } else { tone().raised.gamma_multiply(0.6) });
        }
        let words = Rect::from_min_max(pos2(rect.left() + 6.0, rect.top()), pos2(rect.right() - 30.0, rect.bottom()));
        if self.naming.as_ref().is_some_and(|n| n.of == named) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(words.shrink2(vec2(0.0, 1.0))), |ui| self.name_field(ui, named, words.width()));
        } else {
            let trouble = self.studio.filter_trouble(&filter.kind).is_some();
            let faint = if chosen { tone().text } else { tone().dim };
            let ink = if trouble { tone().warn } else if filter.on { tone().text } else { faint.gamma_multiply(0.7) };
            look::short_text(ui.painter(), words.left_center(), words.width(), &filter.name, egui::FontId::proportional(13.0), ink);
        }
        let eye = Rect::from_min_max(pos2(rect.right() - 27.0, rect.top() + 1.0), rect.max);
        ui.scope_builder(egui::UiBuilder::new().id_salt(filter.id).max_rect(eye), |ui| {
            let (icon, tip) = if filter.on { (Icon::Seen, "Turn Off") } else { (Icon::Hidden, "Turn On") };
            if look::icon_toggle(ui, icon, &format!("{tip} {}", filter.name), if chosen { tone().text } else { tone().dim }).clicked() {
                self.set_filter(sieves.of, filter.id, |f| f.on = !f.on);
            }
        });
        if response.clicked() || response.secondary_clicked() || response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)) {
            sieves.chosen = Some(filter.id);
        }
        if response.double_clicked() || response.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
            self.rename(named, &filter.name);
        }
        context_menu(ui, &response).show(|ui| {
            if ui.button("Rename").clicked() {
                self.rename(named, &filter.name);
            }
            if ui.button("Duplicate").clicked() {
                self.project.paste_filters(sieves.of, std::slice::from_ref(filter));
            }
            if ui.button("Remove").clicked() {
                self.project.filters_mut(sieves.of).into_iter().for_each(|all| all.retain(|f| f.id != filter.id));
            }
        });
    }

    /// Everything that can be set of one.
    fn edit_filter(&mut self, ui: &mut Ui, of: Id, id: Id, kind: &mut Kind) {
        if let Some(why) = self.studio.filter_trouble(kind) {
            ui.add(egui::Label::new(RichText::new(why).color(tone().warn)).wrap());
        }
        if let Some(file) = kind.file_mut() {
            field(ui, "File", |ui| {
                let browse = 82.0;
                let mut shown = file.display().to_string();
                ui.add(TextEdit::singleline(&mut shown).interactive(false).desired_width(ui.available_width() - browse - 6.0));
                let button = ui.add(egui::Button::new("Browse").min_size(vec2(browse, 24.0)));
                if button.clicked() {
                    self.ask(Purpose::FilterFile(of, id));
                }
                button
            });
        }
        let color = |ui: &mut Ui, name: &str, rgb: &mut [u8; 3]| _ = field(ui, name, |ui| ui.color_edit_button_srgb(rgb));
        match kind {
            Kind::ChromaKey { rgb, .. } | Kind::ColorKey { rgb, .. } => {
                field(ui, "Key Color", |ui| {
                    let button = ui.color_edit_button_srgb(rgb);
                    for (name, screen) in SCREENS {
                        if ui.selectable_label(*rgb == screen, name).clicked() {
                            *rgb = screen;
                        }
                    }
                    button
                });
            }
            Kind::Mask { how, .. } => {
                field(ui, "Type", |ui| {
                    let mine = Mask::ALL.iter().find(|(m, _)| m == how).map_or("", |(_, name)| name);
                    ComboBox::from_id_salt("mask").width(ui.available_width()).selected_text(mine).show_ui(ui, |ui| {
                        for (one, name) in Mask::ALL {
                            ui.selectable_value(how, one, name);
                        }
                    }).response
                });
            }
            Kind::Compressor { beside, .. } => {
                let others: Vec<(Id, String)> = self.project.sounds().filter(|i| i.id != of).map(|i| (i.id, i.name.clone())).collect();
                field(ui, "Sidechain/Ducking Source", |ui| {
                    let mine = beside.and_then(|id| others.iter().find(|(o, _)| *o == id)).map_or("None", |(_, name)| name.as_str());
                    ComboBox::from_id_salt("beside").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
                        ui.selectable_value(beside, None, "None");
                        for (id, name) in &others {
                            ui.selectable_value(beside, Some(*id), name);
                        }
                    }).response
                });
            }
            Kind::Denoise => _ = ui.add(egui::Label::new("Takes out what is not speech, such as fans and keys. There is nothing to set.").wrap()),
            Kind::Invert => _ = ui.add(egui::Label::new("Turns the sound wave upside down, for two microphones that cancel each other out. There is nothing to set.").wrap()),
            _ => {}
        }
        ui.spacing_mut().slider_width = (ui.available_width() * 0.7 - 100.0).max(60.0);
        for dial in kind.dials() {
            let decimals = if dial.most - dial.least > 200.0 { 0 } else { 2 };
            field(ui, dial.name, |ui| ui.add(Slider::new(dial.value, dial.least..=dial.most).suffix(dial.unit).max_decimals(decimals)));
        }
        match kind {
            Kind::Color { multiply, add, .. } => {
                color(ui, "Color Multiply", multiply);
                color(ui, "Color Add", add);
            }
            Kind::Mask { rgb, stretch, .. } => {
                color(ui, "Color", rgb);
                field(ui, "", |ui| ui.checkbox(stretch, "Stretch image (discard image aspect ratio)"));
            }
            Kind::Scroll { repeat, .. } => _ = field(ui, "", |ui| ui.checkbox(repeat, "Loop")),
            Kind::Scale { pixels, .. } => _ = field(ui, "", |ui| ui.checkbox(pixels, "Keep pixels sharp (Point)")),
            _ => {}
        }
    }
}
