//! What the scene shows, the topmost first.

use egui::{CornerRadius, Rect, Response, RichText, Sense, Ui, pos2, vec2};
use rusty_core::project::{Layer, Source};

use super::docks::{hint, with_tools};
use super::menus::Order;
use super::{Desk, Named, context_menu};
use crate::look::{self, Icon, tone};

const ROW: f32 = 26.0;

pub(super) fn icon_of(source: &Source) -> Icon {
    match source {
        Source::Display { .. } => Icon::Display,
        Source::Window { .. } => Icon::Window,
        Source::Webcam { .. } => Icon::Webcam,
        Source::Picture { .. } => Icon::Picture,
        Source::Text(_) => Icon::Text,
        Source::Color { .. } => Icon::Color,
        Source::Desktop { .. } => Icon::Heard,
        Source::Microphone { .. } => Icon::Microphone,
        Source::Program { .. } => Icon::Application,
    }
}

impl Desk {
    pub(super) fn sources(&mut self, ui: &mut Ui) {
        let (list, tools) = with_tools(ui);
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        if self.project.scene().layers.is_empty() {
            hint(ui, list, "You don't have any sources. Click the + button below to add one, or drop an image on the window.");
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(3.0)), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.list(ui));
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if look::icon_button(ui, Icon::Add, "Add Source").clicked() {
                self.add_source();
            }
            let layers = &self.project.scene().layers;
            let chosen = self.chosen.and_then(|id| layers.iter().position(|l| l.id == id).map(|at| (id, layers[at].input, layers[at].locked, at)));
            let (id, input, locked, at) = chosen.unwrap_or((0, 0, true, 0));
            let (there, last) = (chosen.is_some(), layers.len().saturating_sub(1));
            let button = |ui: &mut Ui, can: bool, icon: Icon, tip: &str| ui.add_enabled_ui(can, |ui| look::icon_button(ui, icon, tip)).inner.clicked();
            if button(ui, there && !locked, Icon::Remove, "Remove Source") {
                self.remove_layer(id);
            }
            if button(ui, there, Icon::Settings, "Source Properties") {
                self.open_properties(input);
            }
            if button(ui, there, Icon::Filters, "Source Filters") {
                self.open_filters(input);
            }
            if button(ui, there && at < last, Icon::Up, "Move Source Up") {
                self.order(id, Order::Up);
            }
            if button(ui, there && at > 0, Icon::Down, "Move Source Down") {
                self.order(id, Order::Down);
            }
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
                ui.painter().rect_filled(rect, CornerRadius::same(3), if chosen { tone().select } else { tone().raised.gamma_multiply(0.6) });
            }
            let trouble = self.troubles.1.get(&layer.input).filter(|why| !why.is_empty()).cloned();
            let faint = if chosen { tone().text } else { tone().dim };
            let ink = if trouble.is_some() { tone().warn } else if layer.visible { tone().text } else { faint.gamma_multiply(0.7) };
            let mut left = rect.left() + 6.0;
            if self.prefs.source_icons {
                look::icon(ui.painter(), Rect::from_center_size(pos2(left + 9.0, rect.center().y), vec2(16.0, 16.0)), icon, ink);
                left += 24.0;
            }
            let words = Rect::from_min_max(pos2(left, rect.top()), pos2(rect.right() - 54.0, rect.bottom()));
            if self.naming.as_ref().is_some_and(|n| n.of == Named::Input(layer.input)) && chosen {
                ui.scope_builder(egui::UiBuilder::new().max_rect(words.shrink2(vec2(0.0, 1.0))), |ui| self.name_field(ui, Named::Input(layer.input), words.width()));
            } else {
                look::short_text(ui.painter(), words.left_center(), words.width(), &name, egui::FontId::proportional(13.0), ink);
            }
            let buttons = Rect::from_min_max(pos2(rect.right() - 52.0, rect.top() + 1.0), rect.max);
            ui.scope_builder(egui::UiBuilder::new().id_salt(layer.id).max_rect(buttons).layout(egui::Layout::left_to_right(egui::Align::Min)), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let (icon, tip) = if layer.visible { (Icon::Seen, "Hide") } else { (Icon::Hidden, "Show") };
                let see = look::icon_toggle(ui, icon, &format!("{tip} {name}"), if layer.visible { faint } else { faint.gamma_multiply(0.6) });
                let (icon, tip) = if layer.locked { (Icon::Locked, "Unlock") } else { (Icon::Open, "Lock") };
                let lock = look::icon_toggle(ui, icon, &format!("{tip} {name}"), if layer.locked { tone().text } else { faint.gamma_multiply(0.6) });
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
            if response.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
                self.chosen = Some(layer.id);
                self.rename(Named::Input(layer.input), &name);
            }
            if response.double_clicked() {
                self.open_properties(layer.input);
            }
            if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                // Counted from the bottom in the scene, from the top here.
                let row = ((at.y - top) / ROW).floor().clamp(0.0, (layers.len() - 1) as f32) as usize;
                moved = Some((layer.id, layers.len() - 1 - row));
            }
            let response = match trouble {
                Some(why) => response.on_hover_text(why),
                None => response,
            };
            context_menu(ui, &response).show(|ui| self.source_menu(ui, layer.id));
        }
        if let Some((id, to)) = moved {
            self.project.move_layer(id, to);
        }
    }
}

/// A name on the left, and what it is on the right.
pub(super) fn field(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui) -> Response) -> Response {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2((ui.available_width() * 0.3).clamp(80.0, 170.0), 24.0), Sense::hover());
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let label = left.add(egui::Label::new(RichText::new(name).color(tone().text)).truncate());
        contents(ui).labelled_by(label.id)
    })
    .inner
}
