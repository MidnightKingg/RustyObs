//! The virtual camera: its button, and what it shows.

use egui::{ComboBox, Ui};
use umbercast_win::camera::{self, Camera};
use umbercast_win::say;

use super::dialogs::{answers, modal};
use super::sources::field;
use super::{Desk, quiet};
use crate::stage::Shows;

impl Desk {
    pub fn camera_on(&self) -> bool {
        self.studio.shared.camera.lock().unwrap().is_some()
    }

    pub(super) fn start_camera(&mut self) {
        if self.camera_comes.is_some() {
            return;
        }
        self.camera_comes = (self.prepare_camera)();
        if self.camera_comes.is_some() {
            self.said = "Your system asks you for the virtual camera".into();
        } else {
            self.turn_camera_on(false);
        }
    }

    /// `added`: the system has it only since now.
    fn turn_camera_on(&mut self, added: bool) {
        let made = (self.open_camera)(&self.studio.gpu);
        match made {
            Ok((camera, new)) => {
                self.said = if camera.name() == camera::NAME { "The virtual camera is on".into() } else { format!("The virtual camera is on, as \"{}\"", camera.name()) };
                *self.studio.shared.camera.lock().unwrap() = Some((self.prefs.camera, camera));
                if new || added {
                    self.notice(format!("Other programs can now choose \"{}\" as their camera. One that is open already has to be restarted first.", camera::NAME));
                }
            }
            Err(why) => self.notice(why),
        }
    }

    pub(super) fn stop_camera(&mut self) {
        *self.studio.shared.camera.lock().unwrap() = None;
    }

    /// Never shows something else instead of what is gone: nobody may have chosen to show that.
    pub(super) fn camera_lost(&mut self) {
        self.prefs.camera = Shows::Program;
        if self.camera_on() {
            self.stop_camera();
            self.notice("The virtual camera was turned off: what it showed is not there any more.");
        }
    }

    pub(super) fn follow_camera(&mut self) {
        if let Some(done) = self.camera_comes.take_if(|job| job.is_finished()) {
            match done.join() {
                Ok(Ok(())) => self.turn_camera_on(true),
                Ok(Err(why)) => self.notice(why),
                Err(_) => {}
            }
        }
        let trouble = self.studio.shared.camera.lock().unwrap().as_ref().and_then(|(_, camera)| camera.trouble());
        if let Some(why) = trouble {
            self.stop_camera();
            self.notice(why);
        }
        if !self.prefs.camera.is_in(&self.project) {
            self.camera_lost();
        }
        if let Some((shows, _)) = &mut *self.studio.shared.camera.lock().unwrap() {
            *shows = self.prefs.camera;
        }
    }

    pub(super) fn camera_dialog(&mut self, ui: &mut Ui) {
        if !self.dialogs.camera {
            return;
        }
        let mut open = true;
        let project = &self.project;
        let scenes: Vec<(Shows, &str)> = project.scenes.iter().map(|s| (Shows::Scene(s.id), s.name.as_str())).collect();
        let sources: Vec<(Shows, &str)> = project.inputs.iter().map(|i| (Shows::Source(i.id), i.name.as_str())).filter(|(shows, _)| shows.is_in(project)).collect();
        let mut shows = self.prefs.camera;
        let called = self.studio.shared.camera.lock().unwrap().as_ref().map(|(_, camera)| camera.name().to_owned());
        let (on, mut remove) = (called.is_some(), false);
        let escape = modal(ui, "Virtual Camera", 440.0, |ui| {
            let kinds = [("Program", Some(Shows::Program)), ("Preview", Some(Shows::Preview)), ("Scene", scenes.first().map(|s| s.0)), ("Source", sources.first().map(|s| s.0))];
            let of = |shows: Shows| kinds.iter().find(|k| k.1.is_some_and(|k| std::mem::discriminant(&k) == std::mem::discriminant(&shows))).map_or("", |k| k.0);
            field(ui, "Output Type", |ui| {
                ComboBox::from_id_salt("camera-type").width(ui.available_width()).selected_text(of(shows)).show_ui(ui, |ui| {
                    for (name, first) in kinds {
                        let Some(first) = first else { continue };
                        if ui.selectable_label(of(shows) == name, name).clicked() && of(shows) != name {
                            shows = first;
                        }
                    }
                })
                .response
            });
            let list = match shows {
                Shows::Scene(_) => &scenes,
                Shows::Source(_) => &sources,
                _ => &Vec::new(),
            };
            if !list.is_empty() {
                let mine = list.iter().find(|(one, _)| *one == shows).map_or("", |l| l.1);
                field(ui, "Output Selection", |ui| {
                    ComboBox::from_id_salt("camera-of").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
                        for (one, name) in list {
                            ui.selectable_value(&mut shows, *one, *name);
                        }
                    })
                    .response
                });
            }
            ui.add_space(4.0);
            ui.label(quiet(format!("Programs for video calls find it as \"{}\". Its picture stays on this computer: only programs that you run can read it, and only while it is on.", called.as_deref().unwrap_or(camera::NAME))));
            if !on && camera::installed() {
                ui.add_space(4.0);
                remove = ui.button("Remove the Camera from Windows").clicked();
            }
            open = answers(ui, true, &["Close"]).is_none();
        });
        self.prefs.camera = shows;
        if remove {
            match camera::remove() {
                Ok(()) => self.said = "The virtual camera is removed from Windows".into(),
                Err(e) => self.notice(format!("The virtual camera cannot be removed: {}.", say(&e))),
            }
        }
        self.dialogs.camera = open && !escape;
    }
}

/// How the camera is turned on. Tests have a way of their own, which leaves Windows as it is.
pub(super) type OpenCamera = fn(&umbercast_win::gpu::Gpu) -> Result<(Camera, bool), String>;

/// What the system has to do before that, for as long as it does it.
pub(super) type Coming = std::thread::JoinHandle<Result<(), String>>;
