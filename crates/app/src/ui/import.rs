//! Scenes from elsewhere: those of RustyObs and of OBS, and overlay packs.

use std::path::{Path, PathBuf};

use egui::{ScrollArea, Ui};
use rusty_core::import::{self, Here, Notes};
use rusty_core::project::{Project, Size, Source};
use rusty_win::{desk, draw, player, secret, webcam};

use super::dialogs::{answers, modal};
use super::{Desk, quiet};
use crate::library::{self, Shelf};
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

/// Where OBS keeps its scene collections.
pub(super) fn of_obs() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("obs-studio").join("basic").join("scenes")
}

/// The scene collections in a folder of OBS.
fn collections(folder: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    let mut all: Vec<PathBuf> = files.filter(|f| f.extension().is_some_and(|e| e == "json")).collect();
    all.sort();
    all
}

/// What came with a scene collection that the user should know about.
#[derive(Debug)]
pub(super) struct Told {
    name: String,
    notes: Notes,
}

impl Desk {
    /// Those that OBS has on this computer, if there are any.
    pub(super) fn obs_menu(&mut self, ui: &mut Ui) {
        let all = collections(&self.obs);
        ui.add_enabled_ui(!all.is_empty(), |ui| {
            ui.menu_button("Import from OBS", |ui| {
                for file in all {
                    let name = file.file_stem().unwrap_or_default().to_string_lossy();
                    if ui.button(name).clicked() {
                        self.import_scenes(&file);
                    }
                }
            })
        })
        .response
        .on_disabled_hover_text("There is no OBS with scenes on this computer.");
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
            return self.notice(format!("{} holds no scenes of RustyObs or OBS.", file.display()));
        };
        let name = library::clean(&name).or_else(|| library::clean(&stem())).unwrap_or_else(|| library::FIRST.into());
        let name = Shelf::Scenes.free(self.saver.home(), &name, self.name_on(Shelf::Scenes));
        self.saver.write(Shelf::Scenes.file(self.saver.home(), &name), &project);
        self.switch(Shelf::Scenes, name.clone());
        if !notes.is_empty() {
            self.dialogs.told = Some(Told { name, notes });
        }
    }

    pub(super) fn show_told(&mut self, ui: &mut Ui) {
        let Some(told) = &self.dialogs.told else { return };
        let mut close = false;
        close |= modal(ui, "Scenes Imported", 560.0, |ui| {
            ui.label(format!("\"{}\" is a scene collection of its own now. A few things are different:", told.name));
            ui.add_space(6.0);
            ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (about, all) in &told.notes {
                    ui.label(about.title());
                    ui.indent(about.title(), |ui| all.iter().for_each(|one| _ = ui.label(quiet(one))));
                    ui.add_space(8.0);
                }
            });
            close = answers(ui, true, &["Close"]).is_some();
        });
        if close {
            self.dialogs.told = None;
        }
    }
}
