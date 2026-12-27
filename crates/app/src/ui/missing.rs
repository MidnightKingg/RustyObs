//! Files of the scenes that are not where they were, and how they are found again.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Weak};
use std::thread;

use egui::{RichText, ScrollArea, Ui, vec2};

use super::dialogs::{answers, modal};
use super::{Desk, Purpose, quiet};
use crate::look::{self, tone};

/// A file that is not there.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Lost {
    pub file: PathBuf,
    /// The names of what needs it.
    pub of: Vec<String>,
    /// What was found or chosen in its place.
    pub new: Option<PathBuf>,
}

/// The files that are not there.
pub(super) struct Missing {
    pub files: Vec<Lost>,
    /// The user looks at them. Until then a line at the bottom says that there are some.
    pub open: bool,
    search: Option<Search>,
    said: String,
}

/// Looks through a folder. Dropped, it stops.
struct Search {
    folder: PathBuf,
    found: Receiver<Vec<Option<PathBuf>>>,
    _wanted: Arc<()>,
}

/// Files that are looked for just now, and whether the user asked for that.
pub(super) type Check = (bool, Receiver<Vec<Lost>>);

impl Desk {
    /// Finds out which files of the scenes are not there. A drive that is asleep or away takes its time to say so.
    pub(super) fn look_for_missing(&mut self, asked: bool) {
        let mut files: Vec<Lost> = Vec::new();
        for (name, file) in self.project.files_mut().into_iter().filter(|(_, file)| !file.as_os_str().is_empty()) {
            match files.iter_mut().find(|lost| lost.file == *file) {
                Some(lost) if lost.of.iter().any(|n| n == name) => {}
                Some(lost) => lost.of.push(name.to_owned()),
                None => files.push(Lost { file: file.clone(), of: vec![name.to_owned()], new: None }),
            }
        }
        let (tell, answer) = channel();
        thread::spawn(move || {
            files.retain(|lost| !lost.file.exists());
            _ = tell.send(files);
        });
        (self.dialogs.missing, self.checking) = (None, Some((asked, answer)));
    }

    pub(super) fn watch_missing(&mut self) {
        if let Some((asked, answer)) = &self.checking
            && let Ok(files) = answer.try_recv()
        {
            if *asked || !files.is_empty() {
                self.dialogs.missing = Some(Missing { files, open: *asked, search: None, said: String::new() });
            }
            self.checking = None;
        }
        let Some(missing) = &mut self.dialogs.missing else { return };
        let Some(found) = missing.search.as_ref().and_then(|search| search.found.try_recv().ok()) else { return };
        missing.search = None;
        let count = found.iter().flatten().count();
        missing.files.iter_mut().zip(found).for_each(|(lost, found)| lost.new = lost.new.take().or(found));
        missing.said = match count {
            0 => "Nothing with these names is in this folder.".into(),
            1 => "1 file was found.".into(),
            _ => format!("{count} files were found."),
        };
    }

    /// The user chose one, or a folder to look through.
    pub(super) fn found_missing(&mut self, one: Option<usize>, path: PathBuf) {
        let Some(missing) = &mut self.dialogs.missing else { return };
        let Some(one) = one else {
            let (tell, found) = channel();
            let wanted = Arc::new(());
            let (folder, until) = (path.clone(), Arc::downgrade(&wanted));
            let files: Vec<PathBuf> = missing.files.iter().map(|lost| lost.file.clone()).collect();
            thread::spawn(move || _ = tell.send(search(folder, &files, &until)));
            missing.search = Some(Search { folder: path, found, _wanted: wanted });
            return;
        };
        missing.files.get_mut(one).into_iter().for_each(|lost| lost.new = Some(path.clone()));
    }

    pub(super) fn missing_dialog(&mut self, ui: &mut Ui) {
        let Some(mut missing) = self.dialogs.missing.take_if(|m| m.open) else { return };
        let (mut answer, mut ask) = (None, None);
        let left = modal(ui, "Missing Files", 640.0, |ui| {
            let Missing { files, search, said, .. } = &mut missing;
            if files.is_empty() {
                ui.label("All files of these scenes are where they should be.");
                answer = answers(ui, true, &["Close"]).map(|_| 1);
                return;
            }
            ui.label("These files are not where the scenes expect them. If they were moved together, search the folder that has them now.");
            ui.add_space(4.0);
            ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (n, lost) in files.iter().enumerate() {
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let name = parts(&lost.file).pop().unwrap_or_default();
                        let choose = ui.button("Choose…");
                        ui.ctx().accesskit_node_builder(choose.id, |node| node.set_label(format!("Choose {name}")));
                        if choose.clicked() {
                            ask = Some(Purpose::Lost(Some(n)));
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(RichText::new(format!("{name}, in {}", lost.of.join(", "))).font(look::strong(13.0))).truncate());
                            let (path, color) = lost.new.as_ref().map_or((&lost.file, tone().warn), |new| (new, tone().good));
                            ui.add(egui::Label::new(quiet(path.display().to_string()).color(color)).truncate());
                        });
                    });
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                match search {
                    Some(Search { folder, .. }) => {
                        let folder = folder.display().to_string();
                        if ui.button("Stop").clicked() {
                            *search = None;
                        }
                        ui.add(egui::Label::new(quiet(format!("Looking through {folder}"))).truncate());
                    }
                    None => {
                        if ui.button("Search a Folder…").clicked() {
                            ask = Some(Purpose::Lost(None));
                        }
                        ui.label(quiet(said.as_str()));
                    }
                }
            });
            answer = answers(ui, files.iter().any(|lost| lost.new.is_some()), &["Use These", "Close"]);
        });
        if answer == Some(0) {
            for (_, file) in self.project.files_mut() {
                if let Some(new) = missing.files.iter().find(|lost| lost.file == *file).and_then(|lost| lost.new.as_ref()) {
                    file.clone_from(new);
                }
            }
            // Perhaps there are some left.
            return self.look_for_missing(false);
        }
        if answer.is_none() && !left {
            self.dialogs.missing = Some(missing);
        }
        ask.into_iter().for_each(|purpose| self.ask(purpose));
    }
}

/// What a path is made of. One from another system has another sign between its parts.
fn parts(path: &Path) -> Vec<String> {
    path.to_string_lossy().split(['/', '\\']).map(str::to_owned).collect()
}

/// Finds each of `files` by its name in this folder and all that is in it. If there are several, it is the one whose folders are
/// called the same. Ends early once nobody holds `until`.
fn search(folder: PathBuf, files: &[PathBuf], until: &Weak<()>) -> Vec<Option<PathBuf>> {
    let small = |path: &Path| parts(path).into_iter().rev().map(|part| part.to_lowercase()).collect::<Vec<_>>();
    let wanted: Vec<Vec<String>> = files.iter().map(|file| small(file)).collect();
    let mut found: Vec<Option<(usize, PathBuf)>> = vec![None; files.len()];
    // What is less deep in it comes first.
    let mut folders = VecDeque::from([folder]);
    while let Some(folder) = folders.pop_front().filter(|_| until.strong_count() > 0) {
        // One that may not be read has nothing for us.
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            // A link can lead back to where it is: it is neither.
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                folders.push_back(entry.path());
            } else if kind.is_file() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                for (wanted, found) in wanted.iter().zip(&mut found).filter(|(wanted, _)| wanted[0] == name) {
                    let path = entry.path();
                    let same = small(&path).iter().zip(wanted).take_while(|(a, b)| a == b).count();
                    if found.as_ref().is_none_or(|(before, _)| same > *before) {
                        *found = Some((same, path));
                    }
                }
            }
        }
    }
    found.into_iter().map(|one| one.map(|(_, path)| path)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_found_by_its_name_and_the_folders_it_was_in() {
        let home = std::env::temp_dir().join(format!("umbercast-search-{}", std::process::id()));
        let put = |path: &str| {
            let path = home.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
            path
        };
        let (_, frame, alone) = (put("frame.png"), put("new/Cam/Frame.PNG"), put("new/deep/er/intro.webm"));
        put("new/chat/frame.png");
        std::fs::create_dir_all(home.join("gone.png")).unwrap();
        let wanted = Arc::new(());
        let files = [r"D:\Old\cam\frame.png", "/home/me/intro.webm", r"D:\Old\gone.png"].map(PathBuf::from);
        let found = search(home.clone(), &files, &Arc::downgrade(&wanted));
        assert_eq!(found, [Some(frame), Some(alone), None], "a folder with that name is no file");
        let until = Arc::downgrade(&wanted);
        drop(wanted);
        assert_eq!(search(home.clone(), &files, &until), [None, None, None], "nobody waits for it");
        std::fs::remove_dir_all(home).unwrap();
    }
}
