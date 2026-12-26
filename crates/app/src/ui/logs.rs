//! What the window writes into the log, and the window that shows a log or the report of a crash.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Button, Label, RichText, ScrollArea, Ui};
use umbercast_core::Quality;
use umbercast_win::ask;
use umbercast_win::encode::Settings as Encoding;

use super::Desk;
use super::dialogs::{answers, modal};
use crate::log::end_of;
use crate::reel::{Phase, Status};

/// How much of a file is shown: its end, in bytes.
const SHOWN: usize = 100_000;

/// How everything was when it was written down last. Only what is different is written.
#[derive(Default)]
pub(super) struct Written {
    outputs: BTreeMap<u64, (String, Status)>,
    troubles: BTreeMap<String, String>,
}

pub(super) struct Reading {
    title: &'static str,
    file: PathBuf,
    text: String,
}

/// What is asked of an encoder.
pub(super) fn how(it: &Encoding) -> String {
    let quality = match it.quality {
        Quality::Steady(bits) => format!("{} kbit/s", bits / 1000),
        Quality::Picture(good) => format!("quality {good}"),
    };
    format!("{}, {} × {}, {} fps, {quality}", it.codec.name(), it.size.0, it.size.1, it.fps)
}

fn outcome(it: &Status) -> String {
    let done = match it.phase {
        Phase::Starting => "begins".into(),
        Phase::On => it.less.map_or("runs".into(), |rate| format!("runs with {} kbit/s, as the connection is too slow for more", rate / 1000)),
        Phase::Again => "lost, and tried again".into(),
        Phase::Stopping => "ends".into(),
        Phase::Off => format!("ended after {} s with {} MB, {} pictures are missing", it.long().as_secs(), it.bytes / 1_000_000, it.lost),
    };
    it.trouble.as_ref().map_or(done.clone(), |why| format!("{done}: {why}"))
}

impl Desk {
    /// Writes down what began, ended or went wrong with a recording or a stream.
    pub(super) fn log_outputs(&mut self) {
        let streams = self.broadcast.iter().flat_map(|b| &b.channels).map(|c| (c.id, format!("Stream to {}", self.name_of(c.id)), &c.status));
        let recording = self.recording.iter().map(|r| (u64::MAX, "Recording".into(), &r.status));
        let replay = self.replay.iter().map(|r| (u64::MAX - 1, "Replay buffer".into(), &r.status));
        let mut now: BTreeMap<u64, (String, Status)> = streams.chain(recording).chain(replay).map(|(id, name, status)| (id, (name, status.lock().unwrap().clone()))).collect();
        for (id, (name, was)) in &self.written.outputs {
            // The user ended it, and it is not here any more.
            now.entry(*id).or_insert_with(|| (name.clone(), Status { phase: Phase::Off, trouble: None, ..was.clone() }));
        }
        let mut runs = false;
        for (id, (name, status)) in &now {
            let was = self.written.outputs.get(id).map(|(_, was)| was);
            let other = was.map_or((Phase::Off, false), |was| (was.phase, was.less.is_some())) != (status.phase, status.less.is_some()) || status.trouble.is_some() && was.is_none_or(|was| was.trouble != status.trouble);
            if other {
                self.log.say(&format!("{name}: {}", outcome(status)));
                runs |= status.phase == Phase::On;
            }
        }
        if runs {
            // Another one than was wanted, if that did not take the job.
            let names: Vec<String> = self.studio.shared.outputs.lock().unwrap().iter().map(|one| one.encoder.name.clone()).collect();
            self.log.say(&format!("Encoders at work: {}", names.join(", ")));
        }
        now.retain(|_, (_, status)| status.phase != Phase::Off || status.trouble.is_some());
        self.written.outputs = now;
    }

    /// Finds out how the sources, the chats and the graphics card are, and writes down what is different.
    pub(super) fn watch_troubles(&mut self) {
        if self.troubles.0.elapsed() <= Duration::from_millis(500) {
            return;
        }
        self.troubles = (Instant::now(), self.studio.troubles());
        let sources = self.troubles.1.iter().filter_map(|(id, why)| Some((self.project.input(*id)?.name.clone(), why.clone())));
        let mut now: BTreeMap<String, String> = sources.filter(|(_, why)| !why.is_empty()).collect();
        now.extend(self.chat.said().troubles.iter().map(|(platform, why)| (format!("Chat of {}", platform.name()), why.clone())));
        now.extend(self.view.trouble.iter().map(|why| ("Picture".into(), why.clone())));
        for (name, why) in &now {
            if self.written.troubles.get(name) != Some(why) {
                self.log.say(&format!("{name}: {why}"));
            }
        }
        for name in self.written.troubles.keys().filter(|name| !now.contains_key(*name)) {
            self.log.say(&format!("{name}: nothing is wrong any more"));
        }
        self.written.troubles = now;
    }

    pub(super) fn log_menus(&mut self, ui: &mut Ui) {
        ui.menu_button("Log Files", |ui| {
            if ui.button("Show Log Files").clicked() {
                ask::open_folder(&self.log.folder);
            }
            if ui.button("View Current Log").clicked() {
                self.read("Current Log", self.log.file.clone());
            }
            self.read_button(ui, "View Previous Log", "Previous Log", self.log.before());
        });
        ui.menu_button("Crash Reports", |ui| {
            if ui.button("Show Crash Reports").clicked() {
                ask::open_folder(&self.log.crashes);
            }
            self.read_button(ui, "View Last Crash Report", "Last Crash Report", self.log.last_crash());
        });
    }

    fn read_button(&mut self, ui: &mut Ui, name: &str, title: &'static str, file: Option<PathBuf>) {
        if ui.add_enabled(file.is_some(), Button::new(name)).on_disabled_hover_text("There is none.").clicked() {
            file.into_iter().for_each(|file| self.read(title, file));
        }
    }

    fn read(&mut self, title: &'static str, file: PathBuf) {
        self.dialogs.log = Some(Reading { title, text: end_of(&file, SHOWN), file });
    }

    pub(super) fn log_dialog(&mut self, ui: &mut Ui) {
        let Some(log) = &self.dialogs.log else { return };
        let mut pressed = None;
        let escape = modal(ui, log.title, 720.0, |ui| {
            // What happened last is at the end of a log, and at the beginning of a report.
            let last = log.file.starts_with(&self.log.folder);
            ScrollArea::both().max_height(420.0).auto_shrink(false).stick_to_bottom(last).show(ui, |ui| ui.add(Label::new(RichText::new(&log.text).monospace()).extend().selectable(true)));
            pressed = answers(ui, true, &["Close", "Copy", "Open Folder"]);
        });
        match pressed {
            Some(1) => ui.copy_text(log.text.clone()),
            Some(2) => log.file.parent().into_iter().for_each(ask::open_folder),
            Some(_) => self.dialogs.log = None,
            None if escape => self.dialogs.log = None,
            None => {}
        }
    }
}
