//! The two buttons that matter, and how what they began is doing.

use std::time::{Duration, Instant};

use egui::{CornerRadius, Rect, RichText, Sense, Ui, pos2, vec2};
use rusty_win::ask;

use super::{Desk, Page, quiet};
use crate::look::{self, BONE, GLOW, Icon, LICHEN, PATINA, RAISED};
use crate::record::Recording;
use crate::reel::{Phase, Status};
use crate::stream::Broadcast;

/// The second click of a double click would do the opposite of the first.
const TWICE: Duration = Duration::from_millis(700);

/// How fast a stream goes out, looked at once a second.
#[derive(Clone, Copy)]
pub(super) struct Pace {
    at: Instant,
    bytes: u64,
    rate: f32,
}

pub(super) fn time(passed: Duration) -> String {
    let s = passed.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

pub(super) fn bytes(count: u64) -> String {
    let mb = count as f64 / 1e6;
    if mb < 1000.0 { format!("{mb:.0} MB") } else { format!("{:.1} GB", mb / 1000.0) }
}

impl Desk {
    pub(super) fn outputs(&mut self, ui: &mut Ui) {
        let half = (ui.available_width() - 8.0) / 2.0;
        let record = self.recording.as_ref().map(|r| r.status.lock().unwrap().clone());
        ui.horizontal(|ui| {
            let (text, on, can) = match &record {
                None => ("Record", false, true),
                Some(s) if s.phase == Phase::Starting => ("Starting…", true, false),
                Some(s) if s.phase == Phase::Stopping => ("Finishing…", true, false),
                Some(_) => ("Stop recording", true, true),
            };
            if ui.add_enabled_ui(can, |ui| look::large_button(ui, half, text, on, false)).inner.clicked() && self.once(0) {
                match &self.recording {
                    Some(recording) => recording.stop(),
                    None => self.record(),
                }
            }
            let live = self.broadcast.is_some();
            if look::large_button(ui, half, if live { "End stream" } else { "Go live" }, live, true).clicked() && self.once(1) {
                if live { self.end_stream() } else { self.go_live() }
            }
        });
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(half, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(half);
                self.recorded(ui, record.as_ref());
            });
            if let Some(broadcast) = &self.broadcast {
                figures(ui, time(broadcast.since.elapsed()), "live");
            }
        });
        egui::ScrollArea::vertical().id_salt("destinations").auto_shrink(false).show(ui, |ui| self.destinations(ui, half));
    }

    /// Whether a press of one of the large buttons counts.
    fn once(&mut self, button: usize) -> bool {
        let counts = self.pressed[button].is_none_or(|at| at.elapsed() > TWICE);
        if counts {
            self.pressed[button] = Some(Instant::now());
        }
        counts
    }

    fn recorded(&mut self, ui: &mut Ui, status: Option<&Status>) {
        match status {
            Some(status) => {
                figures(ui, time(status.since.map_or(Duration::ZERO, |s| s.elapsed())), &bytes(status.bytes));
                if status.lost > 0 {
                    ui.label(RichText::new(format!("{} lost", status.lost)).color(GLOW).text_style(egui::TextStyle::Small)).on_hover_text("Pictures that were not made in time");
                }
                if let Some(room) = self.room.filter(|room| *room < 5_000_000_000) {
                    ui.label(RichText::new(format!("{} free", bytes(room))).color(GLOW).text_style(egui::TextStyle::Small)).on_hover_text("The disk is nearly full");
                }
            }
            None => {
                if look::icon_button(ui, Icon::Folder, "Open the folder of the recordings").clicked() {
                    _ = std::fs::create_dir_all(&self.settings.folder);
                    ask::open_folder(&self.settings.folder);
                }
                if let Some(file) = &self.last_recording {
                    let name = file.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    ui.add(egui::Label::new(quiet(name)).truncate());
                }
            }
        }
    }

    fn destinations(&mut self, ui: &mut Ui, half: f32) {
        if self.settings.destinations.is_empty() {
            if ui.button("Add where you stream to").clicked() {
                self.page = Page::Settings;
            }
            return;
        }
        let count = self.settings.destinations.len();
        for row in 0..count.div_ceil(2) {
            ui.horizontal(|ui| {
                for at in row * 2..count.min(row * 2 + 2) {
                    self.destination(ui, at, half);
                }
            });
        }
    }

    /// One platform: whether it is streamed to, and how that goes.
    fn destination(&mut self, ui: &mut Ui, at: usize, wide: f32) {
        let mut destination = self.settings.destinations[at].clone();
        let (rect, response) = ui.allocate_exact_size(vec2(wide, 30.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(4), RAISED.gamma_multiply(0.55));
        let title = destination.title().to_owned();
        let place = Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(32.0, 18.0));
        // A child: what is drawn in it does not move what comes after.
        let mut inside = ui.new_child(egui::UiBuilder::new().id_salt(destination.id).max_rect(place));
        let switched = look::switch(&mut inside, &mut destination.on, &format!("Stream to {title}")).changed();
        let status = self.broadcast.as_ref().and_then(|b| b.channels.iter().find(|c| c.id == destination.id)).map(|c| c.status.lock().unwrap().clone());
        let (text, color) = match &status {
            Some(s) => match s.phase {
                Phase::Starting => ("connecting".to_owned(), LICHEN),
                Phase::On => (self.paces.get(&destination.id).map_or_else(|| "live".to_owned(), |p| format!("{:.1} Mbit/s", p.rate)), PATINA),
                Phase::Again => ("retrying".to_owned(), GLOW),
                Phase::Stopping => ("ending".to_owned(), LICHEN),
                Phase::Off => ("ended".to_owned(), GLOW),
            },
            None => (String::new(), LICHEN),
        };
        let why = status.and_then(|s| s.trouble);
        if !text.is_empty() {
            let said = format!("{title}: {text}. {}", why.as_deref().unwrap_or_default());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
        }
        let painter = ui.painter();
        let galley = painter.layout_no_wrap(text, look::numbers(14.5), color);
        let right = rect.right() - 8.0 - galley.size().x;
        painter.galley(pos2(right, rect.center().y - galley.size().y / 2.0), galley, color);
        let ink = if destination.on { BONE } else { LICHEN };
        look::short_text(painter, pos2(rect.left() + 48.0, rect.center().y), right - rect.left() - 54.0, &title, egui::FontId::proportional(14.0), ink);
        if let Some(why) = why {
            response.on_hover_text(why);
        }
        if switched {
            self.settings.destinations[at].on = destination.on;
            if let Some(broadcast) = &mut self.broadcast {
                match (destination.on, destination.goal()) {
                    (true, Ok(goal)) => broadcast.add(goal),
                    (true, Err(why)) => {
                        self.settings.destinations[at].on = false;
                        self.notice(why);
                    }
                    (false, _) => broadcast.remove(destination.id),
                }
            }
        }
    }

    pub(super) fn record(&mut self) {
        let encoding = self.settings.recording(self.project.canvas);
        self.recording = Some(Recording::start(self.studio.kit(), encoding, &self.settings.folder));
    }

    fn go_live(&mut self) {
        let on: Vec<_> = self.settings.destinations.iter().filter(|d| d.on).map(crate::settings::Destination::goal).collect();
        if on.is_empty() {
            self.notice(if self.settings.destinations.is_empty() { "Add where you stream to first: a platform and your stream key." } else { "Switch on where to stream to first." });
            if self.settings.destinations.is_empty() {
                self.page = Page::Settings;
            }
            return;
        }
        let mut goals = Vec::new();
        for one in on {
            match one {
                Ok(goal) => goals.push(goal),
                Err(why) => self.notice(why),
            }
        }
        // The others go live anyway: one that is not set up should not keep them.
        if !goals.is_empty() {
            self.paces.clear();
            self.broadcast = Some(Broadcast::start(self.studio.kit(), self.settings.stream(self.project.canvas), goals));
        }
    }

    pub(super) fn end_stream(&mut self) {
        if let Some(broadcast) = self.broadcast.take() {
            // It says goodbye to the platforms, which takes a moment.
            self.ending.push(std::thread::spawn(move || drop(broadcast)));
        }
    }

    /// Takes away what has ended by itself, and says why.
    pub(super) fn watch_outputs(&mut self) {
        self.ending.retain(|e| !e.is_finished());
        if let Some(recording) = &self.recording {
            let status = recording.status.lock().unwrap().clone();
            if status.phase == Phase::Off {
                self.last_recording = status.since.map(|_| recording.file.clone());
                self.recording = None;
                if let Some(why) = status.trouble {
                    self.notice(why);
                }
            }
        }
        let Some(broadcast) = &self.broadcast else { return };
        let mut ended = Vec::new();
        let all: Vec<(u64, Status)> = broadcast.channels.iter().map(|c| (c.id, c.status.lock().unwrap().clone())).collect();
        for (id, status) in &all {
            let pace = self.paces.entry(*id).or_insert(Pace { at: Instant::now(), bytes: status.bytes, rate: 0.0 });
            let passed = pace.at.elapsed().as_secs_f32();
            if passed >= 1.0 {
                let rate = status.bytes.saturating_sub(pace.bytes) as f32 * 8.0 / 1e6 / passed;
                *pace = Pace { at: Instant::now(), bytes: status.bytes, rate };
            }
        }
        for (id, status) in &all {
            let Some(why) = status.trouble.as_ref().filter(|_| status.phase == Phase::Off) else { continue };
            // Said once.
            broadcast.channels.iter().filter(|c| c.id == *id).for_each(|c| c.status.lock().unwrap().trouble = None);
            let title = self.settings.destinations.iter().find(|d| d.id == *id).map_or("Stream", |d| d.title());
            ended.push(format!("{title}: {why}"));
        }
        ended.into_iter().for_each(|why| self.notice(why));
        if all.iter().all(|(_, s)| s.phase == Phase::Off) {
            self.end_stream();
        }
    }
}

fn figures(ui: &mut Ui, large: String, small: &str) {
    ui.label(RichText::new(large).font(look::numbers(18.0)));
    ui.label(quiet(small));
}
