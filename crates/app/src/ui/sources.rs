//! What the scene shows, the topmost first.

use egui::{CornerRadius, Rect, Response, RichText, Sense, Ui, pos2, vec2};
use rusty_core::project::{Id, Layer, Source};

use super::dialogs::Sure;
use super::docks::{hint, with_tools};
use super::menus::Order;
use super::{Desk, Named, context_menu};
use crate::look::{self, Icon, tone};

const ROW: f32 = 26.0;
/// How far what is in a group is to the right.
const INDENT: f32 = 26.0;

/// A line of the list.
pub(super) struct Row {
    pub layer: Layer,
    /// The layer of the group in which it is.
    pub holder: Option<Id>,
}

/// Where something is let go of.
struct Target {
    holder: Option<Id>,
    /// It is put above this one, or at the bottom.
    above: Option<Id>,
    /// Above which row, or, with `on`, on which one.
    line: f32,
    on: bool,
}

impl Target {
    fn show(&self, ui: &Ui, top_left: egui::Pos2, width: f32) {
        let left = if self.holder.is_some() && !self.on { INDENT } else { 0.0 };
        let at = top_left + vec2(left, self.line * ROW);
        let stroke = egui::Stroke::new(2.0, tone().line);
        if self.on {
            ui.painter().rect_stroke(Rect::from_min_size(at, vec2(width, ROW)), CornerRadius::same(3), stroke, egui::StrokeKind::Inside);
        } else {
            ui.painter().hline(at.x..=top_left.x + width, at.y, stroke);
        }
    }
}

pub(super) fn icon_of(source: &Source) -> Icon {
    match source {
        Source::Display { .. } => Icon::Display,
        Source::Window { .. } => Icon::Window,
        Source::Game(_) => Icon::Game,
        Source::Webcam { .. } => Icon::Webcam,
        Source::Picture { .. } => Icon::Picture,
        Source::Text(_) => Icon::Text,
        Source::Color { .. } => Icon::Color,
        Source::Desktop { .. } => Icon::Heard,
        Source::Microphone { .. } => Icon::Microphone,
        Source::Program { .. } => Icon::Application,
        Source::Media(_) => Icon::Media,
        Source::Slides(_) => Icon::Slides,
        Source::Browser(_) => Icon::Browser,
        Source::Scene { .. } => Icon::Scene,
        Source::Group(_) => Icon::Folder,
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
            let layers = self.project.beside(self.chosen.unwrap_or(0));
            let chosen = self.chosen.and_then(|id| layers.iter().position(|l| l.id == id).map(|at| (id, layers[at].input, layers[at].locked, at)));
            let (id, input, locked, at) = chosen.unwrap_or((0, 0, true, 0));
            let (there, last) = (chosen.is_some(), layers.len().saturating_sub(1));
            let settings = there && !self.project.input(input).is_some_and(|i| i.source.has_layers());
            let button = |ui: &mut Ui, can: bool, icon: Icon, tip: &str| ui.add_enabled_ui(can, |ui| look::icon_button(ui, icon, tip)).inner.clicked();
            if button(ui, there && !locked, Icon::Remove, "Remove Source") {
                self.dialogs.sure = Some(Sure::RemoveSources);
            }
            if button(ui, settings, Icon::Settings, "Source Properties") {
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

    /// The layers of the scene and of its groups, the topmost first.
    pub(super) fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for layer in self.project.scene().layers.iter().rev() {
            rows.push(Row { layer: layer.clone(), holder: None });
            if let Some(group) = self.project.group(layer.input).filter(|_| !self.folded.contains(&layer.id)) {
                rows.extend(group.layers.iter().rev().map(|m| Row { layer: m.clone(), holder: Some(layer.id) }));
            }
        }
        rows
    }

    fn list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let rows = self.rows();
        let (top, width) = (ui.cursor().top(), ui.available_width());
        let mut dropped = None;
        for (n, Row { layer, holder }) in rows.iter().enumerate() {
            let Some(input) = self.project.input(layer.input) else { continue };
            let (name, icon, group) = (input.name.clone(), icon_of(&input.source), matches!(input.source, Source::Group(_)));
            let (rect, response) = ui.allocate_exact_size(vec2(width, ROW), Sense::click_and_drag());
            let chosen = self.is_chosen(layer.id);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, chosen, &name));
            if chosen || response.hovered() || response.has_focus() {
                ui.painter().rect_filled(rect, CornerRadius::same(3), if chosen { tone().select } else { tone().raised.gamma_multiply(0.6) });
            }
            let trouble = self.troubles.1.get(&layer.input).filter(|why| !why.is_empty()).cloned();
            let faint = if chosen { tone().text } else { tone().dim };
            // What is in a hidden group is not seen either.
            let seen = layer.visible && holder.is_none_or(|h| self.project.layer(h).is_some_and(|l| l.visible));
            let ink = if trouble.is_some() { tone().warn } else if seen { tone().text } else { faint.gamma_multiply(0.7) };
            let mut left = rect.left() + if holder.is_some() { INDENT } else { 6.0 };
            if group {
                let fold = Rect::from_center_size(pos2(left + 7.0, rect.center().y), vec2(16.0, 20.0));
                self.fold(ui, fold, layer.id, &name, ink);
                left += 16.0;
            }
            if self.prefs.source_icons {
                look::icon(ui.painter(), Rect::from_center_size(pos2(left + 9.0, rect.center().y), vec2(16.0, 16.0)), icon, ink);
                left += 24.0;
            }
            let words = Rect::from_min_max(pos2(left, rect.top()), pos2(rect.right() - 54.0, rect.bottom()));
            if self.naming.as_ref().is_some_and(|n| n.of == Named::Input(layer.input)) && self.chosen == Some(layer.id) {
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
            let held = ui.input(|i| i.modifiers);
            if response.clicked() && held.command {
                self.also_choose(layer.id);
            } else if response.clicked() && held.shift {
                let from = rows.iter().position(|r| Some(r.layer.id) == self.chosen).unwrap_or(n);
                self.also = rows[from.min(n)..=from.max(n)].iter().map(|r| r.layer.id).filter(|id| Some(*id) != self.chosen).collect();
                self.chosen = self.chosen.or(Some(layer.id));
            } else if response.clicked() || (response.secondary_clicked() || response.drag_started()) && !chosen {
                self.choose(Some(layer.id));
            }
            if response.has_focus() {
                self.focused = true;
                // The arrows move what is chosen, not the focus.
                let arrows = egui::EventFilter { horizontal_arrows: chosen, vertical_arrows: chosen, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
            }
            if response.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
                self.choose(Some(layer.id));
                self.rename(Named::Input(layer.input), &name);
            }
            if response.double_clicked() {
                self.open_properties(layer.input);
            }
            if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged() || response.drag_stopped()) {
                let target = self.drop_at(&rows, layer.id, (at.x - rect.left()).max(0.0), (at.y - top) / ROW);
                if response.drag_stopped() {
                    dropped = Some(target);
                } else {
                    target.show(ui, pos2(rect.left(), top), width);
                }
            }
            let response = match trouble {
                Some(why) => response.on_hover_text(why),
                None => response,
            };
            context_menu(ui, &response).show(|ui| self.source_menu(ui, layer.id));
        }
        if let Some(target) = dropped {
            self.drop_chosen(&rows, &target);
        }
    }

    /// The small arrow that shows and hides what is in a group.
    fn fold(&mut self, ui: &mut Ui, rect: Rect, group: Id, name: &str, ink: egui::Color32) {
        let folded = self.folded.contains(&group);
        let response = ui.interact(rect, ui.scope_id().with(("fold", group)), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {name}", if folded { "Unfold" } else { "Fold" })));
        let c = rect.center();
        let corners = if folded { [(-2.0, -4.0), (3.0, 0.0), (-2.0, 4.0)] } else { [(-4.0, -2.0), (4.0, -2.0), (0.0, 3.0)] };
        ui.painter().add(egui::Shape::convex_polygon(corners.map(|(x, y)| c + vec2(x, y)).to_vec(), ink, egui::Stroke::NONE));
        if response.clicked() && !self.folded.remove(&group) {
            self.folded.insert(group);
        }
    }

    /// Where the layers that are chosen go if they are let go of at `row`, `x` from the left of the list.
    fn drop_at(&self, rows: &[Row], dragged: Id, x: f32, row: f32) -> Target {
        let whole = row.floor().max(0.0) as usize;
        let groupable = self.project.can_be_grouped(dragged) || self.project.holder(dragged).is_some();
        let open = |r: &Row| r.holder.is_none() && self.project.group(r.layer.input).is_some();
        // On a group: into it.
        if let Some(on) = rows.get(whole).filter(|r| groupable && open(r) && r.layer.id != dragged && (0.25..0.75).contains(&row.fract())) {
            let top = self.project.group(on.layer.input).and_then(|g| g.layers.last()).map(|l| l.id);
            return Target { holder: Some(on.layer.id), above: top, line: whole as f32, on: true };
        }
        let gap = (row.round().max(0.0) as usize).min(rows.len());
        let (upper, lower) = (gap.checked_sub(1).map(|n| &rows[n]), rows.get(gap));
        let line = gap as f32;
        match (upper, lower) {
            (_, Some(Row { layer, holder: Some(holder) })) if groupable => Target { holder: Some(*holder), above: Some(layer.id), line, on: false },
            // A group cannot be put into the middle of another one: it goes above it.
            (_, Some(Row { holder: Some(holder), .. })) => Target { holder: None, above: Some(*holder), line: rows.iter().position(|r| r.layer.id == *holder).unwrap_or(0) as f32, on: false },
            // Below the last one in a group, it depends on how far to the right.
            (Some(Row { holder: Some(holder), .. }), _) if groupable && x > INDENT => Target { holder: Some(*holder), above: None, line, on: false },
            (_, lower) => Target { holder: None, above: lower.map(|r| r.layer.id), line, on: false },
        }
    }

    fn drop_chosen(&mut self, rows: &[Row], target: &Target) {
        let mut above = target.above;
        // One that is moved itself is no place to go to.
        while let Some(id) = above.filter(|id| self.is_chosen(*id)) {
            let beside = self.project.beside(id);
            above = beside.iter().position(|l| l.id == id).and_then(|at| at.checked_sub(1)).map(|at| beside[at].id);
        }
        let moved: Vec<Id> = rows.iter().rev().map(|r| r.layer.id).filter(|id| self.is_chosen(*id)).collect();
        for id in moved {
            self.project.put(id, target.holder, above);
            above = Some(id);
        }
    }
}

/// A name on the left, and what it is on the right.
pub(super) fn field(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui) -> Response) -> Response {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2((ui.available_width() * 0.3).clamp(80.0, 170.0), 24.0), Sense::hover());
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let label = left.add(egui::Label::new(RichText::new(name).color(tone().text)).truncate());
        let response = contents(ui);
        // What has no name on the left has its own.
        if name.is_empty() { response } else { response.labelled_by(label.id) }
    })
    .inner
}
