//! What comes from elsewhere: scenes of Umbercast and of OBS, overlay packs, and a whole OBS with all its settings.

use std::path::{Path, PathBuf};

use egui::{Label, RichText, ScrollArea, Ui};
use umbercast_core::import::{self, Here, Notes};
use umbercast_core::project::{Pick, Project, Size, Source};
use umbercast_win::secret::{self, KEEPER};
use umbercast_win::{desk, draw, player, webcam};
use serde::Serialize;

use super::dialogs::{answers, modal};
use super::{Desk, Purpose, quiet};
use crate::library::{self, Shelf};
use crate::look::strong;
use crate::obs::{self, Found};
use crate::sources;

/// What this computer knows of what is in an import.
struct Computer;

impl Here for Computer {
    fn seal(&self, address: &str) -> Option<String> {
        secret::seal(address)
    }

    fn size(&self, source: &Source) -> Option<Size> {
        match source {
            Source::Picture { file } => draw::picture_size(file).ok(),
            Source::Text(text) => draw::text_size(&sources::read(text)).ok(),
            Source::Browser(page) => Some(page.size),
            Source::Display { device, .. } => desk::displays().into_iter().find(|d| d.device == *device).map(|d| d.size),
            Source::Window { program, title, .. } => desk::window_size(program, title),
            Source::Game(game) if game.pick == Pick::Window => desk::window_size(&game.program, &game.title),
            source => player::size(source),
        }
    }

    fn letters(&self, font: &str) -> Option<f32> {
        draw::letters_of(font)
    }

    fn display(&self, called: &str) -> Option<String> {
        desk::display_called(called)
    }

    fn webcam(&self, called: &str) -> Option<String> {
        webcam::called(called)
    }
}

/// What the user should know about what was imported.
#[derive(Debug)]
pub(super) struct Told {
    title: &'static str,
    /// What there is now.
    done: String,
    /// What is different, by where that is.
    notes: Vec<(String, Notes)>,
}

/// An OBS while the user chooses what of it comes along.
pub(super) struct Moving {
    folder: PathBuf,
    found: Found,
    program: bool,
    keys: bool,
}

/// Scenes from a file that open something, until the user says that they are wanted.
pub(super) struct Arrival {
    name: String,
    project: Project,
    notes: Notes,
    opens: Vec<String>,
}

/// What these scenes open that can know something about the user, or tell somebody.
fn opens(project: &Project) -> Vec<String> {
    let count = |is: fn(&Source) -> bool| project.inputs.iter().filter(|i| is(&i.source)).count();
    let all = [
        (count(|s| matches!(s, Source::Browser(_))), "web page"),
        (count(|s| matches!(s, Source::Webcam { .. })), "camera"),
        (count(|s| matches!(s, Source::Microphone { .. })), "microphone"),
        (count(|s| matches!(s, Source::Display { .. })), "picture of a whole display"),
        (count(|s| matches!(s, Source::Game(_))), "picture of a game"),
    ];
    let many = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {}s", one.replacen("picture", "pictures", 1).replace("of a ", "of ")) };
    all.into_iter().filter(|(n, _)| *n > 0).map(|(n, one)| many(n, one)).collect()
}

impl Desk {
    /// Looks for an OBS in a folder, and asks what of it is wanted.
    pub(super) fn look_for_obs(&mut self, folder: PathBuf) {
        let found = obs::look(&folder);
        let (program, keys) = self.dialogs.moving.as_ref().map_or((true, true), |m| (m.program, m.keys));
        self.dialogs.moving = Some(Moving { folder, found, program, keys });
    }

    pub(super) fn show_moving(&mut self, ui: &mut Ui) {
        let Some(mut moving) = self.dialogs.moving.take() else { return };
        let (mut from, mut answer) = (None, None);
        let left = modal(ui, "Import from OBS", 560.0, |ui| {
            let here = moving.folder == self.obs;
            if ui.radio(here, "The OBS on this computer").clicked() && !here {
                from = Some(true);
            }
            ui.horizontal(|ui| {
                if ui.radio(!here, "Another folder").clicked() && here || ui.button("Browse…").clicked() {
                    from = Some(false);
                }
            });
            if !here {
                ui.add(Label::new(quiet(moving.folder.display().to_string())).truncate());
                ui.label("Import it only if you trust who made it: its scenes can open web pages, your camera, your microphone and your displays at once.");
            }
            ui.add_space(6.0);
            let Moving { found, program, keys, .. } = &mut moving;
            if found.is_empty() {
                ui.label("There are no settings of OBS here. Their folder is usually called obs-studio. An OBS that was not installed has it in its own folder, in config.");
            }
            ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (title, all) in [("Profiles", &mut found.profiles), ("Scene Collections", &mut found.scenes)].into_iter().filter(|(_, all)| !all.is_empty()) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(title).font(strong(13.0)));
                        let every = all.iter().all(|one| one.wanted);
                        if all.len() > 1 && ui.small_button(if every { "None" } else { "All" }).clicked() {
                            all.iter_mut().for_each(|one| one.wanted = !every);
                        }
                    });
                    for one in all {
                        let name = if one.used { format!("{} (in use)", one.name) } else { one.name.clone() };
                        ui.checkbox(&mut one.wanted, name);
                    }
                    ui.add_space(6.0);
                }
            });
            if !found.profiles.is_empty() {
                ui.checkbox(keys, "Stream keys").on_hover_text("OBS keeps them in a file that every program can read. Here only you can use them, on this computer.");
                ui.indent("keys", |ui| ui.label(quiet(format!("{KEEPER} encrypts them at once."))));
            }
            if found.program.is_some() {
                ui.checkbox(program, "Settings of the program").on_hover_text("The preview, Studio Mode, what is asked before a stream, your browser docks, which are panels here, and the like. ");
                ui.indent("program", |ui| ui.label(quiet("They replace yours.")));
            }
            ui.add_space(4.0);
            ui.label(quiet("Profiles and scene collections are added to yours. Nothing is changed in OBS."));
            let some = found.profiles.iter().chain(&found.scenes).any(|one| one.wanted) || *program && found.program.is_some();
            answer = answers(ui, some, &["Import", "Cancel"]);
        });
        match (answer, from) {
            (Some(0), _) => self.import_obs(moving),
            (Some(_), _) => {}
            (_, Some(true)) => {
                self.dialogs.moving = Some(moving);
                self.look_for_obs(self.obs.clone());
            }
            (_, from) => {
                if from.is_some() {
                    self.ask(Purpose::Obs);
                }
                if !left {
                    self.dialogs.moving = Some(moving);
                }
            }
        }
    }

    /// Adds what was chosen of an OBS, and uses what OBS used.
    fn import_obs(&mut self, moving: Moving) {
        if let Err(why) = self.not_now() {
            return self.notice(why);
        }
        let Moving { folder, found, program, keys } = moving;
        let here = folder == self.obs;
        let (mut told, mut canvas) = (Vec::new(), self.project.canvas);
        let (mut profiles, mut scenes, mut decay) = (Vec::new(), Vec::new(), None);
        for one in &found.profiles {
            let mut notes = Notes::new();
            // Of the one in use, the canvas also counts if it is not wanted.
            let read = if one.wanted || one.used { obs::profile(&one.at, keys, &mut notes) } else { continue };
            let new = match read {
                Ok(new) => new,
                Err(why) => {
                    self.notice(why);
                    continue;
                }
            };
            if one.used || found.profiles.len() == 1 {
                (canvas, decay) = (new.canvas, Some(new.decay));
            }
            if one.wanted {
                let settings = if here { new.settings } else { new.settings.at_rest(&self.settings) };
                if !here {
                    notes.entry(import::About::Other).or_default().push("Its platforms are switched off, recordings go to your folder, and hotkeys that start something were left out: it is from another folder.".into());
                }
                match self.keep(Shelf::Profiles, &one.name, &settings) {
                    Ok(name) => profiles.push((name, one.used)),
                    Err(why) => {
                        self.notice(why);
                        continue;
                    }
                }
                told.push((format!("Profile {}", one.name), notes));
            }
        }
        for one in found.scenes.iter().filter(|one| one.wanted) {
            let read = std::fs::read(&one.at).ok().and_then(|bytes| import::read(&one.at, &bytes, canvas, &Computer));
            let Some(new) = read else {
                self.notice(format!("{} holds no scenes of OBS.", one.at.display()));
                continue;
            };
            match self.keep(Shelf::Scenes, &one.name, &new.project) {
                Ok(name) => scenes.push((name, one.used)),
                Err(why) => {
                    self.notice(why);
                    continue;
                }
            }
            told.push((format!("Scene Collection {}", one.name), new.notes));
        }
        let many = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let mut done: Vec<String> = [(profiles.len(), "profile"), (scenes.len(), "scene collection")].into_iter().filter(|(n, _)| *n > 0).map(|(n, one)| many(n, one)).collect();
        for (shelf, new) in [(Shelf::Profiles, profiles), (Shelf::Scenes, scenes)] {
            if let Some((name, _)) = new.iter().find(|(_, used)| *used).or(new.first()) {
                self.switch(shelf, name.clone());
            }
        }
        if let Some(ini) = found.program.filter(|_| program) {
            obs::program(&ini, &mut self.prefs);
            self.prefs.decay = decay.unwrap_or(self.prefs.decay);
            done.push("the settings of the program".into());
        }
        told.retain(|(_, notes)| !notes.is_empty());
        self.dialogs.told = Some(Told { title: "Imported from OBS", done: format!("{} came along.", done.join(", ")), notes: told });
    }

    /// Writes one that came from elsewhere, beside those there are, and says what it is called now.
    pub(super) fn keep(&self, shelf: Shelf, name: &str, what: &impl Serialize) -> Result<String, String> {
        let name = library::clean(name).unwrap_or_else(|| library::FIRST.into());
        let name = shelf.free(self.saver.home(), &name, self.name_on(shelf));
        self.saver.write_new(&shelf.file(self.saver.home(), &name), what).map(|()| name)
    }

    /// Adds the scenes of a file as a new scene collection, and uses it. Those there are stay as they are.
    pub(super) fn import_scenes(&mut self, file: &Path) {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) => return self.notice(format!("{} cannot be read: {e}", file.display())),
        };
        let stem = || file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let own = |mut project: Project| {
            let notes = import::stay_here(&mut project);
            (stem(), project, notes)
        };
        let read = Project::parse(&bytes).map(own).or_else(|| import::read(file, &bytes, self.project.canvas, &Computer).map(|i| (i.name, i.project, i.notes)));
        let Some((name, project, notes)) = read else {
            return self.notice(format!("{} holds no scenes of Umbercast or OBS.", file.display()));
        };
        let new = Arrival { name: library::clean(&name).unwrap_or_else(stem), opens: opens(&project), project, notes };
        if new.opens.is_empty() { self.arrived(new) } else { self.dialogs.arrival = Some(new) }
    }

    pub(super) fn show_arrival(&mut self, ui: &mut Ui) {
        let Some(new) = self.dialogs.arrival.take() else { return };
        let mut answer = None;
        let left = modal(ui, "Import These Scenes?", 440.0, |ui| {
            ui.label(format!("\"{}\" has {}. Umbercast opens them as soon as it uses these scenes.", new.name, new.opens.join(", ")));
            ui.add_space(4.0);
            ui.label("Import it only if you trust who made it.");
            answer = answers(ui, true, &["Import", "Cancel"]);
        });
        match answer {
            Some(0) => match self.not_now() {
                Ok(()) => self.arrived(new),
                Err(why) => self.notice(why),
            },
            None if !left => self.dialogs.arrival = Some(new),
            _ => {}
        }
    }

    fn arrived(&mut self, Arrival { name, project, notes, .. }: Arrival) {
        let name = match self.keep(Shelf::Scenes, &name, &project) {
            Ok(name) => name,
            Err(why) => return self.notice(why),
        };
        self.switch(Shelf::Scenes, name.clone());
        if !notes.is_empty() {
            self.dialogs.told = Some(Told { title: "Scenes Imported", done: format!("\"{name}\" is a scene collection of its own now."), notes: vec![(name, notes)] });
        }
    }

    pub(super) fn show_told(&mut self, ui: &mut Ui) {
        let Some(Told { title, done, notes }) = &self.dialogs.told else { return };
        let mut close = false;
        close |= modal(ui, title, 560.0, |ui| {
            ui.label(format!("{done}{}", if notes.is_empty() { "" } else { " A few things are different:" }));
            ui.add_space(6.0);
            ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (of, notes) in notes {
                    // Only one needs no title.
                    if *title == "Imported from OBS" {
                        ui.label(RichText::new(of).font(strong(13.0)));
                    }
                    for (about, all) in notes {
                        ui.label(about.title());
                        ui.indent((of, about.title()), |ui| all.iter().for_each(|one| _ = ui.label(quiet(one))));
                        ui.add_space(8.0);
                    }
                }
            });
            close = answers(ui, true, &["Close"]).is_some();
        });
        if close {
            self.dialogs.told = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// Reads the OBS of this computer without its stream keys, and says only how much there is: the rest is the
    /// user's own. Nothing is opened.
    #[test]
    #[ignore = "needs an OBS"]
    fn the_obs_of_this_computer_can_be_read() {
        let begun = Instant::now();
        let found = obs::look(&obs::installed());
        println!("{} profiles, {} scene collections, program: {}, after {:?}", found.profiles.len(), found.scenes.len(), found.program.is_some(), begun.elapsed());
        println!("in use: {} and {}", found.profiles.iter().filter(|p| p.used).count(), found.scenes.iter().filter(|s| s.used).count());
        let tell = |notes: &Notes| {
            for (about, all) in notes {
                // What OBS calls the kind of something, which stands at the end.
                let kinds: Vec<&str> = all.iter().filter(|_| *about == import::About::Unknown).map(|one| one.rsplit(['(', ' ']).next().unwrap_or_default().trim_end_matches(')')).collect();
                println!("    {about:?}: {} {kinds:?}", all.len());
            }
        };
        for one in &found.profiles {
            let mut notes = Notes::new();
            let new = obs::profile(&one.at, false, &mut notes).unwrap();
            assert!(new.settings.destinations.iter().all(|d| d.sealed.is_empty()));
            let s = &new.settings;
            println!("profile: {:?} at {}, stream {:?} {}, recording {:?} {:?} (as the stream: {}), {} hotkeys, {} destinations", new.canvas, s.fps, s.stream.codec, s.stream.rate, s.record.codec, s.file, s.record_stream, s.hotkeys.len(), s.destinations.len());
            tell(&notes);
        }
        for one in &found.scenes {
            let begun = Instant::now();
            let new = import::read(&one.at, &std::fs::read(&one.at).unwrap(), (1920, 1080), &Computer).unwrap();
            println!("scenes: {}, sources {}, hotkeys {}, in {:?}", new.project.scenes.len(), new.project.inputs.len(), new.project.hotkeys.len(), begun.elapsed());
            tell(&new.notes);
        }
    }
}
