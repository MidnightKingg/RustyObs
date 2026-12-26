//! Tells of a newer Umbercast, and brings it here.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::Duration;

use egui::Ui;

use super::dialogs::{answers, modal};
use super::{Desk, quiet};
use crate::update::{self, Line, Release};

pub(super) type Found = Receiver<Result<Option<Release>, String>>;

const NOT_NOW: &str = "Not while something is streamed or recorded.";

/// What the dialog is at.
pub(super) enum Update {
    Looks(Found),
    /// There is a newer one, with what went wrong when it was fetched.
    There(Release, Option<String>),
    Comes(Release, Arc<AtomicUsize>, Receiver<Result<PathBuf, String>>),
    Says(String),
}

impl Desk {
    /// Looks whether there is a newer version. If nobody `asked`, only a newer one is told of.
    pub fn look_for_update(&mut self, asked: bool) {
        let (tell, found) = channel();
        let web = self.accounts.web();
        thread::spawn(move || _ = tell.send(update::newest(&*web)));
        if asked { self.dialogs.update = Some(Update::Looks(found)) } else { self.newer = Some(found) }
    }

    /// What was looked for without being asked: not in the way of another dialog, nor of a stream.
    fn follow_update(&mut self) {
        let Some(found) = &self.newer else { return };
        if self.busy() || self.dialogs.in_front() {
            return;
        }
        match found.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(Some(new))) if new.version != self.prefs.skipped => self.dialogs.update = Some(Update::There(new, None)),
            _ => {}
        }
        self.newer = None;
    }

    pub(super) fn show_update(&mut self, ui: &mut Ui) {
        self.follow_update();
        let Some(at) = self.dialogs.update.take() else { return };
        self.dialogs.update = match at {
            Update::Looks(found) => match found.try_recv() {
                Ok(Ok(Some(new))) => Some(Update::There(new, None)),
                Ok(Ok(None)) => Some(Update::Says(concat!("Umbercast ", env!("CARGO_PKG_VERSION"), " is the newest version.").into())),
                Ok(Err(why)) => Some(Update::Says(why)),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(100));
                    let mut left = false;
                    left |= modal(ui, "Check for Updates", 380.0, |ui| {
                        ui.label("Asking GitHub for the newest version…");
                        left = answers(ui, true, &["Cancel"]).is_some();
                    });
                    (!left).then_some(Update::Looks(found))
                }
            },
            Update::Says(text) => {
                let mut left = false;
                left |= modal(ui, "Check for Updates", 380.0, |ui| {
                    ui.label(&text);
                    left = answers(ui, true, &["Close"]).is_some();
                });
                (!left).then_some(Update::Says(text))
            }
            Update::There(new, wrong) => self.offer(ui, new, wrong),
            Update::Comes(new, got, done) => match done.try_recv() {
                // A program that controls this one may have begun something in the meantime.
                Ok(Ok(_)) if self.busy() => Some(Update::There(new, Some(NOT_NOW.into()))),
                Ok(Ok(setup)) => match (self.start_update)(setup) {
                    Ok(()) => {
                        self.close();
                        None
                    }
                    Err(e) => Some(Update::There(new, Some(format!("The setup does not start: {e}")))),
                },
                Ok(Err(why)) => Some(Update::There(new, Some(why))),
                Err(TryRecvError::Disconnected) => Some(Update::There(new, None)),
                Err(TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(100));
                    let mut left = false;
                    left |= modal(ui, "Updating Umbercast", 380.0, |ui| {
                        ui.label(format!("Fetching version {}. Umbercast closes and opens again when it is here.", new.version));
                        ui.add_space(4.0);
                        ui.add(egui::ProgressBar::new(got.load(Ordering::Relaxed) as f32 / 100.0).show_percentage());
                        left = answers(ui, true, &["Cancel"]).is_some();
                    });
                    // What still comes then goes nowhere.
                    (!left).then_some(Update::Comes(new, got, done))
                }
            },
        };
    }

    fn offer(&mut self, ui: &mut Ui, new: Release, wrong: Option<String>) -> Option<Update> {
        let here = new.fits() && (self.installed)();
        let mut answer = None;
        let left = modal(ui, "A New Version of Umbercast", 460.0, |ui| {
            ui.label(format!("Umbercast {} is ready for you. You have {}.", new.version, env!("CARGO_PKG_VERSION")));
            ui.add_space(8.0);
            super::settings::heading(ui, "What's New");
            egui::Frame::NONE.fill(crate::look::tone().sunk).corner_radius(crate::look::corners()).inner_margin(10).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (version, notes) in &new.news {
                        news(ui, (new.news.len() > 1).then_some(version), notes);
                    }
                });
            });
            ui.add_space(4.0);
            if !here {
                ui.label(quiet(if cfg!(windows) { "This Umbercast was not installed by its setup, so you get the new one from its page." } else { "You get the new one from its page." }));
            }
            if let Some(why) = &wrong {
                ui.colored_label(crate::look::tone().warn, why);
            }
            answer = answers(ui, true, &[if here { "Update Now" } else { "Open the Page" }, "Skip This Version", "Later"]);
        });
        match answer {
            Some(0) if !here => self.accounts.browse(&new.page),
            Some(0) if self.busy() => return Some(Update::There(new, Some(NOT_NOW.into()))),
            Some(0) => {
                let (tell, done) = channel();
                let (web, one, got) = (self.accounts.web(), new.clone(), Arc::new(AtomicUsize::new(0)));
                let far = got.clone();
                thread::spawn(move || _ = tell.send(one.fetch(&*web, &far)));
                return Some(Update::Comes(new, got, done));
            }
            Some(1) => {
                self.prefs.skipped = new.version;
            }
            None if !left => return Some(Update::There(new, wrong)),
            _ => {}
        }
        None
    }
}

/// What is new in a version, under its name if there are several.
fn news(ui: &mut Ui, version: Option<&String>, notes: &str) {
    if let Some(version) = version {
        super::settings::heading(ui, &format!("Version {version}"));
    }
    let lines = update::lines(notes);
    if lines.is_empty() {
        ui.label(quiet("Nothing was written about this version."));
    }
    for line in lines {
        match line {
            Line::Heading(text) => _ = ui.label(egui::RichText::new(text).font(crate::look::strong(13.0))),
            Line::Text(text) => _ = ui.label(text),
            Line::Point(text) => _ = ui.horizontal_top(|ui| {
                ui.label("•");
                ui.add(egui::Label::new(text).wrap());
            }),
        }
    }
    ui.add_space(6.0);
}
