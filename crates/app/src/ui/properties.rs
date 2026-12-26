//! What a source shows, and from where.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{ComboBox, DragValue, RichText, Sense, TextEdit, Ui, vec2};
use umbercast_core::geometry::Rect as Room;
use umbercast_core::project::{Align, Game, Id, Input, Media, Mode, Page, Pick, Slides, Source, Text};
use umbercast_core::source::{Frame, Gradient, Letters, Outline, Paint};
use umbercast_win::draw;

use super::dialogs::{answers, leaves, window};
use super::pages::Typed;
use super::sources::field;
use super::{Desk, Purpose, quiet};
use crate::look::{self, tone};
use crate::sources::read;

pub(super) struct Properties {
    input: Id,
    /// How it was, and the places of its layers.
    was: Input,
    places: Vec<(Id, Room)>,
    /// It was added just now, as this layer: cancelled, it is gone again.
    pub new: Option<Id>,
    /// What was changed last of a web page. It is opened anew with each change, so not with every letter.
    draft: Option<(Source, Instant)>,
}

const PAUSE: Duration = Duration::from_millis(700);

/// The same kind of sound from another device.
fn on_device(source: &Source, device: Option<String>) -> Source {
    if let Source::Desktop { .. } = source { Source::Desktop { device } } else { Source::Microphone { device } }
}

impl Desk {
    pub(super) fn open_properties(&mut self, id: Id) {
        let Some(input) = self.project.input(id).cloned() else { return };
        match input.source {
            Source::Scene { scene } => return self.show_scene(scene),
            Source::Group(_) => {
                let holder = self.project.scene().layers.iter().find(|l| l.input == id).map(|l| l.id);
                if let Some(holder) = holder.filter(|h| !self.folded.remove(h)) {
                    self.folded.insert(holder);
                }
                return;
            }
            _ => {}
        }
        if let Source::Browser(page) = &input.source {
            self.dialogs.typed = Typed::of(&page.sealed);
        }
        let layers = self.project.all_layers().filter(|l| l.input == id);
        self.dialogs.properties = Some(Properties { input: id, was: input, places: layers.map(|l| (l.id, l.place)).collect(), new: None, draft: None });
    }

    pub(super) fn show_properties(&mut self, ui: &mut Ui) {
        let Some(mut properties) = self.dialogs.properties.take() else { return };
        let Some(input) = self.project.input(properties.input).cloned() else { return };
        let mut source = properties.draft.as_ref().map_or(&input.source, |(draft, _)| draft).clone();
        let before = source.clone();
        let (mut open, mut answer) = (true, None);
        window(ui, &format!("Properties for \"{}\"", input.name), "properties", 460.0).open(&mut open).show(ui.ctx(), |ui| {
            let tall = ui.ctx().content_rect().height();
            // In a low window, the settings are more important than the picture.
            let seen = !source.is_sound() && tall > 560.0;
            let (room, _) = ui.allocate_exact_size(vec2(ui.available_width(), if seen { 200.0 } else { 18.0 }), Sense::hover());
            if seen {
                self.input_picture(ui, &input, room);
                ui.add_space(4.0);
            }
            // It comes and goes by itself, so it has room where nothing has to move for it: the user may be about to click.
            if let Some(why) = self.troubles.1.get(&input.id).filter(|why| !why.is_empty()) {
                let words = ui.painter().layout(why.clone(), look::plain(13.0), tone().warn, room.width() - 16.0);
                let ground = if seen { room.with_min_y((room.bottom() - words.size().y - 10.0).max(room.top())) } else { room };
                ui.painter().rect_filled(ground, look::corners(), tone().panel);
                let label = egui::Label::new(RichText::new(why).font(look::plain(13.0)).color(tone().warn));
                ui.new_child(egui::UiBuilder::new().max_rect(if seen { ground.shrink2(vec2(8.0, 5.0)) } else { room })).add(if seen { label.wrap() } else { label.truncate() });
            } else {
                // Or the fields below would be others when it comes or goes, and the one that is typed in would lose the keys.
                ui.skip_ahead_auto_ids(1);
            }
            // As high as it can be at once: without `min_scrolled_height`, it would grow a little with every frame.
            let high = (tall - if seen { 420.0 } else { 216.0 }).max(80.0);
            egui::ScrollArea::vertical().max_height(high).min_scrolled_height(high).show(ui, |ui| self.edit_source(ui, input.id, &mut source));
            ui.add_space(4.0);
            ui.separator();
            answer = answers(ui, true, &["OK", "Cancel", "Defaults"]);
        });
        if answer == Some(2) {
            source = usual(&source);
        }
        let cancelled = answer == Some(1) || !open || leaves(ui);
        if matches!(source, Source::Browser(_)) && source != before {
            properties.draft = Some((source.clone(), Instant::now()));
        }
        if properties.draft.as_ref().is_some_and(|(_, at)| at.elapsed() < PAUSE) && answer != Some(0) {
            ui.ctx().request_repaint_after(PAUSE);
        } else {
            properties.draft = None;
            self.change_source(&input, source);
        }
        if cancelled {
            if let Some(layer) = properties.new {
                self.remove_layer(layer);
            } else {
                self.project.input_mut(input.id).into_iter().for_each(|i| i.source.clone_from(&properties.was.source));
                for layer in self.project.all_layers_mut() {
                    if let Some((_, place)) = properties.places.iter().find(|(id, _)| *id == layer.id) {
                        layer.place = *place;
                    }
                }
            }
        } else if answer != Some(0) {
            self.dialogs.properties = Some(properties);
        }
    }

    pub(super) fn change_source(&mut self, input: &Input, mut new: Source) {
        if new == input.source {
            return;
        }
        if let (Source::Text(old), Source::Text(new)) = (&input.source, &mut new) {
            self.keep_scale(input.id, &read(old), &read(new));
            new.sized = new.file.is_some().then(|| draw::text_size(&read(new)).ok()).flatten();
        }
        if let (Source::Browser(Page { size: old, .. }), Source::Browser(Page { size: new, .. })) = (&input.source, &new) {
            for layer in self.project.all_layers_mut().filter(|l| l.input == input.id) {
                *layer = layer.grown(*old, *new, (Align::Start, Align::Start));
            }
        }
        self.project.input_mut(input.id).into_iter().for_each(|i| i.source = new.clone());
    }

    /// Letters stay as large as they were made on the canvas when the text gets longer or shorter.
    pub(super) fn keep_scale(&mut self, input: Id, old: &Text, new: &Text) {
        let to = (new.across, new.down);
        let (Ok(old), Ok(new)) = (draw::text_size(old), draw::text_size(new)) else { return };
        for layer in self.project.all_layers_mut().filter(|l| l.input == input) {
            *layer = layer.grown(old, new, to);
        }
    }

    pub(super) fn change_text(&mut self, id: Id, file: PathBuf) {
        let Some(input) = self.project.input(id).cloned() else { return };
        if let Source::Text(text) = &input.source {
            let new = Source::Text(Text { file: Some(file), ..text.clone() });
            self.change_source(&input, new);
        }
    }

    pub(super) fn change_picture(&mut self, id: Id, new: PathBuf) {
        let size = draw::picture_size(&new).ok();
        let Some(Source::Picture { file }) = self.project.input_mut(id).map(|i| &mut i.source) else { return };
        // The first one decides how large it is.
        let first = std::mem::replace(file, new).as_os_str().is_empty();
        if let Some(size) = size.filter(|_| first) {
            let place = self.as_large(size);
            self.project.all_layers_mut().filter(|l| l.input == id).for_each(|l| l.place = place);
        }
    }

    /// Where the desktop asks what is captured: what was chosen can be the wrong one, or was not allowed.
    fn choose_again(&self, ui: &mut Ui, id: Id) {
        let open = self.studio.sources.open();
        let Some(mut screen) = open.inputs.get(&id).and_then(|live| live.screen()).map(|s| s.lock().unwrap()).filter(|s| s.asks()) else { return };
        if field(ui, "", |ui| ui.button("Choose Again")).on_hover_text("Your desktop asks you once more what Umbercast may show").clicked() {
            screen.ask_again();
        }
    }

    fn edit_source(&mut self, ui: &mut Ui, id: Id, source: &mut Source) {
        let found = self.devices.found();
        let choose = |ui: &mut Ui, name: &str, mine: &str, list: &mut dyn FnMut(&mut Ui)| {
            field(ui, name, |ui| ComboBox::from_id_salt(name).width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| list(ui)).response);
        };
        let before = source.clone();
        match source {
            Source::Display { device, cursor } => {
                let mine = found.displays.iter().find(|d| d.device == *device).map_or("Not connected", |d| d.label.as_str());
                choose(ui, "Display", mine, &mut |ui| {
                    for display in &found.displays {
                        ui.selectable_value(device, display.device.clone(), &display.label);
                    }
                });
                field(ui, "", |ui| ui.checkbox(cursor, "Capture Cursor"));
                self.choose_again(ui, id);
            }
            Source::Window { program, title, cursor } => {
                choose_window(ui, &found.windows, program, title);
                field(ui, "", |ui| ui.checkbox(cursor, "Capture Cursor"));
                self.choose_again(ui, id);
            }
            Source::Game(game) => {
                choose(ui, "Mode", game.pick.name(), &mut |ui| {
                    for pick in Pick::ALL {
                        ui.selectable_value(&mut game.pick, pick, pick.name());
                    }
                });
                if game.pick == Pick::Window {
                    choose_window(ui, &found.windows, &mut game.program, &mut game.title);
                }
                field(ui, "", |ui| ui.checkbox(&mut game.cursor, "Capture Cursor"));
                let more = match game.pick {
                    Pick::Fullscreen => "It shows the game that fills a display, also while you look at something else. Browsers, players and chats are no games. ",
                    Pick::Window => "",
                    Pick::Front => "Its two hotkeys are in the Settings, under Hotkeys. ",
                };
                field(ui, "", |ui| ui.add(egui::Label::new(quiet(format!("{more}Nothing is put into the game. If it stays black, set the game to borderless window."))).wrap()));
            }
            Source::Program { program, title } => choose_window(ui, &found.programs, program, title),
            Source::Webcam { device, off, mode } => {
                let mine = found.webcams.iter().find(|d| d.id == *device).map_or("Not connected", |d| d.name.as_str());
                choose(ui, "Device", mine, &mut |ui| {
                    for webcam in &found.webcams {
                        if ui.selectable_value(device, webcam.id.clone(), &webcam.name).changed() {
                            *mode = None;
                        }
                    }
                    if found.webcams.is_empty() {
                        ui.label(quiet("No webcam is connected."));
                    }
                });
                if cfg!(windows) {
                    let named = |Mode { size: (wide, high), fps }: Mode| format!("{wide} × {high}, {fps} FPS");
                    choose(ui, "Size", &mode.map_or("Best".into(), named), &mut |ui| {
                        ui.selectable_value(mode, None, "Best");
                        let modes = self.studio.sources.open().inputs.get(&id).map(|live| live.modes()).unwrap_or_default();
                        for one in &modes {
                            ui.selectable_value(mode, Some(*one), named(*one));
                        }
                        if modes.is_empty() {
                            ui.label(quiet("The camera says what else it can once it is on."));
                        }
                    });
                }
                let mut on = !*off;
                field(ui, "", |ui| ui.checkbox(&mut on, "Camera is on"));
                *off = !on;
            }
            Source::Picture { file } => {
                if browse(ui, "Image File", file) {
                    self.ask(Purpose::PictureOf(id));
                }
            }
            Source::Text(text) => {
                let mut from_file = text.file.is_some();
                field(ui, "", |ui| ui.checkbox(&mut from_file, "Read from file"));
                match (&text.file, from_file) {
                    (None, true) => text.file = Some(PathBuf::new()),
                    (Some(_), false) => text.file = None,
                    _ => {}
                }
                if let Some(file) = &text.file {
                    if browse(ui, "Text File", file) {
                        self.ask(Purpose::TextOf(id));
                    }
                } else {
                    field(ui, "Text", |ui| {
                        // One of its own for each source, or undoing would bring back the text of another.
                        ui.add(TextEdit::multiline(&mut text.text).id_salt(id).desired_width(ui.available_width()).desired_rows(3).char_limit(4000))
                    });
                }
                choose(ui, "Font", &text.font.clone(), &mut |ui| {
                    for font in &found.fonts {
                        ui.selectable_value(&mut text.font, font.clone(), font);
                    }
                });
                field(ui, "Size", |ui| {
                    let size = ui.add(DragValue::new(&mut text.size).range(4.0..=2000.0).speed(1.0).max_decimals(0));
                    ui.checkbox(&mut text.bold, "Bold");
                    ui.checkbox(&mut text.italic, "Italic");
                    size
                });
                letters(ui, text);
            }
            Source::Color { rgb, seen } => _ = paint(ui, "Color", rgb, seen),
            Source::Media(media) => self.edit_media(ui, id, media),
            Source::Slides(slides) => self.edit_slides(ui, id, slides),
            Source::Browser(page) => self.edit_page(ui, id, page),
            Source::Scene { .. } | Source::Group(_) => {}
            Source::Desktop { device } | Source::Microphone { device } => {
                let list = found.heard(matches!(before, Source::Desktop { .. }));
                device_choice(ui, list, device);
            }
        }
    }
}

/// A file, and a button to choose another one. Returns whether that was pressed.
pub(super) fn browse(ui: &mut Ui, name: &str, file: &std::path::Path) -> bool {
    let button = field(ui, name, |ui| {
        let browse = 82.0;
        let mut shown = file.display().to_string();
        ui.add(TextEdit::singleline(&mut shown).interactive(false).desired_width(ui.available_width() - browse - 6.0));
        ui.add(egui::Button::new("Browse").min_size(vec2(browse, 24.0)))
    });
    button.clicked()
}

/// A colour, and how much of it is seen.
fn paint(ui: &mut Ui, name: &str, rgb: &mut [u8; 3], seen: &mut f32) -> egui::Response {
    field(ui, name, |ui| color_and_opacity(ui, name, rgb, seen))
}

pub(super) fn color_and_opacity(ui: &mut Ui, name: &str, rgb: &mut [u8; 3], seen: &mut f32) -> egui::Response {
    let color = ui.color_edit_button_srgb(rgb);
    let mut percent = *seen * 100.0;
    let slider = ui.add(egui::Slider::new(&mut percent, 0.0..=100.0).suffix("%").max_decimals(0));
    slider.widget_info(|| egui::WidgetInfo::slider(true, f64::from(percent), format!("{name} Opacity")));
    if slider.changed() {
        *seen = (percent / 100.0).clamp(0.0, 1.0);
    }
    color
}

/// Something that can be left out: a box to tick, and what there is to set once it is.
fn part<T>(ui: &mut Ui, name: &str, what: &mut Option<T>, usual: impl FnOnce() -> T, contents: impl FnOnce(&mut Ui, &mut T)) {
    let mut on = what.is_some();
    field(ui, "", |ui| ui.checkbox(&mut on, name));
    if on {
        contents(ui, what.get_or_insert_with(usual));
    } else {
        *what = None;
    }
}

/// How the letters of a text look, and where they are in it.
fn letters(ui: &mut Ui, text: &mut Text) {
    let choices = |ui: &mut Ui, name: &str, mine: &mut Align, names: [&str; 3]| {
        field(ui, name, |ui| {
            ui.horizontal(|ui| [Align::Start, Align::Middle, Align::End].into_iter().zip(names).map(|(one, name)| ui.selectable_value(mine, one, name)).reduce(|a, b| a.union(b)).expect("there are three")).inner
        });
    };
    paint(ui, "Color", &mut text.rgb, &mut text.seen);
    part(ui, "Gradient", &mut text.gradient, || Gradient { paint: Paint { rgb: [0x5C, 0x8B, 0xFF], seen: 1.0 }, degrees: 90.0 }, |ui, gradient| {
        paint(ui, "Gradient Color", &mut gradient.paint.rgb, &mut gradient.paint.seen);
        field(ui, "Direction", |ui| ui.add(DragValue::new(&mut gradient.degrees).range(0.0..=360.0).speed(1.0).max_decimals(0).suffix("°")));
    });
    part(ui, "Outline", &mut text.outline, || Outline { wide: 4.0, paint: Paint { rgb: [0; 3], seen: 1.0 } }, |ui, outline| {
        field(ui, "Outline Size", |ui| ui.add(DragValue::new(&mut outline.wide).range(1.0..=100.0).speed(0.2).max_decimals(0).suffix(" px")));
        paint(ui, "Outline Color", &mut outline.paint.rgb, &mut outline.paint.seen);
    });
    part(ui, "Background", &mut text.back, || Paint { rgb: [0; 3], seen: 0.6 }, |ui, back| _ = paint(ui, "Background Color", &mut back.rgb, &mut back.seen));
    field(ui, "Letters", |ui| {
        let first = ui.selectable_value(&mut text.letters, Letters::AsTyped, "As Typed");
        ui.selectable_value(&mut text.letters, Letters::Upper, "UPPERCASE");
        ui.selectable_value(&mut text.letters, Letters::Lower, "lowercase");
        first
    });
    choices(ui, "Alignment", &mut text.across, ["Left", "Center", "Right"]);
    let size = draw::text_size(text).unwrap_or((800, 200));
    part(ui, "Custom text extents", &mut text.frame, || Frame { size, wrap: true }, |ui, frame| {
        field(ui, "Extents", |ui| {
            let first = ui.add(DragValue::new(&mut frame.size.0).range(8..=8000).prefix("W  "));
            ui.add(DragValue::new(&mut frame.size.1).range(8..=8000).prefix("H  "));
            ui.checkbox(&mut frame.wrap, "Wrap");
            first
        });
    });
    if text.frame.is_some() {
        choices(ui, "Vertical Alignment", &mut text.down, ["Top", "Center", "Bottom"]);
    }
}

fn choose_window(ui: &mut Ui, windows: &[umbercast_win::desk::Window], program: &mut String, title: &mut String) {
    let mine = window_label(program, title);
    field(ui, "Window", |ui| ComboBox::from_id_salt("window").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| window_list(ui, windows, program, title)).response);
}

pub(super) fn window_label(program: &str, title: &str) -> String {
    if program.is_empty() { "Choose a window".to_owned() } else { format!("[{program}]: {title}") }
}

/// Returns whether one was chosen.
pub(super) fn window_list(ui: &mut Ui, windows: &[umbercast_win::desk::Window], program: &mut String, title: &mut String) -> bool {
    ui.set_max_width(460.0);
    let mut chosen = false;
    for window in windows {
        let label = window_label(&window.program, &window.title);
        if ui.add(egui::Button::selectable(window.program == *program && window.title == *title, label).truncate()).clicked() {
            program.clone_from(&window.program);
            title.clone_from(&window.title);
            chosen = true;
        }
    }
    if windows.is_empty() {
        ui.label(quiet("No window is open."));
    }
    chosen
}

/// Which device a sound comes from.
pub(super) fn device_choice(ui: &mut Ui, list: &[umbercast_win::sound::Device], device: &mut Option<String>) {
    let mine = match device {
        None => "Default",
        Some(id) => list.iter().find(|d| d.id == *id).map_or("Not connected", |d| d.name.as_str()),
    };
    field(ui, "Device", |ui| {
        ComboBox::from_id_salt("device").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| device_list(ui, list, device)).response
    });
}

pub(super) fn device_list(ui: &mut Ui, list: &[umbercast_win::sound::Device], device: &mut Option<String>) {
    ui.selectable_value(device, None, "Default");
    for one in list {
        ui.selectable_value(device, Some(one.id.clone()), &one.name);
    }
}

/// As one is before anything is set. What was chosen to be shown stays.
fn usual(source: &Source) -> Source {
    match source {
        Source::Display { device, .. } => Source::Display { device: device.clone(), cursor: true },
        Source::Window { program, title, .. } => Source::Window { program: program.clone(), title: title.clone(), cursor: true },
        Source::Game(game) => Source::Game(Game { cursor: true, ..game.clone() }),
        Source::Text(text) => Source::Text(Text { text: text.text.clone(), file: text.file.clone(), ..Text::default() }),
        Source::Color { .. } => Source::Color { rgb: [0x5C, 0x8B, 0xFF], seen: 1.0 },
        Source::Desktop { .. } | Source::Microphone { .. } => on_device(source, None),
        Source::Webcam { .. } | Source::Picture { .. } | Source::Program { .. } | Source::Scene { .. } | Source::Group(_) => source.clone(),
        Source::Media(media) => Source::Media(Media { files: media.files.clone(), ..Media::default() }),
        Source::Slides(slides) => Source::Slides(Slides { files: slides.files.clone(), ..Slides::default() }),
        Source::Browser(page) => Source::Browser(Page { sealed: page.sealed.clone(), file: page.file.clone(), ..Page::default() }),
    }
}
