//! The menu bar, the menu of a source, and what both can do.

use std::path::Path;

use egui::{Button, Key, KeyboardShortcut, Modifiers, Ui};
use umbercast_core::geometry::{Rect as Room, Turned};
use umbercast_core::project::{Crop, History, Id, Layer, Project};
use umbercast_win::ask;

use super::dialogs::{Act, Question, Sure};
use super::docks::Dock;
use super::settings::Sheet;
use super::{Desk, Named, Purpose};
use crate::library::{self, Shelf};
use crate::look;
use crate::settings::{home, load_profile, load_scenes, new_scenes, parse_profile};
use crate::stage::Shows;

/// What can be done to the place of a source.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Change {
    Reset,
    Turn(f32),
    FlipAcross,
    FlipDown,
    Fit,
    Stretch,
    Centre,
    CentreDown,
    CentreAcross,
}

pub(super) const CHANGE_KEYS: [(Key, Change); 4] = [(Key::R, Change::Reset), (Key::F, Change::Fit), (Key::S, Change::Stretch), (Key::D, Change::Centre)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Order {
    Up,
    Down,
    Top,
    Bottom,
}

pub(super) const ORDER_KEYS: [(Modifiers, Key, Order); 4] =
    [(Modifiers::COMMAND, Key::ArrowUp, Order::Up), (Modifiers::COMMAND, Key::ArrowDown, Order::Down), (Modifiers::COMMAND, Key::Home, Order::Top), (Modifiers::COMMAND, Key::End, Order::Bottom)];

/// An item of a menu, with the keys that do the same.
fn item(ui: &mut Ui, can: bool, name: &str, keys: Option<(Modifiers, Key)>) -> bool {
    let mut button = Button::new(name);
    if let Some((modifiers, key)) = keys {
        button = button.shortcut_text(ui.ctx().format_shortcut(&KeyboardShortcut::new(modifiers, key)));
    }
    let response = ui.add_enabled(can, button);
    if let Some((modifiers, key)) = keys {
        // The keys are not part of its name.
        let keys = ui.ctx().format_shortcut(&KeyboardShortcut::new(modifiers, key));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(name);
            node.set_keyboard_shortcut(keys);
        });
    }
    response.clicked()
}

impl Desk {
    /// Returns where it ends.
    pub(super) fn menu_bar(&mut self, ui: &mut Ui) -> f32 {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| self.file_menu(ui));
            ui.menu_button("Edit", |ui| self.edit_menu(ui));
            ui.menu_button("View", |ui| self.view_menu(ui));
            ui.menu_button("Panels", |ui| self.panels_menu(ui));
            for shelf in [Shelf::Profiles, Shelf::Scenes] {
                ui.menu_button(shelf.one(), |ui| self.shelf_menu(ui, shelf));
            }
            ui.menu_button("Tools", |ui| self.tools_menu(ui));
            ui.menu_button("Help", |ui| {
                if ui.button("Open the Settings Folder").clicked() {
                    _ = std::fs::create_dir_all(home());
                    ask::open_folder(&home());
                }
                self.log_menus(ui);
                ui.separator();
                if ui.button("What's New").clicked() {
                    self.dialogs.news = true;
                }
                if ui.button("Check for Updates").clicked() {
                    self.look_for_update(true);
                }
                if ui.button("Leave a Tip").clicked() {
                    self.accounts.browse(look::TIP);
                }
                if ui.button("About").clicked() {
                    self.dialogs.about = true;
                }
            });
            ui.cursor().left()
        })
        .inner
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        if ui.button("Show Recordings").clicked() {
            _ = std::fs::create_dir_all(&self.settings.folder);
            ask::open_folder(&self.settings.folder);
        }
        ui.separator();
        if ui.button("Settings").clicked() {
            self.open_settings();
        }
        if ui.add_enabled(!self.busy(), Button::new("Import from OBS…")).on_disabled_hover_text("Not while something is streamed or recorded.").clicked() {
            self.look_for_obs(self.obs.clone());
        }
        ui.checkbox(&mut self.prefs.on_top, "Always On Top");
        ui.separator();
        if ui.button("Exit").clicked() {
            self.close();
        }
    }

    fn edit_menu(&mut self, ui: &mut Ui) {
        let ctrl = |key| Some((Modifiers::COMMAND, key));
        if item(ui, self.history.can_undo(), "Undo", ctrl(Key::Z)) {
            self.travel(History::undo);
        }
        if item(ui, self.history.can_redo(), "Redo", ctrl(Key::Y)) {
            self.travel(History::redo);
        }
        ui.separator();
        if item(ui, self.chosen.is_some(), "Copy", ctrl(Key::C)) {
            self.copy();
        }
        if item(ui, self.copied.is_some(), "Paste (Reference)", ctrl(Key::V)) {
            self.paste(false);
        }
        if item(ui, self.copied.is_some(), "Paste (Duplicate)", None) {
            self.paste(true);
        }
        ui.separator();
        let id = self.chosen.unwrap_or(0);
        let input = self.project.layer(id).map(|l| l.input);
        if item(ui, input.is_some_and(|i| !self.project.filters(i).is_empty()), "Copy Filters", None) {
            self.copy_filters(input.unwrap_or(0));
        }
        if item(ui, input.is_some_and(|i| self.fit(i)), "Paste Filters", None) {
            self.paste_filters(input.unwrap_or(0));
        }
        ui.separator();
        ui.add_enabled_ui(self.can_place(id), |ui| ui.menu_button("Transform", |ui| self.transform_menu(ui, id)));
        ui.add_enabled_ui(self.chosen.is_some(), |ui| ui.menu_button("Order", |ui| self.order_menu(ui, id)));
        if ui.button("Advanced Audio Properties").clicked() {
            self.dialogs.sounds = Some(Default::default());
        }
        ui.separator();
        ui.menu_button("Preview Scaling", |ui| {
            if ui.radio(self.sight.zoom.is_none(), "Scale to Window").clicked() {
                self.sight.zoom = None;
            }
            for percent in [50, 100, 200] {
                let zoom = percent as f32 / 100.0;
                if ui.radio(self.sight.zoom == Some(zoom), format!("{percent} %")).clicked() {
                    (self.sight.zoom, self.sight.pan) = (Some(zoom), egui::Vec2::ZERO);
                }
            }
        });
        ui.checkbox(&mut self.sight.locked, "Lock Preview");
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        let mut full = self.full_screen;
        if ui.checkbox(&mut full, "Fullscreen Interface").on_hover_text("F11").clicked() {
            self.full_screen = full;
        }
        ui.separator();
        ui.checkbox(&mut self.prefs.toolbar, "Source Toolbar");
        ui.checkbox(&mut self.prefs.source_icons, "Source Icons");
        ui.checkbox(&mut self.prefs.status_bar, "Status Bar");
        ui.checkbox(&mut self.prefs.scene_grid, "Scenes as Pictures");
        ui.separator();
        for (what, shows) in [("Multiview", Shows::Multiview), ("Program", Shows::Program), ("Preview", Shows::Preview)] {
            self.projector_menu(ui, what, shows);
        }
    }

    fn panel_switch(&mut self, ui: &mut Ui, dock: Dock) {
        let mut shown = self.prefs.layout.places.iter().any(|p| p.dock == dock && p.shown);
        if ui.checkbox(&mut shown, self.prefs.layout.name(dock)).changed() {
            if shown { self.prefs.layout.show(dock) } else { self.prefs.layout.place_mut(dock).into_iter().for_each(|p| p.shown = false) }
        }
    }

    fn panels_menu(&mut self, ui: &mut Ui) {
        for dock in self.prefs.layout.all() {
            self.panel_switch(ui, dock);
        }
        if ui.button("Web Page Panels…").clicked() {
            self.open_page_docks();
        }
        ui.separator();
        ui.menu_button("Layout", |ui| {
            for one in self.prefs.all_layouts() {
                if ui.radio(self.prefs.layout.name == one.name, &one.name).clicked() {
                    self.prefs.layout.wear(&one);
                }
            }
            ui.separator();
            if ui.button("Save This Layout").clicked() {
                self.prefs.keep_layout();
            }
            if ui.button("Customize…").clicked() {
                self.settings_at(super::settings::Page::Layout);
            }
        });
        ui.checkbox(&mut self.prefs.layout.tall, "Full-Height Sides").on_hover_text("The panels at the sides reach from the top to the bottom");
        ui.checkbox(&mut self.prefs.layout.fade, "Fade What Floats").on_hover_text("Floating panels are hardly seen while the mouse is not in the window");
        ui.checkbox(&mut self.prefs.layout.locked, "Lock Panels");
    }

    fn shelf_menu(&mut self, ui: &mut Ui, shelf: Shelf) {
        let current = self.name_on(shelf).to_owned();
        let names = shelf.names(self.saver.home(), &current);
        // What runs keeps its settings and its canvas.
        ui.add_enabled_ui(!self.busy(), |ui| {
            let mut question = |act, name: &str| self.dialogs.question = Some(Question { shelf, act, name: name.into(), begun: false });
            if ui.button("New").clicked() {
                question(Act::New, "");
            }
            if ui.button("Duplicate").clicked() {
                question(Act::Duplicate, &format!("{current} (Copy)"));
            }
            if ui.button("Rename").clicked() {
                question(Act::Rename, &current);
            }
            if ui.add_enabled(names.len() > 1, Button::new("Remove")).clicked() {
                question(Act::Remove, &current);
            }
            ui.separator();
            if ui.button("Import…").clicked() {
                self.ask(Purpose::Import(shelf));
            }
            if ui.button("Import from OBS…").clicked() {
                self.look_for_obs(self.obs.clone());
            }
            if shelf == Shelf::Scenes && ui.button("Check for Missing Files").clicked() {
                self.look_for_missing(true);
            }
            if ui.button("Export…").clicked() {
                self.ask(Purpose::Export(shelf));
            }
            ui.separator();
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for name in names {
                    if ui.radio(name == current, &name).clicked() && name != current {
                        self.switch(shelf, name);
                    }
                }
            });
        });
        if self.busy() {
            ui.label(super::quiet("Not while something is streamed or recorded."));
        }
    }

    /// The profile or the scene collection that is used.
    pub(super) fn name_on(&self, shelf: Shelf) -> &str {
        match shelf {
            Shelf::Scenes => &self.prefs.collection,
            Shelf::Profiles => &self.prefs.profile,
        }
    }

    fn set_name(&mut self, shelf: Shelf, name: String) {
        *match shelf {
            Shelf::Scenes => &mut self.prefs.collection,
            Shelf::Profiles => &mut self.prefs.profile,
        } = name;
    }

    /// Writes what is used now, even if nothing in it was ever changed: without a file it would be gone.
    fn keep_present(&mut self) -> Result<(), String> {
        self.saver.save(&self.prefs, &self.project, &self.settings);
        self.save();
        self.saver.done().map_err(|why| format!("Nothing was changed, or what is only here would be lost. {why}"))
    }

    /// A dialog can have been open since before it began.
    pub(super) fn not_now(&self) -> Result<(), String> {
        if self.busy() { Err("Not while something is streamed or recorded.".into()) } else { Ok(()) }
    }

    /// Uses another one, which is saved already.
    pub(super) fn switch(&mut self, shelf: Shelf, name: String) {
        if let Err(why) = self.keep_present() {
            return self.notice(why);
        }
        // What they show and ask is about the other one.
        (self.dialogs.sheet, self.dialogs.question, self.dialogs.sure) = (None, None, None);
        let (home, mut trouble) = (self.saver.home().to_owned(), Vec::new());
        let read = match shelf {
            Shelf::Scenes => load_scenes(&home, &name, &mut trouble).map(|project| self.show_scenes(project)),
            Shelf::Profiles => load_profile(&home, &name, &mut trouble).map(|settings| self.settings = settings),
        };
        match read {
            Ok(()) => self.set_name(shelf, name),
            Err(why) => self.notice(why),
        }
        trouble.into_iter().for_each(|why| self.notice(why));
    }

    /// Takes over other scenes. There is no way back to the old ones by undoing.
    fn show_scenes(&mut self, project: Project) {
        (self.settled, self.project, self.history) = (project.clone(), project, History::default());
        self.choose(None);
        (self.drag, self.naming) = (None, None);
        // What was copied means something else here, or nothing.
        (self.copied, self.copied_place, self.copied_filters) = Default::default();
        // Its numbers mean something else now: there is no way from the old scene to the new one.
        (self.program, self.left, self.bar) = (crate::stage::whole(&self.project), None, Default::default());
        self.dialogs.leave_scenes();
        self.look_for_missing(false);
        self.projectors.retain(|p| !matches!(p.shows, Shows::Scene(_) | Shows::Source(_)));
        if matches!(self.prefs.camera, Shows::Scene(_) | Shows::Source(_)) {
            self.camera_lost();
        }
        self.meters.clear();
    }

    /// Does what was asked for, or says why not: then the question stays.
    pub(super) fn arrange(&mut self, question: &Question) -> Result<(), String> {
        self.not_now()?;
        let Question { shelf, act, .. } = *question;
        let current = self.name_on(shelf).to_owned();
        let name = library::clean(&question.name).ok_or("This name cannot be used for a file.")?;
        let file = |name: &str| shelf.file(self.saver.home(), name);
        let mine = act == Act::Rename && library::same(&name, &current);
        if act != Act::Remove && !mine && (file(&name).exists() || library::same(&name, &current)) {
            return Err(format!("There is a {} with this name already.", shelf.one().to_lowercase()));
        }
        self.keep_present()?;
        let (old, new) = (shelf.file(self.saver.home(), &current), shelf.file(self.saver.home(), &name));
        match act {
            Act::New => {
                match shelf {
                    Shelf::Scenes => self.show_scenes(new_scenes()),
                    Shelf::Profiles => self.settings = Default::default(),
                }
                self.set_name(shelf, name);
            }
            Act::Duplicate => self.set_name(shelf, name),
            Act::Rename => {
                std::fs::rename(&old, &new).map_err(|e| format!("It cannot be renamed: {e}"))?;
                self.set_name(shelf, name);
            }
            Act::Remove => {
                let other = shelf.names(self.saver.home(), &current).into_iter().find(|n| !library::same(n, &current)).ok_or("It is the only one.")?;
                self.switch(shelf, other);
                // If the other could not be read, this one is still used.
                if self.name_on(shelf) != current {
                    std::fs::remove_file(&old).map_err(|e| format!("It cannot be removed: {e}"))?;
                }
            }
        }
        self.save();
        Ok(())
    }

    pub(super) fn import(&mut self, shelf: Shelf, file: &Path) {
        if let Err(why) = self.not_now() {
            return self.notice(why);
        }
        if shelf == Shelf::Scenes {
            return self.import_scenes(file);
        }
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) => return self.notice(format!("{} cannot be read: {e}", file.display())),
        };
        match parse_profile(&bytes) {
            Some(settings) => {
                let name = match self.keep(shelf, &file.file_stem().unwrap_or_default().to_string_lossy(), &settings.of_somebody_else(&self.settings)) {
                    Ok(name) => name,
                    Err(why) => return self.notice(why),
                };
                self.notice(format!("\"{name}\" is a profile of its own now. Its platforms are switched off, and have no servers and no stream keys. The folder for recordings is still yours, and hotkeys that start something were left out."));
                self.switch(shelf, name);
            }
            None => self.notice(format!("{} is not a profile of Umbercast.", file.display())),
        }
    }

    pub(super) fn export(&mut self, shelf: Shelf, file: &Path) {
        match shelf {
            Shelf::Scenes => self.saver.write(file.to_owned(), &self.project),
            Shelf::Profiles => {
                self.saver.write(file.to_owned(), &self.settings.clone().for_others());
            }
        }
    }

    pub(super) fn open_settings(&mut self) {
        if self.dialogs.sheet.is_none() {
            self.dialogs.sheet = Some(Sheet::new(self.settings.clone(), self.prefs.clone(), &self.project));
        }
    }

    /// Whether a layer can be moved and sized: it is there, it is not locked, and there is something to see.
    pub(super) fn can_place(&self, id: Id) -> bool {
        self.project.layer(id).is_some_and(|l| !l.locked && self.has_picture(l))
    }

    /// Whether a layer is something to see, and not only to hear.
    pub(super) fn has_picture(&self, layer: &Layer) -> bool {
        self.project.input(layer.input).is_some_and(|i| !i.source.is_sound())
    }

    fn transform_menu(&mut self, ui: &mut Ui, id: Id) {
        let ctrl = |key| Some((Modifiers::COMMAND, key));
        if item(ui, true, "Edit Transform…", ctrl(Key::E)) {
            self.edit_transform(id);
        }
        if item(ui, true, "Copy Transform", None) {
            self.copied_place = self.project.layer(id).cloned();
        }
        if item(ui, self.copied_place.is_some(), "Paste Transform", None)
            && let (Some(other), Some(layer)) = (&self.copied_place, self.project.layer_mut(id))
        {
            layer.place_as(other);
        }
        let groups: [&[(&str, Change)]; 4] = [
            &[("Reset Transform", Change::Reset)],
            &[("Rotate 90 Degrees Clockwise", Change::Turn(90.0)), ("Rotate 90 Degrees Counterclockwise", Change::Turn(270.0)), ("Rotate 180 Degrees", Change::Turn(180.0))],
            &[("Flip Horizontal", Change::FlipAcross), ("Flip Vertical", Change::FlipDown)],
            &[("Fit to Screen", Change::Fit), ("Stretch to Screen", Change::Stretch), ("Center to Screen", Change::Centre), ("Center Vertically", Change::CentreDown), ("Center Horizontally", Change::CentreAcross)],
        ];
        for group in groups {
            ui.separator();
            for (name, change) in group {
                let key = CHANGE_KEYS.iter().find(|(_, c)| c == change).map(|(key, _)| (Modifiers::COMMAND, *key));
                if item(ui, true, name, key) {
                    self.change_all(*change);
                }
            }
        }
    }

    pub(super) fn change_all(&mut self, change: Change) {
        self.all_chosen().into_iter().for_each(|id| self.change(id, change));
    }

    fn change(&mut self, id: Id, change: Change) {
        let whole = self.project.whole();
        let Some(layer) = self.project.layer(id).filter(|_| self.can_place(id)) else { return };
        let size = self.size_of(layer);
        let mut new = layer.clone();
        // What is in a group is placed on the screen too, not in the group.
        let lens = self.project.lens(id);
        lens.iter().for_each(|lens| lens.carry(&mut new, true));
        match change {
            Change::Reset => {
                let (w, h) = size.map_or((new.place.w, new.place.h), |(w, h)| (w as f32, h as f32));
                (new.place, new.degrees, new.stretch, new.crop, new.flip) = (Room::new(0.0, 0.0, w, h), 0.0, false, Crop::default(), (false, false));
            }
            Change::Turn(by) => new.degrees = (new.degrees + by) % 360.0,
            Change::FlipAcross => new.flip.0 ^= true,
            Change::FlipDown => new.flip.1 ^= true,
            Change::Fit | Change::Stretch => (new.place, new.stretch, new.degrees) = (whole, change == Change::Stretch, 0.0),
            Change::Centre => new.place = Room::around(whole.centre(), new.place.w, new.place.h),
            Change::CentreDown => new.place.y = whole.centre().1 - new.place.h / 2.0,
            Change::CentreAcross => new.place.x = whole.centre().0 - new.place.w / 2.0,
        }
        // A box that a picture does not fill is put around it: what is centred is what is seen.
        if let (Change::Reset | Change::Centre | Change::CentreDown | Change::CentreAcross, Some(size)) = (change, size) {
            let Turned { rect, .. } = new.drawn(Some(size));
            let (dx, dy) = (rect.centre().0 - new.place.centre().0, rect.centre().1 - new.place.centre().1);
            new.place = Room::around((new.place.centre().0 + dx, new.place.centre().1 + dy), rect.w, rect.h);
        }
        lens.iter().for_each(|lens| lens.carry(&mut new, false));
        if let Some(layer) = self.project.layer_mut(id) {
            *layer = new;
        }
    }

    fn order_menu(&mut self, ui: &mut Ui, id: Id) {
        for (name, order) in [("Move Up", Order::Up), ("Move Down", Order::Down), ("Move to Top", Order::Top), ("Move to Bottom", Order::Bottom)] {
            let keys = ORDER_KEYS.iter().find(|(.., o)| *o == order).map(|(m, k, _)| (*m, *k));
            if item(ui, true, name, keys) {
                self.order(id, order);
            }
        }
    }

    pub(super) fn order(&mut self, id: Id, order: Order) {
        let layers = self.project.beside(id);
        let Some(at) = layers.iter().position(|l| l.id == id) else { return };
        let to = match order {
            Order::Up => at + 1,
            Order::Down => at.saturating_sub(1),
            Order::Top => layers.len(),
            Order::Bottom => 0,
        };
        self.project.move_layer(id, to);
    }

    /// What can be done with a source, in the preview and in the list.
    pub(super) fn source_menu(&mut self, ui: &mut Ui, id: Id) {
        let Some(layer) = self.project.layer(id).cloned() else { return };
        let Some(input) = self.project.input(layer.input).cloned() else { return };
        if ui.button("Rename").clicked() {
            self.rename(Named::Input(input.id), &input.name);
        }
        if ui.add_enabled(!layer.locked, Button::new("Remove")).clicked() {
            self.dialogs.sure = Some(Sure::RemoveSources);
        }
        ui.separator();
        if self.project.group(input.id).is_some() {
            if ui.button("Ungroup").clicked() {
                self.project.ungroup(id);
            }
        } else {
            let members: Vec<Id> = self.all_chosen().into_iter().filter(|l| self.project.can_be_grouped(*l)).collect();
            if ui.add_enabled(!members.is_empty(), Button::new("Group Selected Items")).clicked() {
                let group = self.project.make_group(&members);
                self.choose(Some(group));
            }
        }
        ui.separator();
        if ui.button("Copy").clicked() {
            self.copy();
        }
        if ui.add_enabled(self.copied.is_some(), Button::new("Paste (Reference)")).clicked() {
            self.paste(false);
        }
        if ui.add_enabled(self.copied.is_some(), Button::new("Paste (Duplicate)")).clicked() {
            self.paste(true);
        }
        ui.separator();
        ui.menu_button("Order", |ui| self.order_menu(ui, id));
        ui.add_enabled_ui(self.can_place(id), |ui| ui.menu_button("Transform", |ui| self.transform_menu(ui, id)));
        let (mut visible, mut locked) = (layer.visible, layer.locked);
        ui.checkbox(&mut visible, "Visible");
        ui.checkbox(&mut locked, "Locked");
        if let Some(layer) = self.project.layer_mut(id) {
            (layer.visible, layer.locked) = (visible, locked);
        }
        ui.separator();
        self.filters_menu(ui, input.id);
        ui.separator();
        if ui.add_enabled(self.view.inputs.contains_key(&input.id), Button::new("Screenshot")).clicked() {
            self.shoot_source(id);
        }
        if !input.source.is_sound() {
            self.projector_menu(ui, "Source", Shows::Source(input.id));
        }
        if self.has_sound(&input) && ui.button("Advanced Audio Properties").clicked() {
            self.dialogs.sounds = Some(Default::default());
        }
        if ui.add_enabled(!input.source.has_layers(), Button::new("Properties")).clicked() {
            self.open_properties(input.id);
        }
    }
}
