//! The scenes, as a list or as live pictures.

use egui::{Color32, CornerRadius, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use umbercast_core::project::Id;

use super::dialogs::Sure;
use super::{Desk, Named, context_menu, round_picture};
use crate::look::{self, Icon, tone};

const ROW: f32 = 26.0;
/// How wide a picture is at least.
const TILE: f32 = 150.0;

/// A picture is as wide for each height as most canvases are. Others are seen in the middle of it.
const SHAPE: f32 = 9.0 / 16.0;

/// Where each scene is in the list.
struct Slots {
    from: Pos2,
    size: Vec2,
    gap: f32,
    columns: usize,
}

impl Slots {
    fn new(room: Rect, count: usize, pictures: bool) -> Self {
        let gap = if pictures { (6.0 * tone().space).round() } else { 1.0 };
        let (size, columns) = if !pictures {
            (vec2(room.width(), ROW), 1)
        } else if room.width() > room.height() * 2.5 {
            // One line beside each other, as in a panel below the preview.
            let high = room.height().min(200.0);
            (vec2(high / SHAPE, high), count.max(1))
        } else {
            let columns = ((room.width() + gap) / (TILE + gap)).floor().max(1.0);
            let wide = (room.width() + gap) / columns - gap;
            (vec2(wide, wide * SHAPE), columns as usize)
        };
        Self { from: room.min, size, gap, columns }
    }

    fn at(&self, n: usize) -> Rect {
        let step = self.size + Vec2::splat(self.gap);
        Rect::from_min_size(self.from + step * vec2((n % self.columns) as f32, (n / self.columns) as f32), self.size)
    }

    fn whole(&self, count: usize) -> Vec2 {
        (0..count).map(|n| self.at(n)).fold(Rect::from_min_size(self.from, vec2(0.0, 0.0)), Rect::union).size()
    }
}

impl Desk {
    pub(super) fn scenes(&mut self, ui: &mut Ui) {
        let (list, tools) = self.beside_title(ui, 4);
        let scenes: Vec<(Id, String)> = self.project.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
        let pictures = self.prefs.scene_grid;
        if !pictures {
            ui.painter().rect_filled(list, look::corners(), tone().sunk);
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(if pictures { list } else { list.shrink(3.0) }), |ui| {
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                let slots = Slots::new(ui.available_rect_before_wrap(), scenes.len(), pictures);
                let whole = slots.whole(scenes.len());
                scenes.iter().enumerate().for_each(|(n, (id, name))| self.scene(ui, *id, name, &slots, n, scenes.len()));
                ui.allocate_exact_size(whole, Sense::hover());
            });
        });
        Self::tools(ui, tools, |ui| {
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

    fn scene(&mut self, ui: &mut Ui, id: Id, name: &str, slots: &Slots, n: usize, count: usize) {
        let on = self.project.current == id;
        let slot = slots.at(n);
        let response = ui.interact(slot, ui.scope_id().with(("scene", id)), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, name));
        let live = self.on_program(id);
        if live {
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_description("Your viewers see this scene"));
        }
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        // After it was moved, it gets to its place smoothly. What is scrolled does not lag behind.
        let along = |axis: &str, to: f32| look::glide(ui.ctx(), response.id.with(axis), to);
        let rect = Rect::from_min_size(slots.from + vec2(along("x", slot.left() - slots.from.x), along("y", slot.top() - slots.from.y)), slot.size());
        let hot = look::eased(ui.ctx(), response.id.with("hot"), response.hovered() || response.has_focus());
        let chosen = look::eased(ui.ctx(), response.id.with("on"), on);
        let pictures = self.prefs.scene_grid;
        let line = if pictures { rect.with_min_y(rect.bottom() - 26.0) } else { rect };
        let ink = if pictures {
            let shape = self.project.canvas.1 as f32 / self.project.canvas.0 as f32;
            let fills = (shape - SHAPE).abs() < 0.01;
            if !fills {
                ui.painter().rect_filled(rect, look::corners(), tone().sunk);
            }
            let seen = if fills { rect } else { Rect::from_center_size(rect.center(), vec2((rect.height() / shape).min(rect.width()), rect.height().min(rect.width() * shape))) };
            round_picture(ui, seen, u64::from(id), self.view.thumbs.contains_key(&id), if fills { look::corners() } else { CornerRadius::ZERO });
            // Whatever is in the picture, the name on it can be read.
            let round = look::corners().se;
            ui.painter().rect_filled(line, CornerRadius { nw: 0, ne: 0, sw: round, se: round }, Color32::from_black_alpha(215).lerp_to_gamma(tone().select, chosen));
            let edge = if live { tone().live } else { tone().hover.lerp_to_gamma(tone().line, chosen) };
            let seen = if live { 1.0 } else { chosen.max(hot) };
            ui.painter().rect_stroke(rect, look::corners(), Stroke::new(2.0, edge.gamma_multiply(seen)), StrokeKind::Inside);
            Color32::WHITE.lerp_to_gamma(tone().text, chosen)
        } else {
            ui.painter().rect_filled(line, look::corners(), tone().raised.gamma_multiply(0.6 * hot).lerp_to_gamma(tone().select, chosen));
            tone().text
        };
        let mut words = line.with_min_x(line.left() + 8.0).with_max_x(line.right() - 6.0);
        if live {
            let badge = ui.painter().layout_no_wrap("ON AIR".into(), look::strong(10.0), look::ink_on(tone().live));
            let place = Rect::from_center_size(pos2(line.right() - 6.0 - badge.size().x / 2.0 - 5.0, line.center().y), badge.size() + vec2(10.0, 4.0));
            ui.painter().rect_filled(place, CornerRadius::same(3), tone().live);
            ui.painter().galley(place.min + vec2(5.0, 2.0), badge, Color32::WHITE);
            words.max.x = place.left() - 4.0;
        }
        if self.naming.as_ref().is_some_and(|n| n.of == Named::Scene(id)) {
            ui.scope_builder(egui::UiBuilder::new().id_salt(("name", id)).max_rect(line.shrink2(vec2(2.0, 1.0))), |ui| self.name_field(ui, Named::Scene(id), line.width() - 4.0));
        } else {
            look::short_text(ui.painter(), words.left_center(), words.width(), name, look::strong(13.0), ink);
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
        if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged())
            && let Some(to) = (0..count).find(|n| slots.at(*n).contains(at)).filter(|to| *to != n)
        {
            self.project.move_scene(id, to);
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
            ui.checkbox(&mut self.prefs.scene_grid, "Pictures");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenes_are_a_column_a_grid_or_a_line() {
        let room = |w: f32, h: f32| Rect::from_min_size(pos2(10.0, 20.0), vec2(w, h));
        let column = Slots::new(room(200.0, 600.0), 5, true);
        assert_eq!((column.columns, column.at(0).width(), column.at(1).left()), (1, 200.0, 10.0));
        let grid = Slots::new(room(400.0, 600.0), 5, true);
        assert_eq!((grid.columns, grid.at(1).right().round(), grid.at(2).left()), (2, 410.0, 10.0));
        let line = Slots::new(room(900.0, 130.0), 5, true);
        assert!(line.at(4).top() == 20.0 && line.at(0).height() == 130.0 && line.whole(5).x > 900.0);
        assert_eq!(Slots::new(room(200.0, 600.0), 5, false).at(2), Rect::from_min_size(pos2(10.0, 20.0 + 2.0 * (ROW + 1.0)), vec2(200.0, ROW)));
    }
}
