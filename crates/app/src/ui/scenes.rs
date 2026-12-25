//! The scenes, as live pictures. The one that is on has the frame.

use egui::{CornerRadius, Key, Modifiers, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{Desk, Named, context_menu, show_picture, title};
use crate::look::{self, BONE, HOVER, Icon, LICHEN, PATINA};

impl Desk {
    pub(super) fn scenes(&mut self, ui: &mut Ui) {
        look::plate().show(ui, |ui| {
            title(ui, "Scenes", |ui| {
                if look::icon_button(ui, Icon::Add, "Add a scene").clicked() {
                    self.project.add_scene();
                    self.chosen = None;
                }
            });
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let scenes: Vec<(u32, String)> = self.project.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
                let last = scenes.len() - 1;
                for (at, (id, name)) in scenes.into_iter().enumerate() {
                    self.scene(ui, at, id, &name, last);
                }
            });
        });
    }

    fn scene(&mut self, ui: &mut Ui, at: usize, id: u32, name: &str, last: usize) {
        let on = self.project.current == id;
        let width = ui.available_width() - 4.0;
        let shape = self.project.canvas.1 as f32 / self.project.canvas.0 as f32;
        // One that stands upright would fill the whole side otherwise.
        let high = (width * shape).min(150.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, high + 28.0), Sense::click());
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, name));
        let picture = egui::Rect::from_min_size(rect.min + vec2(2.0, 2.0), vec2(width - 4.0, high - 2.0));
        let seen = egui::Rect::from_center_size(picture.center(), vec2((picture.height() / shape).min(picture.width()), picture.height().min(picture.width() * shape)));
        show_picture(ui, picture, u64::from(id), false);
        show_picture(ui, seen, u64::from(id), self.view.thumbs.contains_key(&id));
        let edge = if on { Stroke::new(2.0, PATINA) } else if response.hovered() || response.has_focus() { Stroke::new(1.0, LICHEN) } else { Stroke::new(1.0, HOVER) };
        ui.painter().rect_stroke(picture, CornerRadius::same(3), edge, StrokeKind::Outside);
        let below = egui::Rect::from_min_max(pos2(picture.left(), picture.bottom() + 2.0), rect.max);
        if self.naming.as_ref().is_some_and(|n| n.of == Named::Scene(id)) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(below), |ui| self.name_field(ui, Named::Scene(id), below.width()));
        } else {
            look::short_text(ui.painter(), pos2(below.left() + 2.0, below.center().y), below.width() - 4.0, name, egui::FontId::proportional(14.0), if on { BONE } else { LICHEN });
        }
        if response.clicked() && !on {
            self.project.current = id;
            self.chosen = None;
        }
        let key = |key| response.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if response.double_clicked() || key(Key::F2) {
            self.rename(Named::Scene(id), name);
        }
        context_menu(ui, &response).show(|ui| {
            if ui.button("Rename").clicked() {
                self.rename(Named::Scene(id), name);
            }
            if ui.button("Duplicate").clicked() {
                self.project.duplicate_scene(id);
                self.chosen = None;
            }
            ui.add_enabled_ui(at > 0, |ui| {
                if ui.button("Move up").clicked() {
                    self.project.move_scene(id, at - 1);
                }
            });
            ui.add_enabled_ui(at < last, |ui| {
                if ui.button("Move down").clicked() {
                    self.project.move_scene(id, at + 1);
                }
            });
            ui.separator();
            ui.add_enabled_ui(last > 0, |ui| {
                if ui.button("Remove").clicked() {
                    self.project.remove_scene(id);
                    self.chosen = None;
                }
            });
        });
    }
}
