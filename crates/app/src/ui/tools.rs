//! The menu Tools: a timer that ends the stream or the recording, scenes that follow the window in front, and the
//! plugins.

use std::time::{Duration, Instant};

use egui::{Align, Button, Checkbox, ComboBox, DragValue, Frame, Layout, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, UiBuilder, vec2};
use umbercast_core::keys::Act;
use umbercast_core::project::{Id, Switcher};

use super::dialogs::{answers, modal};
use super::outputs::time;
use super::settings::heading;
use super::sources::field;
use super::{Desk, look, quiet};
use crate::look::{Icon, tone};
use crate::settings::{LEAST_DELAY, MOST_DELAY, Timer};

/// How often it is looked at which window is in front.
const PAUSE: Duration = Duration::from_millis(300);

/// Whether an output ran when it was looked at last, and how long it will have run when its timer ends it.
#[derive(Clone, Copy, Default)]
pub(super) struct Countdown {
    ran: bool,
    pub(super) ends: Option<Duration>,
}

impl Countdown {
    /// Returns whether it is time to end the output, which has run for `long`.
    fn passed(&mut self, long: Option<Duration>, timer: &Timer) -> bool {
        let Some(long) = long else {
            *self = Self::default();
            return false;
        };
        if !std::mem::replace(&mut self.ran, true) && timer.always {
            self.ends = Some(timer.long());
        }
        self.ends.take_if(|ends| *ends <= long).is_some()
    }
}

impl Desk {
    pub(super) fn tools_menu(&mut self, ui: &mut Ui) {
        let act = if self.can(Act::HideAll) { Act::HideAll } else { Act::ShowAll };
        if ui.button(act.name()).on_hover_text("Viewers see a black picture and hear nothing. It can have a hotkey: Settings, Hotkeys.").clicked() {
            self.act(act);
        }
        ui.separator();
        if ui.button("Automatic Scene Switcher").clicked() {
            self.dialogs.switcher = true;
        }
        if ui.button("Output Timer").clicked() {
            self.dialogs.timers = true;
        }
        if ui.button("WebSocket Server Settings").clicked() {
            self.open_remote();
        }
        if ui.button("Plugin Manager").clicked() {
            self.dialogs.plugins = Some(self.prefs.live_delay.clone());
        }
    }

    /// How long the stream and the recording have run. What a recording was paused does not count.
    fn have_run(&self) -> [Option<Duration>; 2] {
        [self.broadcast.as_ref().map(|b| b.since.elapsed()), self.recording.as_ref().map(|r| r.status.lock().unwrap().long())]
    }

    pub(super) fn watch_timers(&mut self) {
        let (runs, timers) = (self.have_run(), &self.prefs.timers);
        let ended = [self.countdowns[0].passed(runs[0], &timers.stream), self.countdowns[1].passed(runs[1], &timers.record)];
        for (ended, act, said) in [(ended[0], Act::StopStream, "The timer has ended the stream"), (ended[1], Act::StopRecording, "The timer has ended the recording")] {
            // Asked twice, a stream with a delay ends at once: not if the user has ended it already.
            let leaving = act == Act::StopStream && self.broadcast.as_ref().is_some_and(|b| b.leaving.is_some());
            if ended && !leaving && self.can(act) {
                self.act(act);
                self.said = said.into();
            }
        }
    }

    /// Goes to the scene for the window that is in front.
    pub(super) fn follow_front(&mut self) {
        if !self.project.switcher.on || self.switched.is_some_and(|at| at.elapsed() < PAUSE) {
            return;
        }
        self.switched = Some(Instant::now());
        let Some(title) = (self.front)() else { return };
        let there = |id: &Id| self.project.scenes.iter().any(|s| s.id == *id);
        let Some(scene) = self.project.switcher.scene_for(&title).filter(there) else { return };
        if self.prefs.studio.on { self.put_on(scene) } else { self.show_scene(scene) }
    }

    pub(super) fn timers_dialog(&mut self, ui: &mut Ui) {
        if !self.dialogs.timers {
            return;
        }
        let runs = self.have_run();
        let mut open = true;
        let escape = modal(ui, "Output Timer", 420.0, |ui| {
            let timers = [("Stop streaming after", &mut self.prefs.timers.stream), ("Stop recording after", &mut self.prefs.timers.record)];
            for ((name, timer), (countdown, run)) in timers.into_iter().zip(self.countdowns.iter_mut().zip(runs)) {
                heading(ui, name);
                ui.push_id(name, |ui| {
                    ui.horizontal(|ui| {
                        let [mut h, mut m, mut s] = [timer.seconds / 3600, timer.seconds / 60 % 60, timer.seconds % 60];
                        for (value, most, unit, what) in [(&mut h, 99, " h", "Hours"), (&mut m, 59, " min", "Minutes"), (&mut s, 59, " s", "Seconds")] {
                            let shown = ui.add(DragValue::new(value).range(0..=most).speed(0.1).suffix(unit));
                            ui.ctx().accesskit_node_builder(shown.id, |node| node.set_label(format!("{name}: {what}")));
                        }
                        timer.seconds = (h * 3600 + m * 60 + s).max(1);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let runs = countdown.ends.is_some();
                            let pressed = ui.add_enabled(run.is_some(), Button::new(if runs { "Stop Timer" } else { "Start Timer" })).on_disabled_hover_text("Only while it runs");
                            ui.ctx().accesskit_node_builder(pressed.id, |node| node.set_label(format!("{name}: {}", if runs { "Stop Timer" } else { "Start Timer" })));
                            if pressed.clicked() {
                                countdown.ends = if runs { None } else { run.map(|run| run + timer.long()) };
                            }
                        });
                    });
                    let every = ui.add(Checkbox::new(&mut timer.always, "Start the timer every time"));
                    ui.ctx().accesskit_node_builder(every.id, |node| node.set_label(format!("{name}: every time")));
                    if let (Some(ends), Some(run)) = (countdown.ends, run) {
                        ui.label(quiet(format!("Ends in {}", time(ends.saturating_sub(run)))));
                        ui.ctx().request_repaint_after(Duration::from_millis(500));
                    }
                });
            }
            open = answers(ui, true, &["Close"]).is_none();
        });
        self.dialogs.timers = open && !escape;
    }

    pub(super) fn switcher_dialog(&mut self, ui: &mut Ui) {
        if !self.dialogs.switcher {
            return;
        }
        let scenes: Vec<(Id, String)> = self.project.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
        let name = |id: Id| scenes.iter().find(|s| s.0 == id).map_or("", |s| s.1.as_str());
        let mut open = true;
        let escape = modal(ui, "Automatic Scene Switcher", 560.0, |ui| {
            let Switcher { on, rules, otherwise } = &mut self.project.switcher;
            ui.checkbox(on, "Switch scenes by the window that is in front");
            ui.label(quiet("The first line whose words are in the title of the window counts. While Umbercast itself is in front, nothing changes."));
            ui.add_space(4.0);
            let mut gone = None;
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (n, (title, scene)) in rules.iter_mut().enumerate() {
                    ui.push_id(n, |ui| {
                        ui.horizontal(|ui| {
                            let words = ui.add(TextEdit::singleline(title).hint_text("Part of the title").desired_width(ui.available_width() - 250.0).char_limit(200));
                            ui.ctx().accesskit_node_builder(words.id, |node| node.set_label(format!("Window title {}", n + 1)));
                            let list = ComboBox::from_id_salt("scene").width(200.0).selected_text(name(*scene)).truncate().show_ui(ui, |ui| {
                                for (id, name) in &scenes {
                                    ui.selectable_value(scene, *id, name);
                                }
                            });
                            ui.ctx().accesskit_node_builder(list.response.id, |node| node.set_label(format!("Scene {}", n + 1)));
                            if look::icon_button(ui, Icon::Remove, "Remove Line").clicked() {
                                gone = Some(n);
                            }
                        });
                    });
                }
            });
            gone.into_iter().for_each(|n| _ = rules.remove(n));
            if ui.button("Add Line").clicked() {
                rules.push((String::new(), scenes[0].0));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("All other windows");
                let shown = otherwise.map_or("Do not switch", name);
                let list = ComboBox::from_id_salt("otherwise").width(ui.available_width()).selected_text(shown).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(otherwise, None, "Do not switch");
                    for (id, name) in &scenes {
                        ui.selectable_value(otherwise, Some(*id), name);
                    }
                });
                ui.ctx().accesskit_node_builder(list.response.id, |node| node.set_label("All other windows"));
            });
            open = answers(ui, true, &["Close"]).is_none();
        });
        self.dialogs.switcher = open && !escape;
    }

    pub(super) fn plugins_dialog(&mut self, ui: &mut Ui) {
        let Some(mut plugin) = self.dialogs.plugins.take() else { return };
        let mut answer = None;
        let escape = modal(ui, "Plugin Manager", 640.0, |ui| {
            let all = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 230.0));
            ui.allocate_rect(all, Sense::hover());
            let (pages, page) = (all.with_max_x(all.left() + 150.0), all.with_min_x(all.left() + 160.0));
            ui.painter().rect_filled(pages, look::corners(), tone().sunk);
            ui.scope_builder(UiBuilder::new().id_salt("pages").max_rect(pages.shrink(4.0)), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for (name, here) in [("Browse", false), ("Installed", true), ("Updates", false)] {
                    let button = Button::selectable(here, name).min_size(vec2(ui.available_width(), 30.0));
                    ui.add_enabled(here, button).on_disabled_hover_text("Plugins come with Umbercast, and are updated with it.");
                }
            });
            ui.scope_builder(UiBuilder::new().id_salt("page").max_rect(page), |ui| {
                ui.label(RichText::new("Installed").font(look::strong(14.0)));
                ui.label(quiet("These come with Umbercast."));
                ui.add_space(4.0);
                Frame::NONE.fill(tone().sunk).corner_radius(look::corners()).inner_margin(10).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Live Delay").font(look::strong(13.0)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| look::switch(ui, &mut plugin.on, "Use Live Delay"));
                    });
                    ui.label(quiet("Add a delay while you are live, and drop it again, without ending the stream. The button is in the bar under the picture, and there are hotkeys for it."));
                    ui.add_enabled_ui(plugin.on, |ui| {
                        field(ui, "Delay", |ui| ui.add(DragValue::new(&mut plugin.seconds).range(LEAST_DELAY..=MOST_DELAY).speed(0.2).suffix(" s")));
                    });
                    ui.label(quiet("When you add it, viewers see that much of the stream again. It is kept in memory for that, and not on the disk."));
                });
            });
            answer = answers(ui, true, &["Save", "Discard"]);
        });
        match answer {
            Some(0) => self.prefs.live_delay = plugin,
            None if !escape => self.dialogs.plugins = Some(plugin),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_ends_what_runs_once() {
        let long = |s| Some(Duration::from_secs(s));
        let timer = Timer { seconds: 60, always: false };
        let mut one = Countdown::default();
        assert!(!one.passed(long(1000), &timer), "nobody has started it");
        one.ends = long(1060);
        assert!(!one.passed(long(1059), &timer));
        assert!(one.passed(long(1060), &timer));
        assert!(!one.passed(long(1061), &timer), "only once");
        // Every time: from the beginning of each.
        let always = Timer { always: true, ..timer };
        assert!(!one.passed(long(1062), &always), "this one ran before");
        assert!(!one.passed(None, &always));
        assert!(!one.passed(long(0), &always) && !one.passed(long(59), &always) && one.passed(long(61), &always));
        // What ended before its timer takes it with it.
        one.ends = long(2000);
        assert!(!one.passed(None, &timer) && one.ends.is_none());
    }
}
