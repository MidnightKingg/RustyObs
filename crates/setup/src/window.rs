//! What the setup shows, and what is pressed in it.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::Duration;

use egui::{Align, Color32, CornerRadius, Key, Layout, Margin, RichText, Sense, Ui, vec2};
use rusty_look::{self as look, tone};
use rusty_win::ask;

use crate::job::Places;

/// How large the window is.
pub const SIZE: (f32, f32) = (480.0, 320.0);

#[derive(Clone)]
pub enum Job {
    /// With the setup itself, the program, and its camera.
    Install(std::sync::Arc<[Vec<u8>; 3]>),
    Remove,
}

enum Stage {
    /// Waits for the user, with what went wrong before.
    Asks(Option<String>),
    Works(Receiver<Result<String, String>>),
    /// With what there is to say about it.
    Done(String),
}

pub struct Setup {
    pub places: Places,
    job: Job,
    /// There was one before, which is replaced where it is.
    update: bool,
    desktop: bool,
    settings: bool,
    /// Umbercast itself started it: it waits until that has ended, goes on by itself, and starts it again.
    alone: bool,
    stage: Stage,
    picked: Option<Receiver<Vec<PathBuf>>>,
    /// The window that others belong to.
    pub handle: isize,
    pub ended: bool,
    /// How a page is shown, and a program started. Tests only look at them.
    pub browse: fn(&str),
    pub start: fn(PathBuf) -> std::io::Result<()>,
}

impl Setup {
    pub fn new(places: Places, job: Job) -> Self {
        let update = places.taken();
        let there = places.before.as_deref().unwrap_or(&places);
        Self {
            // Somebody who removed the shortcut does not want it back.
            desktop: !there.taken() || there.desktop.exists(),
            settings: false,
            alone: false,
            stage: Stage::Asks(None),
            picked: None,
            handle: 0,
            ended: false,
            browse: rusty_win::web::browse,
            start: |program| std::process::Command::new(&program).current_dir(program.parent().unwrap_or(&program)).spawn().map(drop),
            places,
            job,
            update,
        }
    }

    /// Does everything without being asked, for an Umbercast that is about to end.
    pub fn alone(&mut self) {
        self.alone = true;
        self.begin();
    }

    /// Does it, and returns what there is to say.
    pub fn work(places: &Places, job: &Job, desktop: bool, settings: bool) -> Result<String, String> {
        match job {
            Job::Install(carried) => places.install(carried, desktop).map(|()| "Umbercast is installed. You find it in the start menu.".into()),
            Job::Remove => places.remove(settings).map(|left| match &left[..] {
                [] => "Umbercast is removed.".into(),
                left => format!("Umbercast is removed, but another program still uses {}. You can delete that once the other program is closed.", left.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join(", ")),
            }),
        }
    }

    pub fn quietly(&self) -> Result<String, String> {
        Self::work(&self.places, &self.job, self.desktop, false)
    }

    fn begin(&mut self) {
        let (tell, told) = channel();
        let (places, job, desktop, settings, alone) = (self.places.clone(), self.job.clone(), self.desktop, self.settings, self.alone);
        thread::spawn(move || {
            if alone {
                places.wait(Duration::from_secs(30));
            }
            _ = tell.send(Self::work(&places, &job, desktop, settings));
        });
        self.stage = Stage::Works(told);
    }

    fn follow(&mut self, ui: &Ui) {
        if let Some(picked) = &self.picked {
            match picked.try_recv() {
                Ok(folders) => folders.into_iter().for_each(|folder| self.places.choose(folder)),
                Err(TryRecvError::Empty) => ui.request_repaint_after(Duration::from_millis(50)),
                Err(TryRecvError::Disconnected) => self.picked = None,
            }
        }
        if let Stage::Works(told) = &self.stage {
            match told.try_recv() {
                Ok(Ok(said)) => {
                    self.stage = Stage::Done(said);
                    if self.alone {
                        self.go_on();
                    }
                }
                Ok(Err(why)) => self.stage = Stage::Asks(Some(why)),
                Err(TryRecvError::Empty) => ui.request_repaint_after(Duration::from_millis(50)),
                Err(TryRecvError::Disconnected) => self.stage = Stage::Asks(Some("That did not work. Try again.".into())),
            }
        }
    }

    /// The user wants to leave: not in the middle of it.
    pub fn close(&mut self) {
        self.ended = !matches!(self.stage, Stage::Works(_));
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.follow(ui);
        ui.painter().rect_filled(ui.max_rect(), CornerRadius::ZERO, tone().window);
        egui::Frame::NONE.inner_margin(Margin::same(24)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
                look::mark(ui.painter(), rect);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(concat!("Umbercast ", env!("CARGO_PKG_VERSION"))).font(look::strong(20.0)));
                    ui.label(RichText::new("Streams and records what you show").color(tone().dim));
                });
            });
            ui.add_space(16.0);
            let (first, second) = self.middle(ui);
            // What is pressed stands at the bottom, always in the same place.
            ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 26.0), Layout::right_to_left(Align::Center), |ui| {
                    let typed = ui.memory(|m| m.focused().is_none());
                    let key = |ui: &Ui, key| typed && ui.input(|i| i.key_pressed(key));
                    if !second.is_empty() && (look::wide_button(ui, 104.0, second, None).clicked() || ui.input(|i| i.key_pressed(Key::Escape))) {
                        self.close();
                    }
                    if look::wide_button(ui, 128.0, first, Some(tone().select)).clicked() || key(ui, Key::Enter) {
                        self.go_on();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if matches!((&self.stage, &self.job), (Stage::Done(_), Job::Install(_))) && ui.link("Leave a tip").on_hover_text(look::TIP).clicked() {
                            (self.browse)(look::TIP);
                        }
                    });
                });
            });
        });
    }

    /// What is asked or said, and the names of the two buttons below.
    fn middle(&mut self, ui: &mut Ui) -> (&'static str, &'static str) {
        let install = matches!(self.job, Job::Install(_));
        match &self.stage {
            Stage::Done(said) => {
                ui.label(said);
                return if install { ("Open Umbercast", "Close") } else { ("Close", "") };
            }
            Stage::Works(_) => {
                ui.label(if self.alone { "Installing the new version…" } else if install { "Installing…" } else { "Removing…" });
                ui.disable();
            }
            Stage::Asks(wrong) => {
                let wrong = wrong.clone();
                if install {
                    self.where_to(ui);
                    ui.add_space(8.0);
                    row(ui, &mut self.desktop, "Shortcut on the desktop");
                } else {
                    ui.label("Umbercast will be removed from this computer. Your recordings stay.");
                    ui.add_space(8.0);
                    row(ui, &mut self.settings, "Also delete my scenes, settings and log-ins");
                }
                let warning = wrong.or_else(|| self.settings.then(|| "This cannot be undone.".into()));
                if let Some(warning) = warning {
                    ui.add_space(4.0);
                    ui.label(RichText::new(warning).color(tone().warn));
                }
            }
        }
        (if !install { "Remove" } else if self.update { "Update" } else { "Install" }, "Cancel")
    }

    fn where_to(&mut self, ui: &mut Ui) {
        ui.label(RichText::new(if self.update { "It replaces the one in" } else { "Folder" }).color(tone().dim));
        let folder = self.places.folder.display().to_string();
        ui.horizontal(|ui| {
            let button = if self.update { 0.0 } else { 96.0 };
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - button, 26.0), Sense::hover());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &folder));
            ui.painter().rect_filled(rect, CornerRadius::same(4), tone().panel);
            look::short_text(ui.painter(), rect.left_center() + vec2(8.0, 0.0), rect.width() - 16.0, &folder, egui::FontId::proportional(13.0), tone().text);
            response.on_hover_text(&folder);
            // One that is there already stays where it is: moved, the old one would be left over.
            if !self.update && ui.add_enabled_ui(self.picked.is_none(), |ui| look::wide_button(ui, ui.available_width(), "Change…", None)).inner.clicked() {
                self.picked = Some(ask::ask(self.handle, ask::What::Folder));
            }
        });
    }

    fn go_on(&mut self) {
        match (&self.stage, &self.job) {
            (Stage::Asks(_), _) => self.begin(),
            (Stage::Done(_), Job::Install(_)) => match (self.start)(self.places.program()) {
                Ok(()) => self.ended = true,
                Err(e) => self.stage = Stage::Done(format!("Umbercast is installed, but does not start: {e}")),
            },
            (Stage::Done(_), Job::Remove) => self.ended = true,
            (Stage::Works(_), _) => {}
        }
    }
}

/// A switch with what it is for. A click on the text counts too.
fn row(ui: &mut Ui, on: &mut bool, name: &str) {
    ui.horizontal(|ui| {
        look::switch(ui, on, name);
        if ui.add(egui::Label::new(RichText::new(name).color(Color32::PLACEHOLDER)).sense(Sense::click())).clicked() {
            *on = !*on;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::tests::Trial;
    use egui::accesskit::NodeId;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
    use rusty_look::window::Textures;
    use rusty_win::gpu::Gpu;
    use rusty_win::show::Brush;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;

    static STARTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static PAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The window without a window.
    struct Stand {
        setup: Setup,
        ctx: egui::Context,
        there: HashMap<NodeId, (String, Rect)>,
        gpu: Gpu,
        brush: Brush,
        textures: Textures,
        begun: Instant,
    }

    impl Stand {
        fn new(places: &Places, job: Job) -> Self {
            let ctx = egui::Context::default();
            look::letters(&ctx);
            look::dress(&ctx, "Dark");
            ctx.enable_accesskit();
            let mut setup = Setup::new(places.clone(), job);
            setup.start = |program| {
                STARTED.lock().unwrap().push(program);
                Ok(())
            };
            setup.browse = |page| PAGES.lock().unwrap().push(page.into());
            let gpu = Gpu::new().unwrap();
            let mut this = Self { setup, ctx, there: HashMap::new(), brush: Brush::new(&gpu).unwrap(), gpu, textures: Textures::default(), begun: Instant::now() };
            this.frame(vec![], None);
            this.frame(vec![], None);
            this
        }

        fn frame(&mut self, events: Vec<Event>, name: Option<&str>) {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE.into())), time: Some(self.begun.elapsed().as_secs_f64()), events, focused: true, ..Default::default() };
            let mut out = self.ctx.run_ui(input, |ui| self.setup.show(ui));
            if let Some(update) = std::mem::take(&mut out.platform_output).accesskit_update {
                let named = |(id, node): (NodeId, egui::accesskit::Node)| {
                    let (name, b) = (node.label().or(node.value())?.to_owned(), node.bounds()?);
                    Some((id, (name, Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))))
                };
                self.there = update.nodes.into_iter().filter_map(named).collect();
            }
            let size = (SIZE.0 as u32, SIZE.1 as u32);
            let canvas = self.gpu.canvas(size).unwrap();
            let (brush, background) = (&mut self.brush, egui::Rgba::from(tone().window).to_array());
            self.textures.draw(&self.gpu, &self.ctx, out, size, &HashMap::new(), |scale, pieces| brush.paint(&canvas, background, scale, pieces)).unwrap();
            if let (Some(name), Some(folder)) = (name, std::env::var_os("UMBERCAST_SHOTS")) {
                let mut data = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
                data.extend(self.gpu.read(&canvas).unwrap().chunks(4).flat_map(|p| [p[2], p[1], p[0]]));
                std::fs::write(PathBuf::from(folder).join(format!("setup-{name}.ppm")), data).unwrap();
            }
        }

        fn says(&self, what: &str) -> bool {
            self.there.values().any(|(name, _)| name.contains(what))
        }

        fn click(&mut self, name: &str) {
            let pos = self.there.values().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name:?} among {:?}", self.there.values().map(|t| &t.0).collect::<Vec<_>>())).1.center();
            for pressed in [true, false] {
                self.frame(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }], None);
            }
            let until = Instant::now() + Duration::from_secs(20);
            while matches!(self.setup.stage, Stage::Works(_)) && Instant::now() < until {
                self.frame(vec![], None);
                thread::sleep(Duration::from_millis(5));
            }
            // What was animated has to end.
            for _ in 0..20 {
                self.frame(vec![Event::PointerGone], None);
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn an_update_waits_until_the_program_has_ended_and_starts_it_again() {
        let trial = Trial::new();
        let places = &trial.0;
        let job = |program: &[u8]| Job::Install(std::sync::Arc::new([b"setup".to_vec(), program.to_vec(), b"camera".to_vec()]));
        Stand::new(places, job(b"old")).click("Install");
        // As long as it is open, nobody may write to it.
        let open = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1).open(places.program()).unwrap();
        let mut s = Stand::new(places, job(b"new"));
        s.setup.alone();
        for _ in 0..30 {
            s.frame(vec![], None);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(s.says("Installing the new version") && std::fs::read(places.program()).unwrap() == b"old");
        drop(open);
        let until = Instant::now() + Duration::from_secs(20);
        while !s.setup.ended && Instant::now() < until {
            s.frame(vec![], None);
        }
        assert_eq!(std::fs::read(places.program()).unwrap(), b"new");
        assert!(s.setup.ended && STARTED.lock().unwrap().contains(&places.program()));
    }

    #[test]
    fn the_window_installs_starts_updates_and_removes() {
        let trial = Trial::new();
        let places = &trial.0;
        let job = Job::Install(std::sync::Arc::new([b"setup".to_vec(), b"program".to_vec(), b"camera".to_vec()]));
        let mut s = Stand::new(places, job.clone());
        s.frame(vec![], Some("install"));
        assert!(s.says(&places.folder.display().to_string()) && s.says("Change…"));
        s.click("Shortcut on the desktop");
        s.click("Install");
        s.frame(vec![], Some("installed"));
        assert!(s.says("Umbercast is installed.") && places.taken() && !places.desktop.exists());
        s.click("Leave a tip");
        assert_eq!(*PAGES.lock().unwrap(), ["https://streamelements.com/midnightkingg/tip"]);
        assert!(!s.setup.ended);
        s.click("Open Umbercast");
        assert_eq!(STARTED.lock().unwrap().iter().filter(|program| **program == places.program()).count(), 1);
        assert!(s.setup.ended);

        let mut s = Stand::new(places, job);
        assert!(!s.says("Change…"), "it is replaced where it is");
        s.click("Update");
        assert!(s.says("Umbercast is installed.") && places.taken());

        std::fs::create_dir_all(places.settings.join("scenes")).unwrap();
        let mut s = Stand::new(places, Job::Remove);
        s.click("Also delete my scenes, settings and log-ins");
        s.frame(vec![], Some("remove"));
        assert!(s.says("This cannot be undone."));
        s.click("Remove");
        s.frame(vec![], Some("removed"));
        assert!(s.says("Umbercast is removed.") && !places.folder.exists() && !places.settings.exists());
        s.click("Close");
        assert!(s.setup.ended);
    }

    #[test]
    fn what_goes_wrong_is_said_and_can_be_tried_again() {
        let trial = Trial::new();
        let places = &trial.0;
        // A file is where the folder should be.
        let above = places.folder.parent().unwrap();
        std::fs::write(above, "in the way").unwrap();
        let mut s = Stand::new(places, Job::Install(std::sync::Arc::new([vec![], vec![], vec![]])));
        s.click("Install");
        s.frame(vec![], Some("wrong"));
        assert!(s.says("cannot be written"), "{:?}", s.there);
        std::fs::remove_file(above).unwrap();
        s.click("Install");
        assert!(s.says("Umbercast is installed."));
    }
}
