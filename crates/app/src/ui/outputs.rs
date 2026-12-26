//! Streaming, recording and replays: the buttons, the platforms, and how it all is doing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{CornerRadius, Popup, Rect, RichText, Sense, Ui, pos2, vec2};
use rusty_core::keys::Act;
use rusty_core::project::Size;
use rusty_win::clock;
use rusty_win::encode::Backend;

use super::dialogs::Sure;
use super::docks::{Dock, hint, with_tools};
use super::logs::how;
use super::settings::Page;
use super::{Desk, quiet};
use crate::accounts::Accounts;
use crate::look::{self, Icon, tone};
use crate::record::Recording;
use crate::reel::{Phase, Status};
use crate::settings::{Destination, Platform, Settings};
use crate::stream::{Broadcast, Goal};

/// The second click of a double click would do the opposite of the first.
const TWICE: Duration = Duration::from_millis(700);

/// How fast a stream goes out, looked at once a second.
#[derive(Clone, Copy)]
pub(super) struct Pace {
    at: Instant,
    bytes: u64,
    lost: u64,
    /// In megabits a second.
    rate: f32,
    /// By how much it was behind.
    behind: Duration,
    /// When pictures were left out last.
    lost_at: Option<Instant>,
}

impl Pace {
    fn new(status: &Status) -> Self {
        Self { at: Instant::now(), bytes: status.bytes, lost: status.lost, rate: 0.0, behind: Duration::ZERO, lost_at: None }
    }

    /// Looks again, `passed` after the last time.
    fn next(&self, status: &Status, passed: Duration) -> Self {
        let rate = status.bytes.saturating_sub(self.bytes) as f32 * 8.0 / 1e6 / passed.as_secs_f32();
        let lost_at = if status.lost > self.lost { Some(Instant::now()) } else { self.lost_at };
        Self { rate, behind: status.behind, lost_at, ..Self::new(status) }
    }
}

/// How well a connection takes what it is sent.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Line {
    /// Nothing is sent, or not yet.
    None,
    Good,
    /// It just manages.
    Slow,
    /// Viewers notice.
    Bad,
}

impl Line {
    fn of(status: &Status, pace: Option<&Pace>) -> Self {
        match (status.phase, pace) {
            (Phase::Again, _) => Self::Bad,
            // In the first second nothing is known yet.
            (Phase::On, Some(pace)) if status.long() > Duration::from_secs(2) => {
                let losing = pace.lost_at.is_some_and(|at| at.elapsed() < Duration::from_secs(5));
                if losing || pace.rate == 0.0 || pace.behind > Duration::from_millis(1500) {
                    Self::Bad
                } else if pace.behind > Duration::from_millis(500) {
                    Self::Slow
                } else {
                    Self::Good
                }
            }
            (Phase::On, _) => Self::Good,
            _ => Self::None,
        }
    }

    fn says(self) -> &'static str {
        match self {
            Self::None => "not streaming",
            Self::Good => "good",
            Self::Slow => "slow",
            Self::Bad => "too slow",
        }
    }

    /// Bars as on a phone. How many are lit says the same as their colour.
    fn bars(self, ui: &mut Ui) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(vec2(17.0, 14.0), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Connection: {}", self.says())));
        let (lit, color) = match self {
            Self::None => (0, tone().dim),
            Self::Good => (4, tone().good),
            Self::Slow => (2, tone().warn),
            Self::Bad => (1, tone().live),
        };
        for n in 0..4 {
            let bar = Rect::from_min_max(pos2(rect.left() + 4.5 * n as f32, rect.bottom() - 4.0 - 3.0 * n as f32), pos2(rect.left() + 4.5 * n as f32 + 3.0, rect.bottom()));
            ui.painter().rect_filled(bar, CornerRadius::same(1), if n < lit { color } else { tone().hover });
        }
        response
    }
}

/// What the program takes, looked at once a second.
#[derive(Default)]
pub(super) struct Numbers {
    last: Option<(Instant, Duration, u64)>,
    /// In percent of all processors.
    pub(super) cpu: f32,
    pub(super) fps: f32,
    pub(super) memory: u64,
}

pub(super) fn time(passed: Duration) -> String {
    let s = passed.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

pub(super) fn bytes(count: u64) -> String {
    let mb = count as f64 / 1e6;
    if mb < 1000.0 { format!("{mb:.0} MB") } else { format!("{:.1} GB", mb / 1000.0) }
}

fn share(part: u64, whole: u64) -> String {
    format!("{part} ({:.1}%)", if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 })
}

/// Where a stream goes and how, or what is missing for it.
fn goal(settings: &Settings, accounts: &Arc<Accounts>, to: &Destination, canvas: Size, backend: &Backend) -> Result<Goal, String> {
    if to.account && accounts.user(to.platform).is_none() {
        return Err(format!("{}: connect your account first, or enter a stream key: Settings, Stream.", to.title()));
    }
    Ok(Goal { door: accounts.door(to), ..settings.goal(to, canvas, backend)? })
}

impl Desk {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 4.0;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let wide = ui.available_width();
            let live = self.broadcast.is_some();
            // How long viewers still have something to see.
            let left = self.broadcast.as_ref().and_then(|b| Some(b.delay().saturating_sub(b.leaving?.elapsed())));
            let text = match left {
                Some(left) => format!("End Now ({} s left)", left.as_secs() + 1),
                None => if live { "Stop Streaming" } else { "Start Streaming" }.into(),
            };
            if look::wide_button(ui, wide, &text, live.then_some(tone().live)).clicked() && self.once(1) {
                match (live, self.prefs.ask_start_stream, self.prefs.ask_stop_stream && left.is_none()) {
                    (false, true, _) => self.dialogs.sure = Some(Sure::StartStream),
                    (true, _, true) => self.dialogs.sure = Some(Sure::StopStream),
                    (false, ..) => self.go_live(),
                    (true, ..) => self.leave_stream(),
                }
                self.done(1);
            }
            if self.prefs.live_delay.on {
                self.delay_button(ui, wide);
            }
            let state = self.recording.as_ref().map(|r| (r.phase(), r.paused(), r.chapters));
            let phase = state.map(|(phase, ..)| phase);
            let (text, can) = match phase {
                None => ("Start Recording", true),
                Some(Phase::Starting) => ("Starting…", false),
                Some(Phase::Stopping) => ("Stopping…", false),
                Some(_) => ("Stop Recording", true),
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let more = match state {
                    Some((Phase::On, _, chapters)) => 52.0 + if chapters { 26.0 } else { 0.0 },
                    _ => 0.0,
                };
                // The words come first: without room beside them, the rest is below.
                let beside = wide - more >= 104.0;
                if ui.add_enabled_ui(can, |ui| look::wide_button(ui, if beside { wide - more } else { wide }, text, phase.map(|_| tone().live))).inner.clicked() && self.once(0) {
                    match &self.recording {
                        Some(_) if self.prefs.ask_stop_record => self.dialogs.sure = Some(Sure::StopRecording),
                        Some(recording) => recording.stop(),
                        None => self.record(),
                    }
                    self.done(0);
                }
                if more > 0.0 && !beside {
                    ui.end_row();
                    ui.add_space((wide - more) / 2.0);
                }
                let (Some(recording), Some((Phase::On, paused, chapters))) = (&self.recording, state) else { return };
                let (icon, tip) = if paused { (Icon::Play, "Unpause Recording") } else { (Icon::Pause, "Pause Recording") };
                if look::icon_toggle(ui, icon, tip, if paused { tone().warn } else { tone().dim }).clicked() {
                    recording.pause(!paused);
                }
                let button = |ui: &mut Ui, icon, tip| ui.add_enabled_ui(!paused, |ui| look::icon_button(ui, icon, tip)).inner.clicked();
                if button(ui, Icon::Split, "Split Recording File") {
                    recording.split();
                }
                if chapters && button(ui, Icon::Mark, "Add Chapter Marker") {
                    recording.mark();
                }
            });
            if self.settings.replay.on || self.replay.is_some() {
                self.replay_buttons(ui, wide);
            }
            // shortcut: there is none elsewhere yet.
            if cfg!(windows) {
                self.camera_buttons(ui, wide);
            }
            let studio = self.prefs.studio.on;
            if look::wide_button(ui, wide, "Studio Mode", studio.then_some(tone().select)).clicked() {
                self.set_studio(!studio);
            }
            if look::wide_button(ui, wide, "Settings", None).clicked() {
                self.open_settings();
            }
            if look::wide_button(ui, wide, "Exit", None).clicked() {
                self.close();
            }
        });
    }

    fn camera_buttons(&mut self, ui: &mut Ui, wide: f32) {
        let on = self.camera_on();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let text = if on { "Stop Virtual Camera" } else { "Start Virtual Camera" };
            if look::wide_button(ui, wide - 26.0, text, on.then_some(tone().live)).clicked() && self.once(3) {
                if on { self.stop_camera() } else { self.start_camera() }
                self.done(3);
            }
            if look::icon_button(ui, Icon::Settings, "Configure Virtual Camera").clicked() {
                self.dialogs.camera = true;
            }
        });
    }

    /// Adds the delay of the plugin, or drops the one there is.
    fn delay_button(&mut self, ui: &mut Ui, wide: f32) {
        let (long, live) = (self.prefs.live_delay.long(), self.broadcast.as_ref().filter(|b| b.leaving.is_none()));
        let act = if live.is_some_and(|b| !b.delay().is_zero()) { Act::DropDelay } else { Act::AddDelay };
        let text = match live.map(|b| long.saturating_sub(b.kept())) {
            Some(_) if act == Act::DropDelay => act.name().into(),
            Some(left) if !left.is_zero() => format!("Delay ready in {} s", left.as_secs() + 1),
            _ => format!("Add {} s Delay", long.as_secs()),
        };
        let lit = (act == Act::DropDelay).then_some(tone().select);
        if ui.add_enabled_ui(self.can(act), |ui| look::wide_button(ui, wide, &text, lit)).inner.clicked() && self.once(4) {
            self.act(act);
            self.done(4);
        }
    }

    fn replay_buttons(&mut self, ui: &mut Ui, wide: f32) {
        let on = self.replay.is_some();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let text = if on { "Stop Replay Buffer" } else { "Start Replay Buffer" };
            if look::wide_button(ui, if on { wide - 26.0 } else { wide }, text, on.then_some(tone().live)).clicked() && self.once(2) {
                if on { self.stop_replay() } else { self.start_replay() }
                self.done(2);
            }
            if let Some(replay) = self.replay.as_ref().filter(|_| on)
                && look::icon_button(ui, Icon::Save, "Save Replay").clicked()
            {
                replay.save();
            }
        });
    }

    /// It may have taken a moment until it was done: what was clicked meanwhile does not count either.
    fn done(&mut self, button: usize) {
        self.pressed[button] = Some(Instant::now());
    }

    /// Whether a press of one of these buttons counts.
    fn once(&mut self, button: usize) -> bool {
        let counts = self.pressed[button].is_none_or(|at| at.elapsed() > TWICE);
        if counts {
            self.pressed[button] = Some(Instant::now());
        }
        counts
    }

    pub(super) fn platforms(&mut self, ui: &mut Ui) {
        let (list, tools) = with_tools(ui);
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        if self.settings.destinations.is_empty() {
            hint(ui, list, "Add the platforms you stream to with the + button below. All that are switched on go live at the same time.");
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(3.0)), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                (0..self.settings.destinations.len()).for_each(|at| self.destination(ui, at));
            });
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let add = look::icon_button(ui, Icon::Add, "Add Platform");
            Popup::menu(&add).show(|ui| {
                for platform in Platform::ALL {
                    if ui.button(platform.name()).clicked() {
                        self.stream_settings();
                        self.dialogs.sheet.iter_mut().for_each(|s| s.add(platform));
                    }
                }
            });
            if look::icon_button(ui, Icon::Settings, "Stream Settings").clicked() {
                self.stream_settings();
            }
        });
    }

    fn stream_settings(&mut self) {
        self.open_settings();
        self.dialogs.sheet.iter_mut().for_each(|s| s.page = Page::Stream);
    }

    /// One platform: whether it is streamed to, and how that goes.
    fn destination(&mut self, ui: &mut Ui, at: usize) {
        let mut destination = self.settings.destinations[at].clone();
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(3), tone().panel);
        let title = destination.title().to_owned();
        let place = Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), vec2(32.0, 18.0));
        // A child: what is drawn in it does not move what comes after.
        let mut inside = ui.new_child(egui::UiBuilder::new().id_salt(destination.id).max_rect(place));
        let switched = look::switch(&mut inside, &mut destination.on, &format!("Stream to {title}")).changed();
        let status = self.broadcast.as_ref().and_then(|b| b.channels.iter().find(|c| c.id == destination.id)).map(|c| c.status.lock().unwrap().clone());
        let (text, color) = match &status {
            Some(s) => match s.phase {
                Phase::Starting => ("Connecting".to_owned(), tone().dim),
                Phase::On => (self.paces.get(&destination.id).map_or_else(|| "Live".to_owned(), |p| format!("{:.1} Mbit/s", p.rate)), tone().good),
                Phase::Again => ("Reconnecting".to_owned(), tone().warn),
                Phase::Stopping => ("Ending".to_owned(), tone().dim),
                Phase::Off => ("Ended".to_owned(), tone().warn),
            },
            None => (String::new(), tone().dim),
        };
        let why = status.and_then(|s| s.trouble);
        if !text.is_empty() {
            let said = format!("{title}: {text}. {}", why.as_deref().unwrap_or_default());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
        }
        let painter = ui.painter();
        let galley = painter.layout_no_wrap(text, look::numbers(12.0), color);
        let right = rect.right() - 8.0 - galley.size().x;
        painter.galley(pos2(right, rect.center().y - galley.size().y / 2.0), galley, color);
        let ink = if destination.on { tone().text } else { tone().dim };
        look::platform_mark(painter, Rect::from_center_size(pos2(rect.left() + 52.0, rect.center().y), vec2(16.0, 16.0)), destination.platform, if destination.on { 1.0 } else { 0.5 });
        look::short_text(painter, pos2(rect.left() + 65.0, rect.center().y), right - rect.left() - 71.0, &title, egui::FontId::proportional(13.0), ink);
        if let Some(why) = why {
            response.on_hover_text(why);
        }
        if switched {
            self.settings.destinations[at].on = destination.on;
            self.go_where_set();
        }
    }

    /// Makes a stream that runs go where the settings say.
    pub(super) fn go_where_set(&mut self) {
        let Some(broadcast) = &mut self.broadcast else { return };
        let there: Vec<u64> = broadcast.channels.iter().map(|c| c.id).collect();
        for id in there.iter().filter(|id| !self.settings.destinations.iter().any(|d| d.id == **id && d.on)) {
            broadcast.remove(*id);
        }
        // Nobody joins one that ends.
        if broadcast.leaving.is_some() {
            return;
        }
        let (mut wrong, backend) = (Vec::new(), self.devices.backend_now());
        for at in 0..self.settings.destinations.len() {
            let destination = &self.settings.destinations[at];
            if !destination.on || there.contains(&destination.id) {
                continue;
            }
            match goal(&self.settings, &self.accounts, destination, self.project.canvas, &backend) {
                Ok(goal) => broadcast.add(goal),
                Err(why) => {
                    self.settings.destinations[at].on = false;
                    wrong.push(why);
                }
            }
        }
        wrong.into_iter().for_each(|why| self.notice(why));
    }

    /// How near the slowest connection is to leaving pictures out: 1 is there.
    pub(super) fn congestion(&self) -> f32 {
        let worst = self.paces.values().map(|p| p.behind.as_secs_f32()).fold(0.0, f32::max);
        (worst * 1000.0 / crate::stream::BEHIND as f32).min(1.0)
    }

    /// What a stream is called.
    pub(super) fn name_of(&self, id: u64) -> &str {
        self.settings.destinations.iter().find(|d| d.id == id).map_or("Stream", |d| d.title())
    }

    /// The line at the bottom of the window.
    pub(super) fn status_bar(&mut self, ui: &mut Ui) {
        let record = self.recording.as_ref().map(|r| r.status.lock().unwrap().clone());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let part = |ui: &mut Ui, text: String, ink: egui::Color32| {
                ui.label(RichText::new(text).font(look::numbers(12.0)).color(ink));
                ui.separator();
            };
            part(ui, format!("{:.2} / {:.2} FPS", self.numbers.fps, self.settings.fps as f32), tone().text);
            part(ui, format!("CPU: {:.1}%", self.numbers.cpu), tone().text);
            let lamp = |on: bool| if on { tone().live } else { tone().dim };
            let paused = record.as_ref().is_some_and(|s| s.paused.is_some());
            part(ui, format!("REC: {}{}", time(record.as_ref().map_or(Duration::ZERO, Status::long)), if paused { " (Paused)" } else { "" }), if paused { tone().warn } else { lamp(record.is_some()) });
            let (long, delay) = self.broadcast.as_ref().map_or_else(Default::default, |b| (b.since.elapsed(), b.delay()));
            let later = if delay.is_zero() { String::new() } else { format!(" (Delay {} s)", delay.as_secs()) };
            part(ui, format!("LIVE: {}{later}", time(long)), lamp(self.broadcast.is_some()));
            if let Some(broadcast) = &self.broadcast {
                let all: Vec<(u64, Status)> = broadcast.channels.iter().map(|c| (c.id, c.status.lock().unwrap().clone())).collect();
                let (lost, sent) = all.iter().fold((0, 0), |(lost, sent), (_, s)| (lost + s.lost, sent + s.sent));
                part(ui, format!("Dropped Frames: {}", share(lost, lost + sent)), if lost > 0 { tone().warn } else { tone().text });
                let each: Vec<(Line, String)> = all.iter().map(|(id, status)| {
                    let pace = self.paces.get(id);
                    let line = Line::of(status, pace);
                    let how = if status.phase == Phase::Again { "reconnecting" } else if status.phase == Phase::On { line.says() } else { "not live" };
                    (line, format!("{}: {how}, {:.0} kbps, {} dropped", self.name_of(*id), pace.map_or(0.0, |p| p.rate) * 1000.0, share(status.lost, status.lost + status.sent)))
                }).collect();
                let worst = each.iter().map(|(line, _)| *line).max().unwrap_or(Line::None);
                let rate = ui.label(RichText::new(format!("{:.0} kbps", self.paces.values().map(|p| p.rate).sum::<f32>() * 1000.0)).font(look::numbers(12.0)).color(tone().text));
                let bars = worst.bars(ui);
                // With several platforms: which of them it is.
                (rate | bars).on_hover_text(each.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("\n"));
            } else {
                Line::None.bars(ui).on_hover_text("The connection is measured while you stream");
            }
            ui.separator();
            if let Some(room) = self.room.filter(|room| *room < 5_000_000_000) {
                part(ui, format!("The disk is nearly full: {} free", bytes(room)), tone().warn);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if let Some(status) = &record {
                    ui.label(quiet(format!("Recording, {}", bytes(status.bytes))));
                    ui.separator();
                }
                ui.add(egui::Label::new(quiet(self.said.as_str())).truncate());
            });
        });
    }

    pub(super) fn stats(&mut self, ui: &mut Ui) {
        use std::sync::atomic::Ordering::Relaxed;
        let shared = &self.studio.shared;
        let (frames, missed) = (shared.frames.load(Relaxed), shared.missed.load(Relaxed));
        let cost = shared.cost.load(Relaxed) as f32 / 1000.0;
        let due = 1000.0 / self.settings.fps as f32;
        let mut rows: Vec<(String, String, bool)> = vec![
            ("CPU Usage".into(), format!("{:.1}%", self.numbers.cpu), false),
            ("Memory Usage".into(), bytes(self.numbers.memory), false),
            ("FPS".into(), format!("{:.2}", self.numbers.fps), self.numbers.fps > 0.0 && self.numbers.fps < self.settings.fps as f32 * 0.95),
            ("Average time to render frame".into(), format!("{cost:.1} ms"), cost > due * 0.8),
            ("Frames missed due to rendering lag".into(), share(missed, frames + missed), missed * 100 > frames),
        ];
        if let Some(room) = self.room {
            rows.push(("Disk space available".into(), bytes(room), room < 5_000_000_000));
        }
        if let Some(recording) = &self.recording {
            let status = recording.status.lock().unwrap();
            rows.push(("Recording".into(), format!("{}, {} frames skipped", bytes(status.bytes), status.lost), status.lost > 0));
        }
        if let Some(replay) = &self.replay {
            rows.push(("Replay Buffer".into(), bytes(replay.status.lock().unwrap().bytes), false));
        }
        for channel in self.broadcast.iter().flat_map(|b| &b.channels) {
            let status = channel.status.lock().unwrap();
            let title = self.name_of(channel.id);
            let rate = self.paces.get(&channel.id).map_or(0.0, |p| p.rate) * 1000.0;
            rows.push((title.to_owned(), format!("{rate:.0} kbps, {}, {} dropped", bytes(status.bytes), share(status.lost, status.lost + status.sent)), status.lost > 0));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (name, value, bad) in rows {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(value).font(look::numbers(12.0)).color(if bad { tone().warn } else { tone().text }));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(quiet(name)).truncate()));
                    });
                });
            }
            if ui.button("Reset").clicked() {
                self.reset_stats();
            }
        });
    }

    pub(super) fn reset_stats(&mut self) {
        let shared = &self.studio.shared;
        [&shared.frames, &shared.missed].iter().for_each(|n| n.store(0, std::sync::atomic::Ordering::Relaxed));
        self.numbers.last = None;
    }

    fn count(&mut self) {
        let frames = self.studio.shared.frames.load(std::sync::atomic::Ordering::Relaxed);
        let numbers = &mut self.numbers;
        if numbers.last.as_ref().is_some_and(|(at, ..)| at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        let (cpu, memory) = clock::used();
        if let Some((at, cpu_then, frames_then)) = numbers.last {
            let passed = at.elapsed().as_secs_f32();
            let cores = std::thread::available_parallelism().map_or(1.0, |n| n.get() as f32);
            numbers.cpu = cpu.saturating_sub(cpu_then).as_secs_f32() * 100.0 / passed / cores;
            numbers.fps = frames.saturating_sub(frames_then) as f32 / passed;
        }
        (numbers.last, numbers.memory) = (Some((Instant::now(), cpu, frames)), memory);
        let looked_at = self.recording.is_some() || self.replay.is_some() || self.prefs.layout.place_mut(Dock::Stats).is_some_and(|p| p.shown);
        self.room = if looked_at { rusty_win::ask::room(&self.settings.folder) } else { None };
    }

    pub(super) fn record(&mut self) {
        match self.settings.recording(self.project.canvas, &self.devices.backend_now()) {
            Ok(take) => {
                self.log.say(&format!("Recording: {}", how(&take.encoding)));
                self.recording = Some(Recording::start(self.studio.kit(), take, &self.settings.folder));
            }
            Err(why) => self.notice(why),
        }
    }

    pub(super) fn go_live(&mut self) {
        let backend = self.devices.backend_now();
        let on: Vec<_> = self.settings.destinations.iter().filter(|d| d.on).map(|d| goal(&self.settings, &self.accounts, d, self.project.canvas, &backend)).collect();
        if on.is_empty() {
            self.notice(if self.settings.destinations.is_empty() { "Add where you stream to first: a platform, with your account or your stream key." } else { "Switch on where to stream to first, in the dock Platforms." });
            if self.settings.destinations.is_empty() {
                self.stream_settings();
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
            goals.iter().for_each(|goal| self.log.say(&format!("Stream to {}: {}", self.name_of(goal.id), how(&goal.encoding))));
            self.paces.clear();
            self.broadcast = Some(Broadcast::start(self.studio.kit(), goals));
            if self.prefs.record_streams && self.recording.is_none() {
                self.record();
            }
            if self.prefs.replay_streams && self.settings.replay.on && self.replay.is_none() {
                self.start_replay();
            }
        }
    }

    /// With a delay, viewers see the rest of it first. Asked for again, it ends at once.
    pub(super) fn leave_stream(&mut self) {
        match &mut self.broadcast {
            Some(broadcast) if broadcast.leaving.is_none() && !broadcast.delay().is_zero() => broadcast.leave(),
            _ => self.end_stream(),
        }
    }

    pub(super) fn end_stream(&mut self) {
        if let Some(broadcast) = self.broadcast.take() {
            // It says goodbye to the platforms, which takes a moment.
            self.ending.push(std::thread::spawn(move || {
                drop(broadcast);
                Vec::new()
            }));
            if self.prefs.replay_streams && !self.prefs.keep_replay {
                self.stop_replay();
            }
            if self.prefs.record_streams && !self.prefs.keep_recording {
                self.recording.iter().for_each(Recording::stop);
            }
        }
    }

    /// Takes away what has ended by itself, and says why.
    pub(super) fn watch_outputs(&mut self) {
        self.count();
        self.log_outputs();
        for one in self.ending.extract_if(.., |e| e.is_finished()).collect::<Vec<_>>() {
            self.heard(one.join().unwrap_or_default());
        }
        self.watch_replay();
        self.watch_timers();
        if let Some(recording) = &self.recording {
            let status = recording.status.lock().unwrap().clone();
            if status.phase == Phase::Off {
                if status.since.is_some() {
                    self.said = format!("Recording saved to {}", recording.file().display());
                }
                self.recording = None;
                if let Some(why) = status.trouble {
                    self.notice(why);
                }
            }
        }
        let Some(broadcast) = &self.broadcast else { return };
        let plugin = &self.prefs.live_delay;
        broadcast.keep(if plugin.on { plugin.long() } else { Duration::ZERO });
        let mut ended = Vec::new();
        let all: Vec<(u64, Status)> = broadcast.channels.iter().map(|c| (c.id, c.status.lock().unwrap().clone())).collect();
        self.paces.retain(|id, _| all.iter().any(|(one, _)| one == id));
        for channel in &broadcast.channels {
            let mut status = channel.status.lock().unwrap();
            let pace = self.paces.entry(channel.id).or_insert_with(|| Pace::new(&status));
            let passed = pace.at.elapsed();
            if passed >= Duration::from_secs(1) {
                *pace = pace.next(&status, passed);
                status.behind = Duration::ZERO;
            }
        }
        for (id, status) in &all {
            let Some(why) = status.trouble.as_ref().filter(|_| status.phase == Phase::Off) else { continue };
            // Said once.
            broadcast.channels.iter().filter(|c| c.id == *id).for_each(|c| c.status.lock().unwrap().trouble = None);
            let title = self.name_of(*id);
            ended.push(format!("{title}: {why}"));
        }
        ended.into_iter().for_each(|why| self.notice(why));
        if all.iter().all(|(_, s)| s.phase == Phase::Off) {
            self.end_stream();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_as_good_as_what_it_takes() {
        let long_ago = Instant::now().checked_sub(Duration::from_secs(60));
        let mut status = Status { phase: Phase::On, since: long_ago, bytes: 1_000_000, sent: 600, ..Default::default() };
        let mut pace = Pace::new(&Status::default()).next(&status, Duration::from_secs(1));
        assert_eq!((pace.rate, Line::of(&status, Some(&pace))), (8.0, Line::Good));

        let mut after = |change: fn(&mut Status)| {
            change(&mut status);
            pace = pace.next(&status, Duration::from_secs(1));
            Line::of(&status, Some(&pace))
        };
        assert_eq!(after(|s| (s.bytes, s.behind) = (s.bytes + 1000, Duration::from_millis(700))), Line::Slow);
        assert_eq!(after(|s| (s.bytes, s.behind) = (s.bytes + 1000, Duration::from_millis(2000))), Line::Bad);
        assert_eq!(after(|s| (s.bytes, s.behind) = (s.bytes + 1000, Duration::ZERO)), Line::Good);
        assert_eq!(after(|_| {}), Line::Bad, "nothing gets through");
        assert_eq!(after(|s| (s.bytes, s.lost) = (s.bytes + 1000, 5)), Line::Bad, "pictures are left out");
        assert_eq!(after(|s| s.bytes += 1000), Line::Bad, "that was just now");
        assert_eq!(after(|s| (s.phase, s.lost) = (Phase::Again, 5)), Line::Bad);
        assert_eq!(after(|s| s.phase = Phase::Starting), Line::None);
        assert_eq!(after(|s| (s.phase, s.since) = (Phase::On, Some(Instant::now()))), Line::Good, "it has only just begun");
    }
}
