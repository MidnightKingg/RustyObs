//! Projectors: the program, the preview, a scene, a source or all scenes, in a window of their own or on a whole
//! display.

use egui::{Button, CornerRadius, Key, Rect, Sense, Stroke, Ui, pos2, vec2};
use umbercast_core::project::Id;

use super::{Desk, FULL, PREVIEW, PROGRAM, context_menu, show_picture};
use crate::look::{self, tone};
use crate::stage::Shows;

#[derive(Clone, PartialEq, Debug)]
pub struct Projector {
    pub id: u64,
    pub shows: Shows,
    /// The display that it fills, as Windows calls it. None for a window.
    pub display: Option<String>,
}

/// How large a picture of this shape is at most in `room`, in its middle.
fn fitting(room: Rect, size: egui::Vec2) -> Rect {
    Rect::from_center_size(room.center(), size * (room.width() / size.x).min(room.height() / size.y).max(0.0))
}

impl Desk {
    /// "Open … Projector", and where.
    pub(super) fn projector_menu(&mut self, ui: &mut Ui, what: &str, shows: Shows) {
        ui.menu_button(format!("Open {what} Projector"), |ui| {
            if ui.button("New Window").clicked() {
                self.project_on(shows, None);
            }
            ui.separator();
            for display in umbercast_win::desk::displays() {
                if ui.button(&display.label).clicked() {
                    self.project_on(shows, Some(display.device));
                }
            }
        });
    }

    pub(super) fn project_on(&mut self, shows: Shows, display: Option<String>) {
        // On a display there is only room for one.
        self.projectors.retain(|p| display.is_none() || p.display != display);
        let id = self.projectors.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        self.projectors.push(Projector { id, shows, display });
    }

    /// Those that were open when Umbercast was closed.
    pub(super) fn open_projectors(&mut self) {
        for (shows, display) in self.prefs.projectors.open.clone() {
            self.project_on(shows, display);
        }
    }

    /// Closes those whose scene or source is gone, and tells the stage what is wanted.
    pub(super) fn follow_projectors(&mut self) {
        self.projectors.retain(|p| p.shows.is_in(&self.project));
        let open = self.projectors.iter().filter(|_| self.prefs.projectors.keep).map(|p| (p.shows, p.display.clone())).collect();
        if self.prefs.projectors.open != open {
            self.prefs.projectors.open = open;
        }
        self.follow_camera();
        let camera = self.camera_on().then_some(self.prefs.camera);
        let mut wanted: Vec<Shows> = Vec::new();
        let shots = self.wanted_shots();
        for shows in self.projectors.iter().map(|p| p.shows).chain(camera).chain(shots) {
            if !wanted.contains(&shows) {
                wanted.push(shows);
            }
        }
        *self.studio.shared.wanted.lock().unwrap() = wanted;
        self.pictures.extend(self.projectors.iter().filter_map(|p| Some((FULL + p.id, self.view.of(p.shows)?.clone()))));
    }

    pub fn projector_title(&self, projector: &Projector) -> String {
        let what = match projector.shows {
            Shows::Program => "Program".into(),
            Shows::Preview => "Preview".into(),
            Shows::Multiview => "Multiview".into(),
            Shows::Scene(id) => format!("Scene \"{}\"", self.project.scenes.iter().find(|s| s.id == id).map_or("", |s| &s.name)),
            Shows::Source(id) => format!("Source \"{}\"", self.project.input(id).map_or("", |i| &i.name)),
        };
        format!("Projector: {what}")
    }

    /// All that is in the window of a projector.
    pub fn projector(&mut self, ui: &mut Ui, id: u64) {
        let Some(at) = self.projectors.iter().position(|p| p.id == id) else { return };
        let Projector { shows, display, .. } = self.projectors[at].clone();
        let room = ui.max_rect();
        ui.painter().rect_filled(room, CornerRadius::ZERO, egui::Color32::BLACK);
        if shows == Shows::Multiview {
            self.multiview(ui, room);
        } else if let Some(size) = self.pictures.get(&(FULL + id)).map(|p| p.size).filter(|_| shows != Shows::Program || self.cover.is_none()) {
            show_picture(ui, fitting(room, vec2(size.0 as f32, size.1 as f32)), FULL + id, true);
        }
        let response = ui.interact(room, ui.scope_id().with("projector"), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, self.projector_title(&self.projectors[at])));
        let mut close = ui.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ui.ctx());
        let menu = context_menu(ui, &response).show(|ui| {
            for one in umbercast_win::desk::displays() {
                if ui.radio(display.as_ref() == Some(&one.device), format!("Fullscreen on {}", one.label)).clicked() {
                    self.projectors.retain(|p| p.id == id || p.display.as_ref() != Some(&one.device));
                    self.projectors.iter_mut().filter(|p| p.id == id).for_each(|p| p.display = Some(one.device.clone()));
                }
            }
            if ui.radio(display.is_none(), "In a Window").clicked() {
                self.projectors[at].display = None;
            }
            ui.separator();
            ui.checkbox(&mut self.prefs.projectors.on_top, "Always On Top");
            ui.separator();
            close |= ui.add(Button::new("Close").shortcut_text("Esc")).clicked();
        });
        if self.prefs.projectors.hide_pointer && menu.is_none() && response.hovered() && shows != Shows::Multiview {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        if close {
            self.projectors.retain(|p| p.id != id);
        }
    }

    /// The preview and the program above, the scenes below. A click makes a scene ready or shows it, as in the list.
    fn multiview(&mut self, ui: &mut Ui, room: Rect) {
        let canvas = vec2(self.project.canvas.0 as f32, self.project.canvas.1 as f32);
        let scenes: Vec<(Id, String)> = self.project.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
        let columns = match scenes.len() {
            0..=8 => 4,
            9..=18 => 6,
            _ => 8,
        };
        // The large ones are half as wide as all, each of the small ones as wide as a column.
        let shape = canvas.y / canvas.x;
        let rows = scenes.len().div_ceil(columns) as f32;
        let all = fitting(room, vec2(1.0, shape * (0.5 + rows / columns as f32)));
        let (half, small) = (all.width() / 2.0, all.width() / columns as f32);
        let on = self.program.on.scene.id;
        let (current, studio) = (self.project.current, self.prefs.studio.on);
        let preview = if self.view.preview.is_some() { PREVIEW } else { PROGRAM };
        let one = |ui: &mut Ui, rect: Rect, picture: u64, name: &str, line: Option<egui::Color32>| {
            let rect = rect.shrink(2.0);
            show_picture(ui, rect, picture, self.pictures.contains_key(&picture));
            let high = (rect.height() * 0.1).clamp(14.0, 26.0);
            let bar = rect.with_min_y(rect.bottom() - high);
            ui.painter().rect_filled(bar, CornerRadius::ZERO, egui::Color32::from_black_alpha(150));
            look::short_text(ui.painter(), pos2(bar.left() + 8.0, bar.center().y), bar.width() - 16.0, name, look::plain(high * 0.62), egui::Color32::WHITE);
            if let Some(line) = line {
                ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(2.0, line), egui::StrokeKind::Outside);
            }
        };
        one(ui, Rect::from_min_size(all.min, vec2(half, half * shape)), preview, "Preview", None);
        one(ui, Rect::from_min_size(all.min + vec2(half, 0.0), vec2(half, half * shape)), PROGRAM, "Program", None);
        let mut rects = Vec::new();
        for (n, (id, name)) in scenes.iter().enumerate() {
            let at = vec2((n % columns) as f32 * small, half * shape + (n / columns) as f32 * small * shape);
            let rect = Rect::from_min_size(all.min + at, vec2(small, small * shape));
            let line = if *id == on { Some(tone().live) } else { (studio && *id == current).then_some(tone().good) };
            one(ui, rect, u64::from(*id), name, line);
            rects.push((rect, *id));
        }
        let (clicked, twice) = ui.input(|i| (i.pointer.primary_clicked(), i.pointer.button_double_clicked(egui::PointerButton::Primary)));
        let hit = ui.input(|i| i.pointer.interact_pos()).and_then(|at| rects.iter().find(|(rect, _)| rect.contains(at)));
        if let Some((_, id)) = hit.filter(|_| (clicked || twice) && !egui::Popup::is_any_open(ui.ctx())) {
            self.show_scene(*id);
            if studio && twice && self.prefs.studio.double {
                self.take();
            }
        }
    }
}
