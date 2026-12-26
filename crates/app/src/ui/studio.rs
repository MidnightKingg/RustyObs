//! Which scene viewers see and how the next one comes; and the Studio Mode, in which the next one is made
//! ready beside the one that is on.

use egui::{Button, CornerRadius, DragValue, Popup, Rect, ScrollArea, Slider, TextEdit, Ui, pos2, vec2};
use rusty_core::project::{Id, Project};
use rusty_core::transition::{LONGEST, Pace, Quick, SHORTEST, Shape, Shot, Side, Timed, Transition, Way};
use rusty_win::clock::{SECOND, now};

use super::dialogs::{answers, leaves, window};
use super::properties::browse;
use super::sources::field;
use super::{Desk, PROGRAM, Purpose, context_menu, quiet, show_picture};
use crate::look::{self, Icon, tone};
use crate::stage::Shows;

/// How wide the part between the preview and the program is.
const BETWEEN: f32 = 190.0;
/// How near to its beginning the T-bar counts as back, from 0 to 1.
const BACK: f32 = 0.02;

/// The bar that takes viewers from one scene to the next by hand.
#[derive(Default)]
pub(super) struct Bar {
    pub(super) along: f32,
    /// It has arrived, and counts again once it was let go.
    arrived: bool,
}

/// A transition whose settings are open, and how it was.
pub(super) struct Setting {
    id: Id,
    name: String,
    was: Way,
    /// It was added just now: cancelled, it is gone again, and the one before is used.
    new: Option<Timed>,
}

fn there(project: &Project, scene: Id) -> bool {
    project.scenes.iter().any(|s| s.id == scene)
}

fn duration(ui: &mut Ui, millis: &mut u32) -> egui::Response {
    ui.add(DragValue::new(millis).range(SHORTEST..=LONGEST).speed(10.0).suffix(" ms"))
}

impl Desk {
    /// Takes viewers to the scene they should see, and tells the studio what changed.
    pub(super) fn direct(&mut self) {
        self.arrive();
        let (on, current) = (self.program.on.scene.id, self.project.current);
        if !self.prefs.studio.on && on != current {
            let (way, millis) = self.project.way_to(current);
            self.go(Some(current), way, millis);
        } else if !self.prefs.studio.on || !self.prefs.studio.apart && there(&self.project, on) {
            self.program.on = Shot::of(&self.project, on);
        }
        let (project, program, studio) = &self.followed;
        let edited = self.project != *project;
        if edited || (&self.program, self.prefs.studio.on) != (program, *studio) {
            self.studio.follow(&self.project, &self.program, self.prefs.studio.on);
            self.followed = (self.project.clone(), self.program.clone(), self.prefs.studio.on);
            if edited {
                self.changed = Some(std::time::Instant::now());
            }
        }
    }

    /// Shows viewers this scene, or nothing at all.
    fn go(&mut self, to: Option<Id>, way: Way, millis: u32) {
        self.left = Some(self.program.on.scene.id);
        let usual = i64::from(millis) * (SECOND / 1000);
        let film = |file| self.studio.sources.open().films.get(file).map(|film| film.status().long).filter(|long| *long > 0);
        let (way, long, dip) = match way {
            Way::Stinger { ref file, point, dip } => match film(file) {
                Some(long) => (way, long, dip.then(|| ((i64::from(point) * (SECOND / 1000)) as f32 / long as f32).min(1.0))),
                None => (Way::Fade, usual, None),
            },
            way => (way, usual, None),
        };
        let shot = to.map_or_else(Shot::black, |id| Shot::of(&self.project, id));
        self.program.go(shot, way, Pace { begun: now(), long, hand: None, dip });
        self.arrive();
    }

    /// Once a transition is over, the scene that was on is the one to be made ready.
    fn arrive(&mut self) {
        self.program.arrive(now());
        if self.program.passing.is_none()
            && let Some(left) = self.left.take()
            && self.prefs.studio.on
            && self.prefs.studio.swap
            // Unless another one was chosen meanwhile.
            && self.project.current == self.program.on.scene.id
            && there(&self.project, left)
        {
            self.show_scene(left);
        }
    }

    /// In the Studio Mode: shows viewers the scene in the preview.
    pub(super) fn take(&mut self) {
        if self.program.passing.is_none() {
            let (way, millis) = self.project.way_to(self.project.current);
            self.go(Some(self.project.current), way, millis);
        }
    }

    /// Shows viewers this scene, whatever is in the preview.
    pub(super) fn put_on(&mut self, id: Id) {
        if self.program.on.scene.id != id {
            let (way, millis) = self.project.way_to(id);
            self.go(Some(id), way, millis);
        }
    }

    pub(super) fn quick(&mut self, quick: &Quick) {
        let way = self.project.way(quick.timed.transition).cloned().unwrap_or(Way::Cut);
        self.go((!quick.black).then_some(self.project.current), way, quick.timed.millis);
    }

    pub(super) fn show_scene(&mut self, id: Id) {
        if self.project.current != id {
            self.project.current = id;
            self.choose(None);
        }
    }

    pub(super) fn set_studio(&mut self, on: bool) {
        self.prefs.studio.on = on;
        self.program.back();
        (self.bar, self.left) = (Bar::default(), None);
        // What viewers see stays on.
        if !on && there(&self.project, self.program.on.scene.id) {
            self.show_scene(self.program.on.scene.id);
        }
    }

    /// Whether viewers see this scene while another one can be made ready.
    pub(super) fn on_program(&self, scene: Id) -> bool {
        self.prefs.studio.on && self.program.on.scene.id == scene
    }

    /// The preview, the program beside it, and what leads from one to the other.
    pub(super) fn both(&mut self, ui: &mut Ui, room: Rect) {
        let between = BETWEEN.min(room.width() / 3.0);
        let (mut one, middle, mut two) = if self.prefs.studio.stacked {
            let left = room.with_max_x(room.right() - between);
            let (one, two) = left.split_top_bottom_at_fraction(0.5);
            (one, room.with_min_x(left.right()), two)
        } else {
            let wide = (room.width() - between) / 2.0;
            (room.with_max_x(room.left() + wide), room.with_min_x(room.left() + wide).with_max_x(room.right() - wide), room.with_min_x(room.right() - wide))
        };
        if self.prefs.studio.names {
            let black = if self.program.on.scene.id == 0 { "nothing" } else { &self.program.on.scene.name };
            for (room, what, scene, color) in [(&mut one, "Preview", self.project.scene().name.as_str(), tone().dim), (&mut two, "Program", black, tone().live)] {
                let bar = room.with_max_y(room.top() + 22.0);
                room.min.y = bar.bottom();
                ui.painter().circle_filled(pos2(bar.left() + 9.0, bar.center().y), 3.5, color);
                look::short_text(ui.painter(), pos2(bar.left() + 18.0, bar.center().y), bar.width() - 22.0, &format!("{what}: {scene}"), look::strong(13.0), tone().text);
            }
        }
        ui.scope_builder(egui::UiBuilder::new().id_salt("canvas").max_rect(one), |ui| self.canvas(ui, one));
        let (w, h) = (self.project.canvas.0 as f32, self.project.canvas.1 as f32);
        let inner = two.shrink(4.0);
        let seen = Rect::from_center_size(inner.center(), vec2(w, h) * (inner.width() / w).min(inner.height() / h).max(0.01));
        show_picture(ui, seen, PROGRAM, self.view.program.is_some());
        let response = ui.allocate_rect(two, egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Program"));
        context_menu(ui, &response).show(|ui| self.projector_menu(ui, "Program", Shows::Program));
        ui.scope_builder(egui::UiBuilder::new().id_salt("between").max_rect(middle.shrink2(vec2(8.0, 22.0))), |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.between(ui));
        });
    }

    fn between(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(4.0, 5.0);
        let wide = ui.available_width();
        let free = self.program.passing.is_none();
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(free, |ui| look::wide_button(ui, wide - 28.0, "Transition", Some(tone().select))).inner.clicked() {
                self.take();
            }
            let more = look::icon_button(ui, Icon::More, "Studio Mode Options");
            Popup::menu(&more).show(|ui| {
                ui.checkbox(&mut self.prefs.studio.apart, "Duplicate Scene").on_hover_text("What you change in a scene that is on the program is seen there after the next transition only");
                ui.checkbox(&mut self.prefs.studio.swap, "Swap Preview/Program Scenes After Transitioning");
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(wide - 28.0, 24.0), egui::Sense::hover());
            look::short_text(ui.painter(), rect.left_center(), rect.width(), "Quick Transitions", egui::FontId::proportional(12.0), tone().dim);
            let add = look::icon_button(ui, Icon::Add, "Add Quick Transition");
            Popup::menu(&add).show(|ui| {
                let mut new = None;
                for one in &self.project.transitions {
                    if ui.button(&one.name).clicked() {
                        new = Some((one.id, false));
                    }
                }
                ui.separator();
                if ui.button("Fade to Black").clicked() {
                    new = self.project.transitions.iter().find(|t| t.way == Way::Fade).map(|t| (t.id, true));
                }
                if let Some((transition, black)) = new {
                    _ = self.project.add_quick(Timed { transition, millis: 300 }, black);
                }
            });
        });
        for quick in self.project.quick.clone() {
            let Some(name) = self.project.transitions.iter().find(|t| t.id == quick.timed.transition).map(|t| t.name.clone()) else { continue };
            let cut = !self.project.way(quick.timed.transition).is_some_and(Way::is_timed);
            let to = if quick.black { " to Black" } else { "" };
            let text = if cut { format!("{name}{to}") } else { format!("{name}{to} ({} ms)", quick.timed.millis) };
            ui.push_id(quick.id, |ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(free, |ui| look::wide_button(ui, wide - 28.0, &text, None)).inner.clicked() {
                        self.quick(&quick);
                    }
                    let more = look::icon_button(ui, Icon::More, &format!("Settings of {text}"));
                    Popup::menu(&more).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.quick_menu(ui, &quick));
                });
            });
        }
        ui.add_space(8.0);
        self.pull_bar(ui, wide, free);
    }

    fn quick_menu(&mut self, ui: &mut Ui, quick: &Quick) {
        let mut new = quick.clone();
        for one in &self.project.transitions {
            ui.radio_value(&mut new.timed.transition, one.id, &one.name);
        }
        ui.separator();
        ui.checkbox(&mut new.black, "To Black");
        field(ui, "Duration", |ui| duration(ui, &mut new.timed.millis));
        ui.separator();
        if ui.button("Remove").clicked() {
            self.project.quick.retain(|q| q.id != quick.id);
            ui.close();
        }
        self.project.quick.iter_mut().filter(|q| q.id == quick.id).for_each(|q| q.clone_from(&new));
    }

    fn pull_bar(&mut self, ui: &mut Ui, wide: f32, free: bool) {
        ui.spacing_mut().slider_width = wide - 4.0;
        let usable = free || self.program.held().is_some() || self.bar.arrived;
        let response = ui.add_enabled(usable, Slider::new(&mut self.bar.along, 0.0..=1.0).show_value(false));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_label("T-Bar"));
        if response.changed() && !self.bar.arrived {
            self.pull();
        }
        let near = self.bar.along < BACK && self.bar.along > 0.0;
        if response.drag_stopped() && near && !self.bar.arrived {
            self.bar.along = 0.0;
            self.pull();
        }
        if self.bar.arrived && !response.dragged() {
            self.bar = Bar::default();
        }
    }

    /// Puts the T-bar here, as if by hand.
    pub(super) fn move_bar(&mut self, along: f32, release: bool) {
        self.bar.along = if release && along < BACK { 0.0 } else { along };
        self.pull();
        if self.bar.arrived {
            self.bar = Bar::default();
        }
    }

    fn pull(&mut self) {
        if self.bar.along <= 0.0 {
            self.program.back();
            self.left = None;
            return;
        }
        if self.program.held().is_none() {
            self.left = Some(self.program.on.scene.id);
        }
        let project = &self.project;
        self.bar.arrived = self.program.pull(self.bar.along, || (Shot::of(project, project.current), project.way_to(project.current).0));
        if self.bar.arrived {
            self.arrive();
        }
    }

    /// The dock: how scenes follow each other.
    pub(super) fn transitions(&mut self, ui: &mut Ui) {
        let all: Vec<(Id, String)> = self.project.transitions.iter().map(|t| (t.id, t.name.clone())).collect();
        let mine = self.project.transition.transition;
        let way = self.project.way(mine).cloned().unwrap_or(Way::Cut);
        let name = all.iter().find(|(id, _)| *id == mine).map_or("", |(_, name)| name.as_str());
        ui.spacing_mut().item_spacing.y = 6.0;
        let combo = egui::ComboBox::from_id_salt("transition").width(ui.available_width()).selected_text(name).truncate().show_ui(ui, |ui| {
            for (id, name) in &all {
                ui.selectable_value(&mut self.project.transition.transition, *id, name);
            }
        });
        ui.ctx().accesskit_node_builder(combo.response.id, |node| node.set_label("Scene Transition"));
        let fixed = matches!(way, Way::Cut | Way::Fade);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let add = look::icon_button(ui, Icon::Add, "Add Transition");
            Popup::menu(&add).show(|ui| {
                for way in Way::others() {
                    if ui.button(way.label()).clicked() {
                        let before = self.project.transition;
                        let id = self.project.add_transition(way);
                        self.set_transition(id, Some(before));
                    }
                }
            });
            if ui.add_enabled_ui(!fixed, |ui| look::icon_button(ui, Icon::Remove, "Remove Transition")).inner.clicked() {
                self.project.remove_transition(mine);
            }
            if ui.add_enabled_ui(!fixed, |ui| look::icon_button(ui, Icon::Settings, "Transition Properties")).inner.clicked() {
                self.set_transition(mine, None);
            }
        });
        if let Way::Stinger { file, .. } = &way
            && let Some(why) = self.film_trouble(file)
        {
            ui.add(egui::Label::new(egui::RichText::new(format!("{why} Fade is used instead.")).color(tone().warn)).wrap());
        }
        if way.is_timed() {
            field(ui, "Duration", |ui| duration(ui, &mut self.project.transition.millis));
        }
    }

    /// Why the film of a stinger cannot be played.
    fn film_trouble(&self, file: &std::path::Path) -> Option<String> {
        if file.as_os_str().is_empty() {
            return Some("No video is chosen yet.".into());
        }
        self.studio.sources.open().films.get(file)?.trouble()
    }

    fn set_transition(&mut self, id: Id, new: Option<Timed>) {
        let one = self.project.transitions.iter().find(|t| t.id == id);
        self.dialogs.transition = one.map(|Transition { name, way, .. }| Setting { id, name: name.clone(), was: way.clone(), new });
    }

    pub(super) fn show_transition(&mut self, ui: &mut Ui) {
        let Some(mut setting) = self.dialogs.transition.take() else { return };
        let Some(mut way) = self.project.way(setting.id).cloned() else { return };
        let (mut open, mut answer) = (true, None);
        window(ui, way.label(), "transition settings", 400.0).open(&mut open).show(ui.ctx(), |ui| {
            field(ui, "Name", |ui| ui.add(TextEdit::singleline(&mut setting.name).desired_width(f32::INFINITY).char_limit(60)));
            edit_way(ui, &mut way);
            if let Way::Stinger { file, point, dip } = &mut way {
                if browse(ui, "Video File", file) {
                    self.ask(Purpose::FilmOf(setting.id));
                }
                field(ui, "Transition Point", |ui| ui.add(DragValue::new(point).range(0..=LONGEST).speed(5.0).suffix(" ms")).on_hover_text("When the new scene takes the place of the old one below the video"));
                let long = self.studio.sources.open().films.get(file).map_or(0, |film| film.status().long);
                if long > 0 {
                    field(ui, "", |ui| ui.label(quiet(format!("The video takes {} ms.", long / (SECOND / 1000)))));
                }
                let name = |dip: bool| if dip { "Fade out to transition point then fade in" } else { "Crossfade" };
                field(ui, "Audio Fade Style", |ui| {
                    egui::ComboBox::from_id_salt("audio fade").width(ui.available_width()).selected_text(name(*dip)).truncate().show_ui(ui, |ui| {
                        for one in [true, false] {
                            ui.selectable_value(dip, one, name(one));
                        }
                    }).response
                });
                if let Some(why) = self.film_trouble(file) {
                    ui.add(egui::Label::new(egui::RichText::new(why).color(tone().warn)).wrap());
                }
            }
            answer = answers(ui, true, &["OK", "Cancel", "Defaults"]);
        });
        let cancelled = answer == Some(1) || !open || leaves(ui);
        if let (true, Some(before)) = (cancelled, setting.new) {
            self.project.transition = before;
            return self.project.remove_transition(setting.id);
        }
        if cancelled || answer == Some(2) {
            way = if cancelled { setting.was.clone() } else { way.usual() };
        }
        self.project.transitions.iter_mut().filter(|t| t.id == setting.id).for_each(|t| t.way.clone_from(&way));
        if answer == Some(0) {
            self.project.rename_transition(setting.id, &setting.name);
        } else if !cancelled {
            self.dialogs.transition = Some(setting);
        }
    }

    /// How to come to this scene, if not as to the others.
    pub(super) fn override_menu(&mut self, ui: &mut Ui, scene: Id) {
        let Some(mut own) = self.project.scenes.iter().find(|s| s.id == scene).map(|s| s.transition) else { return };
        if ui.radio(own.is_none(), "None").clicked() {
            own = None;
        }
        for one in &self.project.transitions {
            if ui.radio(own.is_some_and(|o| o.transition == one.id), &one.name).clicked() {
                own = Some(Timed { transition: one.id, millis: own.map_or(self.project.transition.millis, |o| o.millis) });
            }
        }
        if let Some(own) = &mut own {
            ui.separator();
            field(ui, "Duration", |ui| duration(ui, &mut own.millis));
        }
        self.project.scenes.iter_mut().filter(|s| s.id == scene).for_each(|s| s.transition = own);
    }
}

fn edit_way(ui: &mut Ui, way: &mut Way) {
    let side = |ui: &mut Ui, to: &mut Side| {
        field(ui, "Direction", |ui| {
            let name = Side::ALL.iter().find(|(s, _)| s == to).map_or("", |(_, name)| name);
            egui::ComboBox::from_id_salt("direction").width(ui.available_width()).selected_text(name).show_ui(ui, |ui| {
                for (one, name) in Side::ALL {
                    ui.selectable_value(to, one, name);
                }
            }).response
        });
    };
    let part = |ui: &mut Ui, name: &str, value: &mut f32| {
        let mut percent = *value * 100.0;
        if field(ui, name, |ui| ui.add(Slider::new(&mut percent, 0.0..=100.0).suffix(" %").max_decimals(0))).changed() {
            *value = (percent / 100.0).clamp(0.0, 1.0);
        }
    };
    match way {
        Way::Cut | Way::Fade => _ = ui.label(quiet("There is nothing to set.")),
        // Its film is asked for, which only the window can do.
        Way::Stinger { .. } => {}
        Way::Slide { to } => side(ui, to),
        Way::Swipe { to, inwards } => {
            side(ui, to);
            field(ui, "", |ui| ui.checkbox(inwards, "Swipe In").on_hover_text("The new scene moves over the old one, instead of the old one away from it"));
        }
        Way::Color { rgb, at } => {
            field(ui, "Color", |ui| ui.color_edit_button_srgb(rgb));
            part(ui, "Peak Color Point", at);
        }
        Way::Luma { shape, soft, invert } => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (one, name) in Shape::ALL {
                    let button = Button::selectable(shape == &one, name).corner_radius(CornerRadius::same(4));
                    if ui.add(button.min_size(vec2(122.0, 26.0))).clicked() {
                        *shape = one;
                    }
                }
            });
            part(ui, "Softness", soft);
            field(ui, "", |ui| ui.checkbox(invert, "Invert"));
        }
    }
}
