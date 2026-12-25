//! The settings. They are edited as a copy, and taken over with OK or Apply.

use std::collections::HashMap;

use egui::{ComboBox, CornerRadius, DragValue, RichText, ScrollArea, Sense, Slider, TextEdit, Ui, vec2};
use rusty_core::project::{Project, Size, Source};
use rusty_win::sound::Device;
use rusty_win::{ask, desk, secret};

use super::dialogs::{answers, modal};
use super::sources::field;
use super::{Desk, Purpose, quiet};
use crate::look::{self, Icon, TONES, tone};
use crate::reel::Phase;
use crate::settings::{Destination, Platform, Prefs, Settings, home};

const SIZES: [(&str, Size); 7] = [
    ("1920x1080", (1920, 1080)),
    ("2560x1440", (2560, 1440)),
    ("3840x2160", (3840, 2160)),
    ("1280x720", (1280, 720)),
    ("3440x1440 (ultrawide)", (3440, 1440)),
    ("1080x1920 (vertical)", (1080, 1920)),
    ("1080x1350 (vertical)", (1080, 1350)),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    General,
    Appearance,
    Stream,
    Output,
    Audio,
    Video,
    Advanced,
}

impl Page {
    const ALL: [Self; 7] = [Self::General, Self::Appearance, Self::Stream, Self::Output, Self::Audio, Self::Video, Self::Advanced];

    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Stream => "Stream",
            Self::Output => "Output",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Advanced => "Advanced",
        }
    }
}

/// A place for a sound that is heard in every scene: nothing, or a device, which is none for the default.
type Slot = Option<Option<String>>;

const SLOTS: [&str; 6] = ["Desktop Audio", "Desktop Audio 2", "Mic/Aux", "Mic/Aux 2", "Mic/Aux 3", "Mic/Aux 4"];
/// The first of them are what the computer plays.
const DESKTOPS: usize = 2;

/// What is edited.
#[derive(Clone, PartialEq)]
pub(super) struct Sheet {
    pub page: Page,
    pub settings: Settings,
    prefs: Prefs,
    canvas: Size,
    slots: [Slot; 6],
    /// Keys as they are typed. They are sealed when this is taken over, and forgotten either way.
    keys: HashMap<u64, String>,
}

/// The sounds that are in the slots, by their numbers.
fn slots(project: &Project) -> [Option<(u32, Option<String>)>; 6] {
    let mut out: [Option<(u32, Option<String>)>; 6] = Default::default();
    let (mut desktops, mut others) = (0..DESKTOPS, DESKTOPS..SLOTS.len());
    for input in project.inputs.iter().filter(|i| i.global) {
        let (at, device) = match &input.source {
            Source::Desktop { device } => (desktops.next(), device),
            Source::Microphone { device } => (others.next(), device),
            _ => continue,
        };
        if let Some(at) = at {
            out[at] = Some((input.id, device.clone()));
        }
    }
    out
}

impl Sheet {
    pub fn new(settings: Settings, prefs: Prefs, project: &Project) -> Self {
        Self { page: Page::General, settings, prefs, canvas: project.canvas, slots: slots(project).map(|s| s.map(|(_, device)| device)), keys: HashMap::new() }
    }

    pub fn add(&mut self, platform: Platform) {
        self.settings.add_destination(platform);
    }
}

impl Desk {
    pub(super) fn show_sheet(&mut self, ui: &mut Ui) {
        let Some(mut sheet) = self.dialogs.sheet.take() else { return };
        let room = ui.ctx().content_rect();
        let (wide, high) = ((room.width() - 60.0).min(860.0), (room.height() - 150.0).min(620.0));
        let before = Sheet { page: sheet.page, ..Sheet::new(self.settings.clone(), self.prefs.clone(), &self.project) };
        let mut answer = None;
        let left = modal(ui, "Settings", wide, |ui| {
            let all = egui::Rect::from_min_size(ui.cursor().min, vec2(wide, high));
            ui.allocate_rect(all, Sense::hover());
            let (pages, page) = (all.with_max_x(all.left() + 150.0), all.with_min_x(all.left() + 160.0));
            ui.painter().rect_filled(pages, CornerRadius::same(4), tone().sunk);
            ui.scope_builder(egui::UiBuilder::new().id_salt("pages").max_rect(pages.shrink(4.0)), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for page in Page::ALL {
                    if ui.add(egui::Button::selectable(sheet.page == page, page.name()).min_size(vec2(ui.available_width(), 30.0))).clicked() {
                        sheet.page = page;
                    }
                }
            });
            ui.scope_builder(egui::UiBuilder::new().id_salt(sheet.page.name()).max_rect(page), |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 10.0);
                    match sheet.page {
                        Page::General => general(ui, &mut sheet.prefs),
                        Page::Appearance => appearance(ui, &mut sheet.prefs),
                        Page::Stream => self.stream_page(ui, &mut sheet),
                        Page::Output => self.output_page(ui, &mut sheet),
                        Page::Audio => self.audio_page(ui, &mut sheet),
                        Page::Video => self.video_page(ui, &mut sheet),
                        Page::Advanced => advanced(ui, &mut sheet.prefs),
                    }
                });
            });
            // One change more can be waiting in the field of a key.
            let changed = sheet != before && !(sheet.keys.values().all(String::is_empty) && Sheet { keys: HashMap::new(), ..sheet.clone() } == before);
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(changed, egui::Button::new("Apply").min_size(vec2(82.0, 26.0))).clicked() {
                    answer = Some(2);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| answer = answers(ui, true, &["OK", "Cancel"]).or(answer));
            });
        });
        match answer {
            Some(0) => self.take_over(sheet),
            Some(2) => {
                let page = sheet.page;
                self.take_over(sheet);
                self.open_settings();
                self.dialogs.sheet.iter_mut().for_each(|s| s.page = page);
            }
            Some(_) => {}
            None if left && self.asking.is_none() => {}
            None => self.dialogs.sheet = Some(sheet),
        }
    }

    fn take_over(&mut self, mut sheet: Sheet) {
        for destination in &mut sheet.settings.destinations {
            // Nothing typed changes nothing.
            let Some(key) = sheet.keys.get(&destination.id).map(|k| k.trim()).filter(|k| !k.is_empty()) else { continue };
            match secret::seal(key) {
                Some(sealed) => destination.sealed = sealed,
                None => self.notice(format!("{}: Windows could not encrypt the stream key, so it was not saved.", destination.title())),
            }
        }
        if !self.busy() && sheet.canvas != self.project.canvas {
            self.project.resize(sheet.canvas);
        }
        if sheet.prefs.hidden != self.prefs.hidden {
            desk::hide_from_capture(self.window, sheet.prefs.hidden);
        }
        for ((there, wanted), (at, name)) in slots(&self.project).into_iter().zip(sheet.slots).zip(SLOTS.into_iter().enumerate()) {
            let source = |device| if at < DESKTOPS { Source::Desktop { device } } else { Source::Microphone { device } };
            match (there, wanted) {
                (Some((id, _)), None) => self.project.remove_input(id),
                (Some((id, _)), Some(device)) => self.project.input_mut(id).into_iter().for_each(|i| i.source = source(device.clone())),
                (None, Some(device)) => _ = self.project.add_global(name, source(device)),
                (None, None) => {}
            }
        }
        (self.settings, self.prefs) = (sheet.settings, sheet.prefs);
        self.go_where_set();
    }

    fn stream_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        ui.horizontal(|ui| {
            heading(ui, "Platforms");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let add = ui.button("Add Platform");
                egui::Popup::menu(&add).show(|ui| {
                    for platform in Platform::ALL {
                        if ui.button(platform.name()).clicked() {
                            sheet.add(platform);
                            ui.close();
                        }
                    }
                });
            });
        });
        ui.label(quiet("All that are switched on get the stream at the same time. Windows encrypts the keys so that only you can read them, on this computer."));
        let mut gone = None;
        for (at, destination) in sheet.settings.destinations.iter_mut().enumerate() {
            let key = sheet.keys.entry(destination.id).or_default();
            egui::Frame::new().fill(tone().sunk.gamma_multiply(0.6)).corner_radius(4).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.push_id(destination.id, |ui| {
                    if self.edit_destination(ui, destination, key) {
                        gone = Some(at);
                    }
                });
            });
        }
        if let Some(at) = gone {
            sheet.keys.remove(&sheet.settings.destinations.remove(at).id);
        }
        let on = sheet.settings.destinations.iter().filter(|d| d.on).count() as u32;
        if on > 1 {
            // With 160 for the sound.
            ui.label(quiet(format!("{on} platforms together need {:.1} Mbit/s of upload.", (on * (sheet.settings.stream_rate + 160)) as f32 / 1000.0)));
        }
    }

    /// Returns whether it should be removed.
    fn edit_destination(&self, ui: &mut Ui, destination: &mut Destination, key: &mut String) -> bool {
        // One that has ended can be put right while the others go on.
        let live = self.broadcast.as_ref().is_some_and(|b| b.channels.iter().any(|c| c.id == destination.id && c.status.lock().unwrap().phase != Phase::Off));
        let title = destination.title().to_owned();
        let gone = ui
            .horizontal(|ui| {
                look::switch(ui, &mut destination.on, &format!("Use {title}"));
                ui.label(RichText::new(&title).font(look::strong(13.5)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add_enabled_ui(!live, |ui| look::icon_button(ui, Icon::Remove, &format!("Remove {title}"))).inner.clicked()).inner
            })
            .inner;
        ui.add_enabled_ui(!live, |ui| {
            field(ui, "Name", |ui| ui.add(TextEdit::singleline(&mut destination.name).hint_text(destination.platform.name()).desired_width(ui.available_width()).char_limit(40)));
            field(ui, "Stream Key", |ui| {
                let saved = !destination.sealed.is_empty();
                let hint = if saved { "Saved. Paste another one to replace it" } else { "Paste it here" };
                let wide = ui.available_width() - if saved { 90.0 } else { 0.0 };
                let typed = ui.add(TextEdit::singleline(key).id_salt(destination.id).password(true).hint_text(hint).desired_width(wide).char_limit(500));
                if saved && ui.button("Forget It").clicked() {
                    destination.sealed.clear();
                }
                if !typed.has_focus() {
                    // It would still know the key, to undo the typing.
                    ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(typed.id));
                }
                typed
            });
            field(ui, "Server", |ui| ui.add(TextEdit::singleline(&mut destination.server).hint_text(destination.platform.server()).desired_width(ui.available_width()).char_limit(300)));
        });
        field(ui, "", |ui| ui.add(egui::Label::new(quiet(destination.platform.where_is_the_key())).wrap()));
        let trouble = match destination.address() {
            None if destination.platform == Platform::Other && destination.server.trim().is_empty() => None,
            None => Some("The server has to look like rtmps://live.example.com/app"),
            Some(address) if !address.encrypted => Some("This server is not encrypted: others on the way can read your key and your stream. Use rtmps:// if the platform has it."),
            Some(_) => None,
        };
        if let Some(trouble) = trouble {
            ui.colored_label(tone().warn, trouble);
        }
        gone
    }

    fn output_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        heading(ui, "Streaming");
        ui.add_enabled_ui(self.broadcast.is_none(), |ui| {
            field(ui, "Video Bitrate", |ui| {
                let rate = ui.add(DragValue::new(&mut sheet.settings.stream_rate).range(300..=50_000).speed(20).suffix(" kbps"));
                ui.label(quiet("For each platform. 6000 suits most."));
                rate
            });
        });
        heading(ui, "Recording");
        ui.add_enabled_ui(self.recording.is_none(), |ui| {
            field(ui, "Recording Path", |ui| {
                let mut shown = sheet.settings.folder.display().to_string();
                ui.add(TextEdit::singleline(&mut shown).interactive(false).desired_width(ui.available_width() - 88.0));
                let browse = ui.add(egui::Button::new("Browse").min_size(vec2(82.0, 24.0)));
                if browse.clicked() {
                    self.ask(Purpose::Folder);
                }
                browse
            });
            field(ui, "Recording Quality", |ui| {
                ui.spacing_mut().slider_width = 200.0;
                let slider = ui.add(Slider::new(&mut sheet.settings.quality, 20..=95));
                ui.label(quiet(match sheet.settings.quality {
                    ..=45 => "Small files",
                    46..=75 => "Good, files of medium size",
                    _ => "Hardly any loss, large files",
                }));
                slider
            });
        });
        ui.label(quiet("If RustyObs is stopped in the middle, the file can still be played; the last seconds are missing."));
    }

    fn audio_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        let found = self.devices.found();
        heading(ui, "Global Audio Devices");
        ui.label(quiet("They are heard in every scene. A sound that belongs to one scene only is added there as a source."));
        for (at, slot) in sheet.slots.iter_mut().enumerate() {
            let list: &[Device] = if at < DESKTOPS { &found.speakers } else { &found.microphones };
            let mine = match slot {
                None => "Disabled",
                Some(None) => "Default",
                Some(Some(id)) => list.iter().find(|d| d.id == *id).map_or("Not connected", |d| d.name.as_str()),
            };
            field(ui, SLOTS[at], |ui| {
                ComboBox::from_id_salt(at).width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(slot, None, "Disabled");
                    ui.selectable_value(slot, Some(None), "Default");
                    for device in list {
                        ui.selectable_value(slot, Some(Some(device.id.clone())), &device.name);
                    }
                }).response
            });
        }
    }

    fn video_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        heading(ui, "Video");
        if self.busy() {
            ui.label(quiet("These can be changed when nothing is recorded or streamed."));
        }
        ui.add_enabled_ui(!self.busy(), |ui| {
            let name = |size: Size| SIZES.iter().find(|(_, s)| *s == size).map_or_else(|| format!("{}x{}", size.0, size.1), |(name, _)| (*name).to_owned());
            field(ui, "Base (Canvas) Resolution", |ui| {
                ComboBox::from_id_salt("canvas").width(220.0).selected_text(name(sheet.canvas)).show_ui(ui, |ui| {
                    for (name, size) in SIZES {
                        ui.selectable_value(&mut sheet.canvas, size, name);
                    }
                }).response
            });
            let (canvas, settings) = (sheet.canvas, &mut sheet.settings);
            field(ui, "Output (Scaled) Resolution", |ui| {
                let label = |height: u32| {
                    let (w, h) = Settings { stream_height: height, ..Settings::default() }.stream_size(canvas);
                    format!("{w}x{h}")
                };
                let combo = ComboBox::from_id_salt("height").width(220.0).selected_text(label(settings.stream_height)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut settings.stream_height, 0, label(0));
                    for height in [1440, 1080, 936, 720, 480].into_iter().filter(|h| *h < canvas.1) {
                        ui.selectable_value(&mut settings.stream_height, height, label(height));
                    }
                });
                ui.label(quiet("Of the stream"));
                combo.response
            });
            field(ui, "Common FPS Values", |ui| {
                ComboBox::from_id_salt("fps").width(220.0).selected_text(settings.fps.to_string()).show_ui(ui, |ui| {
                    for fps in [24, 25, 30, 48, 50, 60, 120] {
                        ui.selectable_value(&mut settings.fps, fps, fps.to_string());
                    }
                }).response
            });
        });
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).font(look::strong(14.0)));
}

fn general(ui: &mut Ui, prefs: &mut Prefs) {
    heading(ui, "Output");
    ui.checkbox(&mut prefs.ask_start_stream, "Show confirmation dialog when starting streams");
    ui.checkbox(&mut prefs.ask_stop_stream, "Show confirmation dialog when stopping streams");
    ui.checkbox(&mut prefs.ask_stop_record, "Show confirmation dialog when stopping recordings");
    ui.checkbox(&mut prefs.record_streams, "Automatically record when streaming");
    ui.add_enabled_ui(prefs.record_streams, |ui| ui.indent("keep", |ui| ui.checkbox(&mut prefs.keep_recording, "Keep recording when stream stops")));
    heading(ui, "Source Alignment Snapping");
    ui.checkbox(&mut prefs.snap.on, "Enable");
    ui.add_enabled_ui(prefs.snap.on, |ui| {
        ui.checkbox(&mut prefs.snap.edges, "Snap Sources to edge of screen");
        ui.checkbox(&mut prefs.snap.centre, "Snap Sources to horizontal and vertical center");
        ui.checkbox(&mut prefs.snap.sources, "Snap Sources to other sources");
        field(ui, "Snap Sensitivity", |ui| ui.add(Slider::new(&mut prefs.snap.reach, 1.0..=50.0).max_decimals(0)));
    });
    heading(ui, "Window");
    ui.checkbox(&mut prefs.hidden, "Hide RustyObs windows from screen capture");
    ui.checkbox(&mut prefs.on_top, "Always On Top");
}

fn appearance(ui: &mut Ui, prefs: &mut Prefs) {
    heading(ui, "Appearance");
    field(ui, "Theme", |ui| {
        ComboBox::from_id_salt("theme").width(220.0).selected_text(prefs.theme.as_str()).show_ui(ui, |ui| {
            for tone in &TONES {
                ui.selectable_value(&mut prefs.theme, tone.name.to_owned(), tone.name);
            }
        }).response
    });
    field(ui, "Size", |ui| {
        ComboBox::from_id_salt("zoom").width(220.0).selected_text(format!("{} %", prefs.zoom)).show_ui(ui, |ui| {
            for zoom in [75, 90, 100, 110, 125, 150, 175, 200] {
                ui.selectable_value(&mut prefs.zoom, zoom, format!("{zoom} %"));
            }
        }).response
    });
}

fn advanced(ui: &mut Ui, _: &mut Prefs) {
    heading(ui, "Files");
    field(ui, "Settings Folder", |ui| {
        let mut shown = home().display().to_string();
        ui.add(TextEdit::singleline(&mut shown).interactive(false).desired_width(ui.available_width() - 88.0));
        let open = ui.add(egui::Button::new("Open").min_size(vec2(82.0, 24.0)));
        if open.clicked() {
            _ = std::fs::create_dir_all(home());
            ask::open_folder(&home());
        }
        open
    });
    ui.label(quiet("Everything that RustyObs knows is in this folder, and stays on this computer."));
}
