//! The scenes, as a list or as live pictures.

use egui::{CornerRadius, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use rusty_core::project::Id;

use super::dialogs::Sure;
use super::docks::with_tools;
use super::{Desk, Named, context_menu, show_picture};
use crate::look::{self, Icon, tone};

const ROW: f32 = 24.0;
/// How wide a picture is at least.
const TILE: f32 = 110.0;

impl Desk {
    pub(super) fn scenes(&mut self, ui: &mut Ui) {
        let (list, tools) = with_tools(ui);
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        let scenes: Vec<(Id, String)> = self.project.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(3.0)), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, if self.prefs.scene_grid { 4.0 } else { 0.0 });
                if self.prefs.scene_grid {
                    let shape = self.project.canvas.1 as f32 / self.project.canvas.0 as f32;
                    let columns = (ui.available_width() / TILE).floor().max(1.0) as usize;
                    let wide = (ui.available_width() - 4.0 * columns as f32) / columns as f32;
                    // One that stands upright would fill the whole dock otherwise.
                    let size = vec2(wide, (wide * shape).min(140.0) + 22.0);
                    for row in scenes.chunks(columns) {
                        ui.horizontal(|ui| row.iter().for_each(|(id, name)| self.scene(ui, *id, name, size)));
                    }
                } else {
                    let size = vec2(ui.available_width(), ROW);
                    scenes.iter().for_each(|(id, name)| self.scene(ui, *id, name, size));
                }
            });
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let on = self.project.current;
            let at = scenes.iter().position(|(id, _)| *id == on).unwrap_or(0);
            if look::icon_button(ui, Icon::Add, "Add Scene").clicked() {
                self.add_scene();
            }
            if ui.add_enabled_ui(scenes.len() > 1, |ui| look::icon_button(ui, Icon::Remove, "Remove Scene")).inner.clicked() {
                self.dialogs.sure = Some(Sure::RemoveScene(on));
            }
            for (icon, tip, can, to) in [(Icon::Up, "Move Scene Up", at > 0, at.saturating_sub(1)), (Icon::Down, "Move Scene Down", at + 1 < scenes.len(), at + 1)] {
                if ui.add_enabled_ui(can, |ui| look::icon_button(ui, icon, tip)).inner.clicked() {
                    self.project.move_scene(on, to);
                }
            }
        });
    }

    /// Adds one, and its name can be typed at once.
    fn add_scene(&mut self) {
        let id = self.project.add_scene();
        self.choose(None);
        let name = self.project.scene().name.clone();
        self.rename(Named::Scene(id), &name);
    }

    fn scene(&mut self, ui: &mut Ui, id: Id, name: &str, size: egui::Vec2) {
        let on = self.project.current == id;
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, name));
        let live = self.on_program(id);
        if live {
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_description("Your viewers see this scene"));
        }
        let hot = response.hovered() || response.has_focus();
        let line = rect.with_min_y(rect.bottom() - ROW.min(22.0).max(size.y.min(ROW)));
        if self.prefs.scene_grid {
            let room = rect.with_max_y(line.top()).shrink(2.0);
            let shape = self.project.canvas.1 as f32 / self.project.canvas.0 as f32;
            let seen = Rect::from_center_size(room.center(), vec2((room.height() / shape).min(room.width()), room.height().min(room.width() * shape)));
            show_picture(ui, seen, u64::from(id), self.view.thumbs.contains_key(&id));
            if on || hot || live {
                ui.painter().rect_stroke(rect.shrink(1.0), CornerRadius::same(4), Stroke::new(2.0, if live { tone().live } else if on { tone().select } else { tone().raised }), StrokeKind::Inside);
            }
        }
        if on || hot {
            ui.painter().rect_filled(line, CornerRadius::same(3), if on { tone().select } else { tone().raised.gamma_multiply(0.6) });
        }
        if live {
            ui.painter().rect_filled(line.with_max_x(line.left() + 3.0), CornerRadius::same(1), tone().live);
        }
        if self.naming.as_ref().is_some_and(|n| n.of == Named::Scene(id)) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(line.shrink2(vec2(2.0, 0.0))), |ui| self.name_field(ui, Named::Scene(id), line.width() - 4.0));
        } else {
            look::short_text(ui.painter(), pos2(line.left() + 6.0, line.center().y), line.width() - 10.0, name, egui::FontId::proportional(13.0), tone().text);
        }
        if response.clicked() || response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)) {
            self.show_scene(id);
        }
        if response.double_clicked() && self.prefs.studio.on {
            if self.prefs.studio.double {
                self.take();
            }
        } else if response.double_clicked() || response.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) {
            self.rename(Named::Scene(id), name);
        }
        // It goes where the mouse is as soon as that is over another one.
        if response.dragged() && !rect.contains(ui.input(|i| i.pointer.latest_pos()).unwrap_or(rect.center())) {
            let at = self.project.scenes.iter().position(|s| s.id == id).unwrap_or(0);
            let to = ui.input(|i| i.pointer.latest_pos()).unwrap_or(rect.center());
            let columns = if self.prefs.scene_grid { ((ui.available_rect_before_wrap().width() + size.x) / size.x).floor().max(1.0) as isize } else { 1 };
            let (dx, dy) = ((to.x - rect.left()).div_euclid(size.x) as isize, (to.y - rect.top()).div_euclid(size.y) as isize);
            let by = dy * columns + if columns > 1 { dx } else { 0 };
            self.project.move_scene(id, (at as isize + by).clamp(0, self.project.scenes.len() as isize - 1) as usize);
        }
        context_menu(ui, &response).show(|ui| {
            if ui.button("Rename").clicked() {
                self.rename(Named::Scene(id), name);
            }
            if ui.button("Duplicate").clicked() {
                self.project.duplicate_scene(id);
                self.choose(None);
            }
            if ui.add_enabled(self.project.scenes.len() > 1, egui::Button::new("Remove")).clicked() {
                self.dialogs.sure = Some(Sure::RemoveScene(id));
            }
            ui.separator();
            let at = self.project.scenes.iter().position(|s| s.id == id).unwrap_or(0);
            let last = self.project.scenes.len() - 1;
            for (name, can, to) in [("Move Up", at > 0, at.saturating_sub(1)), ("Move Down", at < last, at + 1), ("Move to Top", at > 0, 0), ("Move to Bottom", at < last, last)] {
                if ui.add_enabled(can, egui::Button::new(name)).clicked() {
                    self.project.move_scene(id, to);
                }
            }
            ui.separator();
            self.filters_menu(ui, id);
            ui.menu_button("Transition Override", |ui| self.override_menu(ui, id));
            self.projector_menu(ui, "Scene", crate::stage::Shows::Scene(id));
            ui.separator();
            ui.checkbox(&mut self.prefs.scene_grid, "Grid Mode");
        });
    }
}
