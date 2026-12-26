//! Web pages: their settings, a window to click and write in one, and those in docks.

use std::sync::Arc;

use egui::{Button, DragValue, Event, EventFilter, Key, Order, PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, vec2};
use umbercast_core::project::{Id, Page};
use umbercast_win::page::{At, Place, Site, Touch, is_open_to_others};
use umbercast_win::secret::{self, KEEPER};

use super::dialogs::{answers, leaves, modal, window};
use super::docks::{Dock, Web, hint};
use super::properties::browse;
use super::sources::field;
use super::{Desk, Purpose, TOUCHED, quiet, show_picture};
use crate::look::{self, Icon, tone};
use crate::sources::Live;

pub(super) const PAGES: &str = "*.html;*.htm";

/// An address while it is edited. The project and the settings have it only encrypted.
#[derive(Clone, Default)]
pub(super) struct Typed {
    text: String,
    shown: bool,
}

/// A web page in a dock while it is edited, and its address as it was.
#[derive(Clone)]
pub(super) struct PageDock {
    web: Web,
    typed: Typed,
    was: String,
}

impl Typed {
    pub fn of(sealed: &str) -> Self {
        Self { text: secret::open(sealed).unwrap_or_default(), shown: false }
    }

    /// Its field. It is hidden like a password: whoever has the address of an alert can use it. Returns
    /// whether it was changed.
    fn edit(&mut self, ui: &mut Ui, name: &str) -> bool {
        let changed = field(ui, name, |ui| {
            let text = TextEdit::singleline(&mut self.text).password(!self.shown).hint_text("https://").char_limit(2000);
            let typed = ui.add(text.desired_width(ui.available_width() - 66.0));
            look::forget(ui, &typed);
            if ui.add(Button::new(if self.shown { "Hide" } else { "Show" }).min_size(vec2(60.0, 24.0))).clicked() {
                self.shown = !self.shown;
            }
            typed
        })
        .changed();
        if is_open_to_others(&self.text) {
            field(ui, "", |ui| ui.add(egui::Label::new(RichText::new("This address begins with http://. Others in between can read what it sends.").color(tone().warn)).wrap()));
        }
        changed
    }
}

/// What pages call these keys, and the numbers that Windows gives them. Letters come as texts, and only
/// those that do something together with Ctrl are here.
fn key_of(key: Key, ctrl: bool) -> Option<(&'static str, u16)> {
    Some(match key {
        Key::Backspace => ("Backspace", 0x08),
        Key::Tab => ("Tab", 0x09),
        Key::Enter => ("Enter", 0x0D),
        Key::PageUp => ("PageUp", 0x21),
        Key::PageDown => ("PageDown", 0x22),
        Key::End => ("End", 0x23),
        Key::Home => ("Home", 0x24),
        Key::ArrowLeft => ("ArrowLeft", 0x25),
        Key::ArrowUp => ("ArrowUp", 0x26),
        Key::ArrowRight => ("ArrowRight", 0x27),
        Key::ArrowDown => ("ArrowDown", 0x28),
        Key::Delete => ("Delete", 0x2E),
        Key::A if ctrl => ("a", 0x41),
        Key::Y if ctrl => ("y", 0x59),
        Key::Z if ctrl => ("z", 0x5A),
        _ => return None,
    })
}

impl Desk {
    fn web(&self, input: Id) -> Option<Arc<Live>> {
        self.studio.sources.open().inputs.get(&input).filter(|live| live.page().is_some()).cloned()
    }

    pub(super) fn refresh_page(&self, input: Id) {
        self.web(input).iter().filter_map(|live| live.page()).for_each(|page| page.refresh());
    }

    pub(super) fn edit_page(&mut self, ui: &mut Ui, id: Id, page: &mut Page) {
        let mut from_file = page.file.is_some();
        field(ui, "", |ui| ui.checkbox(&mut from_file, "Local file"));
        match (&page.file, from_file) {
            (None, true) => page.file = Some(Default::default()),
            (Some(_), false) => page.file = None,
            _ => {}
        }
        if let Some(file) = &page.file {
            if browse(ui, "Local File", file) {
                self.ask(Purpose::PageOf(id));
            }
        } else if self.dialogs.typed.edit(ui, "URL") {
            let text = self.dialogs.typed.text.trim();
            match (text, secret::seal(text)) {
                ("", _) => page.sealed.clear(),
                (_, Some(sealed)) => page.sealed = sealed,
                (_, None) => self.notice(format!("{KEEPER} could not encrypt the address, so it is not saved.")),
            }
        }
        for (name, side) in [("Width", &mut page.size.0), ("Height", &mut page.size.1)] {
            field(ui, name, |ui| ui.add(DragValue::new(side).range(16..=Page::LARGEST).speed(2.0)));
        }
        field(ui, "FPS", |ui| ui.add(DragValue::new(&mut page.fps).range(1..=60).speed(0.2)));
        field(ui, "Custom CSS", |ui| ui.add(TextEdit::multiline(&mut page.css).id_salt(("css", id)).font(egui::TextStyle::Monospace).desired_width(ui.available_width()).desired_rows(4).char_limit(100_000)));
        field(ui, "", |ui| ui.checkbox(&mut page.mute, "Mute the sound of this page")).on_hover_text("It is played on your speakers, and Desktop Audio takes it from there");
        field(ui, "", |ui| ui.checkbox(&mut page.close, "Shutdown source when not visible"));
        field(ui, "", |ui| ui.checkbox(&mut page.refresh, "Refresh browser when scene becomes active"));
        if field(ui, "", |ui| ui.button("Refresh cache of current page")).clicked() {
            self.refresh_page(id);
        }
        field(ui, "", |ui| ui.add(egui::Label::new(quiet(format!("The page gets no camera or microphone, saves no files and opens no windows. {KEEPER} encrypts its address so that only you can read it, on this computer."))).wrap()));
    }

    /// The page, larger, to click and to write in.
    pub(super) fn show_interact(&mut self, ui: &mut Ui) {
        let Some(id) = self.dialogs.interact else { return };
        let Some(name) = self.project.input(id).map(|i| i.name.clone()) else {
            self.dialogs.interact = None;
            return;
        };
        let live = self.web(id);
        let page = live.as_ref().and_then(|live| live.page());
        let picture = page.and_then(|page| page.picture());
        let whole = ui.ctx().content_rect();
        let wide = (whole.width() - 120.0).clamp(200.0, 960.0);
        let size = picture.as_ref().map_or(vec2(800.0, 600.0), |p| vec2(p.size.0 as f32, p.size.1 as f32));
        let scale = (wide / size.x).min((whole.height() - 160.0).max(120.0) / size.y);
        let there = picture.is_some();
        self.pictures.extend(picture.map(|p| (TOUCHED, p)));
        let mut open = true;
        window(ui, &format!("Interact with \"{name}\""), "interact", wide).fixed_size(size * scale + ui.style().spacing.window_margin.sum()).open(&mut open).show(ui.ctx(), |ui| {
            let (room, response) = ui.allocate_exact_size(size * scale, Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, format!("Page {name}")));
            ui.painter().rect_filled(room, 0, egui::Color32::BLACK);
            show_picture(ui, room, TOUCHED, there);
            let Some(page) = page.filter(|_| there) else { return hint(ui, room, "The page is not there yet.") };
            if response.is_pointer_button_down_on() {
                response.request_focus();
            }
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            touch(ui, &response, room, scale, |touch| page.touch(touch));
        });
        ui.ctx().request_repaint();
        if !open || leaves(ui) {
            self.dialogs.interact = None;
        }
    }

    pub(super) fn open_page_docks(&mut self) {
        let of = |web: &Web| {
            let typed = Typed::of(&web.sealed);
            PageDock { web: web.clone(), was: typed.text.clone(), typed }
        };
        let mut all: Vec<PageDock> = self.prefs.layout.pages.iter().map(of).collect();
        if all.is_empty() {
            all.push(new_page(&all));
        }
        self.dialogs.page_docks = Some(all);
    }

    pub(super) fn show_page_docks(&mut self, ui: &mut Ui) {
        let Some(mut all) = self.dialogs.page_docks.take() else { return };
        let mut answer = None;
        let left = modal(ui, "Web Page Panels", 560.0, |ui| {
            ui.label(quiet(format!("Web pages beside the preview, such as a chat or your alerts. Only you see them. {KEEPER} encrypts their addresses.")));
            ui.add_space(4.0);
            let mut gone = None;
            ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 260.0).clamp(120.0, 420.0)).show(ui, |ui| {
                for (n, dock) in all.iter_mut().enumerate() {
                    ui.push_id(dock.web.id, |ui| {
                        egui::Frame::new().fill(tone().sunk.gamma_multiply(0.6)).corner_radius(look::corners()).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                            field(ui, "Name", |ui| {
                                let name = ui.add(TextEdit::singleline(&mut dock.web.name).desired_width(ui.available_width() - 34.0).char_limit(60));
                                if look::icon_button(ui, Icon::Remove, "Remove Page").clicked() {
                                    gone = Some(n);
                                }
                                name
                            });
                            dock.typed.edit(ui, "URL");
                        });
                    });
                }
            });
            gone.into_iter().for_each(|n| _ = all.remove(n));
            if ui.button("Add Page").clicked() {
                all.push(new_page(&all));
            }
            answer = answers(ui, true, &["OK", "Cancel"]);
        });
        match answer {
            Some(0) => self.take_page_docks(all),
            None if !left => self.dialogs.page_docks = Some(all),
            _ => {}
        }
    }

    fn take_page_docks(&mut self, all: Vec<PageDock>) {
        let mut pages = Vec::new();
        for PageDock { mut web, typed, was } in all {
            let (text, name) = (typed.text.trim(), web.name.trim());
            if text.is_empty() && name.is_empty() {
                continue;
            }
            web.name = if name.is_empty() { "Browser".into() } else { name.into() };
            if text != was {
                let Some(sealed) = secret::seal(text) else {
                    self.notice(format!("{}: {KEEPER} could not encrypt the address, so it was not saved.", web.name));
                    // It stays as it was, if it was.
                    pages.extend(Some(web).filter(|web| !web.sealed.is_empty()));
                    continue;
                };
                web.sealed = sealed;
            }
            pages.push(web);
        }
        self.prefs.layout.pages = pages;
        self.prefs.layout = std::mem::take(&mut self.prefs.layout).mended();
    }

    /// What is behind a page in a dock until it is there, and where it goes.
    pub(super) fn page_dock(&mut self, ui: &mut Ui, id: u32) {
        let room = ui.available_rect_before_wrap();
        let why = self.docked.get(&id).and_then(|(_, page)| page.trouble());
        hint(ui, room, why.as_deref().filter(|why| !why.is_empty()).unwrap_or("The page is loading."));
        self.page_rooms.push((id, room, ui.layer_id()));
    }

    /// Opens the pages in docks, closes those that are hidden, and puts them where they are now. They are
    /// windows of their own, over what is drawn here: where there is a menu, they have a hole.
    pub(super) fn place_pages(&mut self, ctx: &egui::Context) {
        let layout = &self.prefs.layout;
        let shown = |id: u32| layout.places.iter().any(|p| p.shown && p.dock == Dock::Page(id));
        let web = |id: u32| layout.pages.iter().find(|w| w.id == id && shown(id));
        self.docked.retain(|id, (sealed, _)| web(*id).is_some_and(|w| w.sealed == *sealed));
        if self.window == 0 {
            return;
        }
        for (id, ..) in &self.page_rooms {
            if let Some(web) = web(*id).filter(|_| !self.docked.contains_key(id)) {
                let at = At::Web(secret::open(&web.sealed).unwrap_or_default());
                let site = Site { at, size: (0, 0), fps: 60, css: String::new(), mute: false, close: false, refresh: false };
                self.docked.insert(*id, (web.sealed.clone(), self.studio.pages.dock(self.window, site)));
            }
        }
        let scale = ctx.pixels_per_point();
        let pixels = |r: Rect| [r.left(), r.top(), r.width(), r.height()].map(|v| (v * scale).round() as i32);
        // From below to above. What is below the panel that the page is in covers nothing of it.
        let layers: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
        let over = |of: egui::LayerId, room: Rect| -> Vec<[i32; 4]> {
            let above = layers.iter().skip_while(|l| **l != of).skip(1).filter(|l| l.order != Order::Background && ctx.memory(|m| m.areas().is_visible(l)));
            above.filter_map(|l| ctx.memory(|m| m.area_rect(l.id))).filter(|o| o.intersects(room)).map(pixels).collect()
        };
        for (id, (_, page)) in &self.docked {
            let room = self.page_rooms.iter().find(|(one, ..)| one == id);
            page.place(&room.map_or_else(Place::default, |(_, room, layer)| Place { at: pixels(*room), over: over(*layer, *room) }));
        }
    }
}

fn new_page(all: &[PageDock]) -> PageDock {
    let id = all.iter().map(|d| d.web.id).max().unwrap_or(0) + 1;
    PageDock { web: Web { id, name: String::new(), sealed: String::new() }, typed: Typed::default(), was: String::new() }
}

/// Passes on what the user does over the picture of a page in `room`.
fn touch(ui: &Ui, response: &egui::Response, room: Rect, scale: f32, tell: impl Fn(Touch)) {
    let at = |pos: Pos2| ((pos.x - room.left()) / scale, (pos.y - room.top()) / scale);
    let number = |button| match button {
        PointerButton::Primary => 0,
        PointerButton::Middle => 1,
        _ => 2,
    };
    let (inside, focus) = (response.contains_pointer() || response.dragged(), response.has_focus());
    let (events, latest) = ui.input(|i| (i.events.clone(), i.pointer.latest_pos().unwrap_or_default()));
    for event in events {
        match event {
            Event::PointerMoved(pos) if inside => tell(Touch::Move(at(pos).0, at(pos).1)),
            Event::PointerButton { pos, button, pressed: true, .. } if inside => tell(Touch::Press(at(pos).0, at(pos).1, number(button), 1)),
            Event::PointerButton { pos, button, pressed: false, .. } => tell(Touch::Release(at(pos).0, at(pos).1, number(button), 1)),
            Event::MouseWheel { unit, delta, .. } if inside => {
                // As far as Windows scrolls for a notch.
                let far = if unit == egui::MouseWheelUnit::Point { 1.0 / scale } else { 100.0 };
                tell(Touch::Wheel(at(latest).0, at(latest).1, -delta.x * far, -delta.y * far));
            }
            Event::Text(text) | Event::Paste(text) | Event::Ime(egui::ImeEvent::Commit(text)) if focus => tell(Touch::Write(text)),
            Event::Key { key, pressed, modifiers, .. } if focus => {
                if let Some((name, key)) = key_of(key, modifiers.ctrl) {
                    tell(Touch::Key { name, key, down: pressed, shift: modifiers.shift, ctrl: modifiers.ctrl, alt: modifiers.alt });
                }
            }
            _ => {}
        }
    }
    if response.double_clicked() {
        // Which it is, is only known now.
        tell(Touch::Press(at(latest).0, at(latest).1, 0, 2));
        tell(Touch::Release(at(latest).0, at(latest).1, 0, 2));
    }
}
