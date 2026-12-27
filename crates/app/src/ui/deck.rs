//! The bar with the buttons that are needed most. Which it has, in which order and where it is, is up to the user.

use std::time::Duration;

use egui::{Color32, Rect, Sense, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};
use umbercast_core::keys::Act;

use super::dialogs::Sure;
use super::docks::{Dock, Layout, Spot};
use super::outputs::{bytes, time};
use super::settings::Page;
use super::{Desk, context_menu};
use crate::look::{self, Icon, tone};
use crate::reel::Phase;

/// Something that the bar can have.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Live,
    Delay,
    Record,
    Replay,
    Camera,
    Studio,
    Transition,
    /// What was done last. It has the room that the others leave.
    Said,
    Health,
    Settings,
    Exit,
}

impl Tool {
    pub const ALL: [Self; 11] = [Self::Live, Self::Delay, Self::Record, Self::Replay, Self::Camera, Self::Studio, Self::Transition, Self::Said, Self::Health, Self::Settings, Self::Exit];
    pub const USUAL: [Self; 9] = [Self::Live, Self::Delay, Self::Record, Self::Replay, Self::Camera, Self::Studio, Self::Said, Self::Health, Self::Settings];
    /// For those who like it empty.
    pub const FEW: [Self; 4] = [Self::Live, Self::Record, Self::Said, Self::Settings];

    pub fn name(self) -> &'static str {
        match self {
            Self::Live => "Go Live",
            Self::Delay => "Live Delay",
            Self::Record => "Record",
            Self::Replay => "Replay Buffer",
            Self::Camera => "Virtual Camera",
            Self::Studio => "Studio Mode",
            Self::Transition => "Transition",
            Self::Said => "Last message, and free room",
            Self::Health => "Health of the stream",
            Self::Settings => "Settings",
            Self::Exit => "Exit",
        }
    }
}

impl Layout {
    /// Puts something into the bar, where it usually is among the others, or takes it out.
    pub fn use_tool(&mut self, tool: Tool, on: bool) {
        self.tools.retain(|t| *t != tool);
        if on {
            let rank = |tool: Tool| Tool::ALL.iter().position(|t| *t == tool);
            let at = self.tools.iter().position(|t| rank(*t) > rank(tool)).unwrap_or(self.tools.len());
            self.tools.insert(at, tool);
        }
    }
}

/// What a button in the bar does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Press {
    Live,
    Delay(Act),
    Record,
    Pause(bool),
    Split,
    Mark,
    Replay,
    Save,
    Camera,
    SetCamera,
    Studio,
    Settings,
    Exit,
}

/// A piece of a tool.
enum Part {
    /// `on`: it is a switch, and this is how it is.
    Button { press: Press, icon: Icon, text: String, fill: Option<Color32>, on: Option<bool>, can: bool },
    Small { press: Press, icon: Icon, name: &'static str, color: Color32, can: bool },
    Time(Duration, Color32),
    Transition,
    Said,
    Health,
}

/// How little room there is: at first the words of what is less needed go, then all words, and then the numbers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tight {
    No,
    Some,
    Less,
    Very,
    Most,
}

const HIGH: f32 = 30.0;
const BETWEEN: f32 = 6.0;

impl Part {
    fn words(&self, tight: Tight) -> &str {
        match self {
            Self::Button { press, text, .. } if tight == Tight::No || tight <= Tight::Less && matches!(press, Press::Live | Press::Record) => text,
            _ => "",
        }
    }

    fn width(&self, ui: &Ui, tight: Tight, health: f32) -> f32 {
        match self {
            Self::Button { .. } => match self.words(tight) {
                "" => 34.0,
                words => look::pill_width(ui, true, words),
            },
            Self::Small { .. } => 24.0,
            Self::Time(..) => ui.painter().layout_no_wrap("00:00:00".into(), look::numbers(13.0), Color32::WHITE).size().x + 6.0,
            Self::Transition => if tight == Tight::No { 210.0 } else { 130.0 },
            Self::Said => 0.0,
            Self::Health => match tight {
                Tight::No | Tight::Some => health,
                Tight::Most => 0.0,
                _ => 20.0,
            },
        }
    }
}

impl Desk {
    fn parts(&self, tool: Tool) -> Vec<Part> {
        let lit = |on: bool| on.then_some(tone().select);
        let switch = |press, icon, on: bool| Part::Button { press, icon, text: tool.name().into(), fill: lit(on), on: Some(on), can: true };
        match tool {
            Tool::Live => {
                let Some(broadcast) = &self.broadcast else {
                    return vec![Part::Button { press: Press::Live, icon: Icon::Air, text: tool.name().into(), fill: Some(tone().select), on: None, can: true }];
                };
                // How long viewers still have something to see.
                let text = match broadcast.leaving.map(|at| broadcast.delay().saturating_sub(at.elapsed())) {
                    Some(left) => format!("End Now ({} s left)", left.as_secs() + 1),
                    None => "End Stream".into(),
                };
                vec![Part::Button { press: Press::Live, icon: Icon::Stop, text, fill: Some(tone().live), on: None, can: true }, Part::Time(broadcast.since.elapsed(), tone().text)]
            }
            Tool::Delay if self.prefs.live_delay.on => {
                let (long, live) = (self.prefs.live_delay.long(), self.broadcast.as_ref().filter(|b| b.leaving.is_none()));
                let act = if live.is_some_and(|b| !b.delay().is_zero()) { Act::DropDelay } else { Act::AddDelay };
                let text = match live.map(|b| long.saturating_sub(b.kept())) {
                    Some(_) if act == Act::DropDelay => act.name().into(),
                    Some(left) if !left.is_zero() => format!("Delay ready in {} s", left.as_secs() + 1),
                    _ => format!("Add {} s Delay", long.as_secs()),
                };
                vec![Part::Button { press: Press::Delay(act), icon: Icon::Delay, text, fill: lit(act == Act::DropDelay), on: None, can: self.can(act) }]
            }
            Tool::Delay => Vec::new(),
            Tool::Record => {
                let Some(recording) = &self.recording else {
                    return vec![Part::Button { press: Press::Record, icon: Icon::Record, text: tool.name().into(), fill: None, on: None, can: true }];
                };
                let (phase, paused, long) = (recording.phase(), recording.paused(), recording.status.lock().unwrap().long());
                let (text, can) = match phase {
                    Phase::Starting => ("Starting…", false),
                    Phase::Stopping => ("Stopping…", false),
                    _ => ("Stop Recording", true),
                };
                let mut parts = vec![Part::Button { press: Press::Record, icon: Icon::Stop, text: text.into(), fill: Some(tone().live), on: None, can }, Part::Time(long, if paused { tone().warn } else { tone().text })];
                if phase == Phase::On {
                    let (icon, name) = if paused { (Icon::Play, "Unpause Recording") } else { (Icon::Pause, "Pause Recording") };
                    parts.push(Part::Small { press: Press::Pause(!paused), icon, name, color: if paused { tone().warn } else { tone().dim }, can: true });
                    parts.push(Part::Small { press: Press::Split, icon: Icon::Split, name: "Split Recording File", color: tone().dim, can: !paused });
                    if recording.chapters {
                        parts.push(Part::Small { press: Press::Mark, icon: Icon::Mark, name: "Add Chapter Marker", color: tone().dim, can: !paused });
                    }
                }
                parts
            }
            Tool::Replay if self.settings.replay.on || self.replay.is_some() => {
                let mut parts = vec![switch(Press::Replay, Icon::Restart, self.replay.is_some())];
                if self.replay.is_some() {
                    parts.push(Part::Small { press: Press::Save, icon: Icon::Save, name: "Save Replay", color: tone().text, can: true });
                }
                parts
            }
            Tool::Replay => Vec::new(),
            Tool::Camera => vec![switch(Press::Camera, Icon::Webcam, self.camera_on()), Part::Small { press: Press::SetCamera, icon: Icon::More, name: "Configure Virtual Camera", color: tone().dim, can: true }],
            Tool::Studio => vec![switch(Press::Studio, Icon::Studio, self.prefs.studio.on)],
            Tool::Transition => vec![Part::Transition],
            Tool::Said => vec![Part::Said],
            Tool::Health => vec![Part::Health],
            Tool::Settings => vec![Part::Button { press: Press::Settings, icon: Icon::Settings, text: tool.name().into(), fill: None, on: None, can: true }],
            Tool::Exit => vec![Part::Button { press: Press::Exit, icon: Icon::Exit, text: tool.name().into(), fill: None, on: None, can: true }],
        }
    }

    pub(super) fn control_bar(&mut self, ui: &mut Ui, bar: Rect) {
        ui.painter().rect_filled(bar, look::panel_corners(), tone().panel);
        ui.set_clip_rect(bar.intersect(ui.clip_rect()));
        let ground = ui.interact(bar, ui.scope_id().with("ground"), Sense::click());
        ground.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Toolbar, true, "Control bar"));
        context_menu(ui, &ground).show(|ui| self.bar_menu(ui));
        let room = bar.shrink2(vec2(8.0, (bar.height() - HIGH) / 2.0));
        let tools: Vec<(Tool, Vec<Part>)> = self.prefs.layout.tools.iter().map(|t| (*t, self.parts(*t))).filter(|(_, parts)| !parts.is_empty()).collect();
        let health = self.health_width(ui);
        let width = |ui: &Ui, parts: &[Part], tight: Tight| parts.iter().map(|p| p.width(ui, tight, health)).sum::<f32>() + 2.0 * (parts.len() - 1) as f32;
        let all = |tight: Tight| tools.iter().map(|(_, parts)| width(ui, parts, tight) + BETWEEN).sum::<f32>() - BETWEEN;
        let tight = [Tight::No, Tight::Some, Tight::Less, Tight::Very].into_iter().find(|t| all(*t) <= room.width()).unwrap_or(Tight::Most);
        let free = (room.width() - all(tight)).max(0.0);
        let (mut left, mut after, mut pressed) = (0.0, false, None);
        for (tool, parts) in &tools {
            let mut wide = width(ui, parts, tight);
            // They make room for each other. What is at the right end stays there while the window is sized.
            let id = ui.scope_id().with(tool);
            let from = if after { room.right() - look::glide(ui.ctx(), id.with("right"), room.width() - left) } else { room.left() + look::glide(ui.ctx(), id, left) };
            if *tool == Tool::Said {
                (wide, after) = (free, true);
            }
            let place = Rect::from_min_size(pos2(from, room.top()), vec2(wide, HIGH));
            ui.scope_builder(egui::UiBuilder::new().id_salt(tool).max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for part in parts {
                    let size = vec2(part.width(ui, tight, health), HIGH);
                    pressed = pressed.or(self.part(ui, part, tight, size, place));
                }
            });
            left += wide + BETWEEN;
        }
        if let Some(press) = pressed {
            self.press(press);
        }
    }

    fn part(&mut self, ui: &mut Ui, part: &Part, tight: Tight, size: egui::Vec2, place: Rect) -> Option<Press> {
        match part {
            Part::Button { press, icon, text, fill, on, can } => {
                let words = part.words(tight);
                let response = ui.add_enabled_ui(*can, |ui| look::pill(ui, size, Some(*icon), words, text, *fill)).inner;
                if let Some(on) = on {
                    ui.ctx().accesskit_node_builder(response.id, |node| node.set_toggled(egui::accesskit::Toggled::from(*on)));
                }
                let response = if words.is_empty() { response.on_hover_text(text) } else { response };
                return response.clicked().then_some(*press);
            }
            Part::Small { press, icon, name, color, can } => return ui.add_enabled_ui(*can, |ui| look::icon_toggle(ui, *icon, name, *color)).inner.clicked().then_some(*press),
            Part::Time(long, color) => {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, time(*long), look::numbers(13.0), *color);
            }
            Part::Transition => self.quick_transition(ui, size.x),
            Part::Said => {
                // What is wrong comes first.
                let full = self.room.filter(|room| *room < 5_000_000_000).map(|room| format!("The disk is nearly full: {} free", bytes(room)));
                let (text, color) = full.as_deref().map_or((self.said.as_str(), tone().dim), |full| (full, tone().warn));
                if place.width() > 60.0 && !text.is_empty() {
                    let (rect, response) = ui.allocate_exact_size(place.size(), Sense::hover());
                    look::short_text(ui.painter(), pos2(rect.left() + 6.0, rect.center().y), rect.width() - 12.0, text, look::plain(12.0), color);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, text));
                    response.on_hover_text(text);
                }
            }
            Part::Health if tight == Tight::Most => {}
            Part::Health => self.health(ui, size, tight <= Tight::Some),
        }
        None
    }

    /// The transition that is used, and how long it takes.
    fn quick_transition(&mut self, ui: &mut Ui, wide: f32) {
        let (all, mine) = (&self.project.transitions, self.project.transition.transition);
        let timed = self.project.way(mine).is_some_and(|way| way.is_timed()) && wide > 200.0;
        let name = all.iter().find(|t| t.id == mine).map_or("", |t| t.name.as_str());
        let mut open = false;
        let combo = egui::ComboBox::from_id_salt("bar transition").width(wide - if timed { 76.0 } else { 4.0 }).selected_text(name).truncate().show_ui(ui, |ui| {
            for one in all {
                ui.selectable_value(&mut self.project.transition.transition, one.id, &one.name);
            }
            ui.separator();
            open = ui.button("All Transition Settings").clicked();
        });
        ui.ctx().accesskit_node_builder(combo.response.id, |node| node.set_label("Transition"));
        if timed {
            super::studio::duration(ui, &mut self.project.transition.millis);
        }
        if open {
            self.prefs.layout.show(Dock::Transitions);
        }
    }

    /// The menu of the bar: what it has, and where it is.
    fn bar_menu(&mut self, ui: &mut Ui) {
        for tool in Tool::ALL {
            let mut on = self.prefs.layout.tools.contains(&tool);
            if ui.checkbox(&mut on, tool.name()).changed() {
                self.prefs.layout.use_tool(tool, on);
            }
        }
        ui.separator();
        for (spot, name) in Spot::ALL {
            ui.radio_value(&mut self.prefs.layout.bar, spot, name);
        }
        ui.separator();
        if ui.button("Change the Order…").clicked() {
            self.settings_at(Page::Layout);
        }
    }

    fn press(&mut self, press: Press) {
        match press {
            Press::Live if self.once(1) => {
                let live = self.broadcast.is_some();
                let leaving = self.broadcast.as_ref().is_some_and(|b| b.leaving.is_some());
                match (live, self.prefs.ask_start_stream, self.prefs.ask_stop_stream && !leaving) {
                    (false, true, _) => self.dialogs.sure = Some(Sure::StartStream),
                    (true, _, true) => self.dialogs.sure = Some(Sure::StopStream),
                    (false, ..) => self.go_live(),
                    (true, ..) => self.leave_stream(),
                }
                self.done(1);
            }
            Press::Record if self.once(0) => {
                match &self.recording {
                    Some(_) if self.prefs.ask_stop_record => self.dialogs.sure = Some(Sure::StopRecording),
                    Some(recording) => recording.stop(),
                    None => self.record(),
                }
                self.done(0);
            }
            Press::Replay if self.once(2) => {
                if self.replay.is_some() { self.stop_replay() } else { self.start_replay() }
                self.done(2);
            }
            Press::Camera if self.once(3) => {
                if self.camera_on() { self.stop_camera() } else { self.start_camera() }
                self.done(3);
            }
            Press::Delay(act) if self.once(4) => {
                self.act(act);
                self.done(4);
            }
            Press::Pause(pause) => self.recording.iter().for_each(|r| r.pause(pause)),
            Press::Split => self.recording.iter().for_each(|r| r.split()),
            Press::Mark => self.recording.iter().for_each(|r| r.mark()),
            Press::Save => self.replay.iter().for_each(|r| r.save()),
            Press::SetCamera => self.dialogs.camera = true,
            Press::Studio => self.set_studio(!self.prefs.studio.on),
            Press::Settings => self.open_settings(),
            Press::Exit => _ = self.close(),
            // The second click of a double click.
            Press::Live | Press::Record | Press::Replay | Press::Camera | Press::Delay(_) => {}
        }
    }

    pub(super) fn settings_at(&mut self, page: Page) {
        self.open_settings();
        self.dialogs.sheet.iter_mut().for_each(|s| s.page = page);
    }

    /// What is above everything: the menus, and what is going on.
    pub(super) fn header(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            let menus = self.menu_bar(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // In the narrowest window there is only room for the dot. The menu Help has this too.
                if ui.cursor().right() - menus > 50.0 && look::icon_toggle(ui, Icon::Heart, "Leave a tip for the maker of Umbercast", look::RUST).clicked() {
                    self.accounts.browse(look::TIP);
                }
                ui.add_space(6.0);
                let (text, color) = self.state();
                let words = ui.painter().layout_no_wrap(text.clone(), look::strong(13.0), tone().text);
                // Without room beside the menus, the dot says it, and the words are there under the mouse.
                let room = ui.cursor().right() - menus > words.size().x + 20.0;
                let (rect, response) = ui.allocate_exact_size(if room { words.size() + vec2(16.0, 0.0) } else { vec2(10.0, words.size().y) }, Sense::hover());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &text));
                ui.painter().circle_filled(pos2(rect.left() + 5.0, rect.center().y), 4.0, color);
                if room {
                    ui.painter().galley(pos2(rect.left() + 16.0, rect.top()), words, tone().text);
                } else {
                    response.on_hover_text(text);
                }
            });
        });
    }

    /// What the icon beside the clock says, and what its menu can do.
    #[cfg(windows)]
    pub fn tray(&self) -> (String, [(Act, bool); 3]) {
        let stream = if self.broadcast.is_some() { Act::StopStream } else { Act::StartStream };
        let record = if self.recording.is_some() { Act::StopRecording } else { Act::StartRecording };
        let hide = if self.can(Act::HideAll) { Act::HideAll } else { Act::ShowAll };
        (format!("Umbercast: {}", self.state().0), [stream, record, hide].map(|act| (act, self.can(act))))
    }

    /// Something was chosen in that menu. Returns whether the user has to see the window: it asks something, or something is wrong.
    #[cfg(windows)]
    pub fn chosen_in_tray(&mut self, act: Act) -> bool {
        let known = self.notices.len();
        // By now it can have ended by itself, and the button would begin anew.
        if self.can(act) {
            match act {
                Act::StartStream | Act::StopStream => self.press(Press::Live),
                Act::StartRecording | Act::StopRecording => self.press(Press::Record),
                _ => self.act(act),
            }
        }
        self.dialogs.sure.is_some() || self.notices.len() > known
    }

    /// In a few words, what is going on.
    fn state(&self) -> (String, Color32) {
        let on = |phase| matches!(phase, Phase::On | Phase::Again);
        let live = self.broadcast.as_ref().map(|b| b.channels.iter().filter(|c| on(c.status.lock().unwrap().phase)).count());
        // What viewers see is not what is said just now.
        let behind = self.broadcast.as_ref().map(|b| b.delay()).filter(|d| !d.is_zero()).map_or(String::new(), |d| format!(", {} s behind", d.as_secs()));
        let hidden = if self.cover.is_some() { ", hidden" } else { "" };
        let also = format!("{behind}{}{hidden}", if self.recording.is_some() { ", recording" } else { "" });
        match live {
            Some(0) => (format!("Connecting{also}"), tone().warn),
            Some(1) => (format!("On air{also}"), tone().live),
            Some(count) => (format!("On air on {count} platforms{also}"), tone().live),
            None if self.recording.as_ref().is_some_and(|r| r.paused()) => ("Recording is paused".into(), tone().warn),
            None if self.recording.is_some() => (format!("Recording{hidden}"), tone().live),
            None if self.cover.is_some() => ("Hidden".into(), tone().warn),
            None => ("Ready".into(), tone().good),
        }
    }

    /// The icons beside the name of a panel, or below its list.
    pub(super) fn tools(ui: &mut Ui, room: Rect, contents: impl FnOnce(&mut Ui)) {
        ui.scope_builder(egui::UiBuilder::new().id_salt("tools").max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            // Beside the name is outside of where the contents are.
            ui.set_clip_rect(room.expand(1.0));
            ui.spacing_mut().item_spacing.x = 2.0;
            contents(ui);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_goes_where_it_usually_is() {
        let mut layout = Layout::default();
        layout.use_tool(Tool::Record, false);
        assert!(!layout.tools.contains(&Tool::Record));
        layout.use_tool(Tool::Record, true);
        layout.use_tool(Tool::Record, true);
        assert_eq!(layout.tools, Tool::USUAL);
        layout.use_tool(Tool::Exit, true);
        layout.use_tool(Tool::Transition, true);
        assert_eq!(layout.tools, Tool::ALL);
    }
}
