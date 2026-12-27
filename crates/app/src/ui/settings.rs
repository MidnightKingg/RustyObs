//! The settings. They are edited as a copy, and taken over with OK or Apply.

use std::collections::HashMap;

use egui::{ComboBox, CornerRadius, DragValue, Id, Rect, RichText, ScrollArea, Sense, Slider, TextEdit, Ui, pos2, vec2};
use umbercast_core::keys::Hotkey;
use umbercast_core::naming::{PARTS, USUAL};
use umbercast_core::project::{LINGER, Project, Push, Size, Source};
use umbercast_core::codec::{Family, RECORDED, STREAMED, Scale, recorded};
use umbercast_core::{Codec, Container, Effort, Quality, TRACKS};
use umbercast_win::encode::{Backend, Maker};
use umbercast_win::sound::Device;
use umbercast_win::secret::{self, KEEPER};
use umbercast_win::{ask, desk, ffmpeg};

use super::audio::tracks;
use super::dialogs::bare_modal;
use super::docks::Layout;
use super::hotkeys::Choosing;
use super::looks::{cards, ready_made};
use super::sources::field;
use super::{Desk, Purpose, quiet};
use crate::look::{self, Icon, tone};
pub(super) use crate::look::toggle;
use crate::reel::Phase;
use crate::settings::{By, Coding, Colors, Decay, Destination, MOST_DELAY, Platform, Prefs, SOUND_RATES, Settings, Split, Way, When, home};

const SIZES: [(&str, Size); 7] = [
    ("1920x1080", (1920, 1080)),
    ("2560x1440", (2560, 1440)),
    ("3840x2160", (3840, 2160)),
    ("1280x720", (1280, 720)),
    ("3440x1440 (ultrawide)", (3440, 1440)),
    ("1080x1920 (vertical)", (1080, 1920)),
    ("1080x1350 (vertical)", (1080, 1350)),
];

/// How high a smaller picture can be.
const HEIGHTS: [u32; 6] = [2160, 1440, 1080, 936, 720, 480];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    General,
    Appearance,
    Layout,
    Stream,
    Output,
    Audio,
    Video,
    Hotkeys,
    Accessibility,
    Advanced,
}

/// The parts of the page Output.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tab {
    Streaming,
    Recording,
    Audio,
    Replay,
}

impl Tab {
    const ALL: [(Self, &str); 4] = [(Self::Streaming, "Streaming"), (Self::Recording, "Recording"), (Self::Audio, "Audio"), (Self::Replay, "Replay Buffer")];
}

impl Page {
    /// What belongs together is together.
    const GROUPS: [&[Self]; 3] = [&[Self::General, Self::Appearance, Self::Layout], &[Self::Stream, Self::Output, Self::Audio, Self::Video], &[Self::Hotkeys, Self::Accessibility, Self::Advanced]];

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Color,
            Self::Layout => Icon::Layout,
            Self::Stream => Icon::Air,
            Self::Output => Icon::Save,
            Self::Audio => Icon::Heard,
            Self::Video => Icon::Display,
            Self::Hotkeys => Icon::Keys,
            Self::Accessibility => Icon::Seen,
            Self::Advanced => Icon::Filters,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Layout => "Layout",
            Self::Stream => "Stream",
            Self::Output => "Output",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Hotkeys => "Hotkeys",
            Self::Accessibility => "Accessibility",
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
    pub tab: Tab,
    pub settings: Settings,
    pub prefs: Prefs,
    canvas: Size,
    slots: [Slot; 6],
    /// Keys as they are typed. They are sealed when this is taken over, and forgotten either way.
    keys: HashMap<u64, String>,
    /// All of them: those of the profile, and those of the scenes and sounds.
    pub hotkeys: Vec<Hotkey>,
    /// What the user looks for among them, and for what keys are chosen just now.
    pub wanted: String,
    /// What the user looks for among all settings.
    pub find: String,
    /// The layout as it was. It can change meanwhile, as when an account is connected and its chat is shown.
    layout: Layout,
    /// Why a file was not taken.
    pub told: String,
    pub choosing: Option<Choosing>,
    /// For each sound whether it is only heard while a key is held, and whether it is silent then.
    pushes: Vec<(umbercast_core::project::Id, Push, Push)>,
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
        Self {
            page: Page::General,
            tab: Tab::Streaming,
            hotkeys: settings.hotkeys.iter().chain(&project.hotkeys).copied().collect(),
            settings,
            canvas: project.canvas,
            slots: slots(project).map(|s| s.map(|(_, device)| device)),
            keys: HashMap::new(),
            wanted: String::new(),
            find: String::new(),
            layout: prefs.layout.clone(),
            told: String::new(),
            prefs,
            choosing: None,
            pushes: project.sounds().map(|i| (i.id, i.audio.talk, i.audio.hush)).collect(),
        }
    }

    /// Keys that are pressed are for a hotkey.
    pub fn choosing(&self) -> bool {
        self.choosing.is_some()
    }

    pub fn add(&mut self, platform: Platform) {
        // An account has one stream: a second destination of the same platform is another channel.
        let account = platform != Platform::Other && !self.settings.destinations.iter().any(|d| d.platform == platform && d.account);
        self.settings.add_destination(platform);
        self.settings.destinations.iter_mut().rev().take(1).for_each(|d| d.account = account);
    }
}

impl Desk {
    pub(super) fn show_sheet(&mut self, ui: &mut Ui) {
        let Some(mut sheet) = self.dialogs.sheet.take() else { return };
        let room = ui.ctx().content_rect();
        let size = vec2((room.width() - 48.0).min(980.0), (room.height() - 48.0).min(720.0));
        let before = Sheet::new(self.settings.clone(), self.prefs.clone(), &self.project);
        let mut answer = None;
        let left = bare_modal(ui, "Settings", 0, |ui| {
            let (all, _) = ui.allocate_exact_size(size, Sense::hover());
            let (pages, page) = all.split_left_right_at_x(all.left() + if size.x < NARROW { 56.0 } else { 196.0 });
            let round = look::panel_corners();
            ui.painter().rect_filled(pages, CornerRadius { ne: 0, se: 0, ..round }, tone().sunk);
            ui.scope_builder(egui::UiBuilder::new().id_salt("pages").max_rect(pages.shrink(if size.x < NARROW { 8.0 } else { 12.0 })), |ui| choose_page(ui, &mut sheet));
            let foot = Rect::from_min_max(pos2(page.left() + 20.0, page.bottom() - 48.0), page.max - vec2(16.0, 0.0));
            let body = Rect::from_min_max(page.min + vec2(20.0, 14.0), pos2(page.right() - 8.0, foot.top()));
            // Another page comes in from a little below.
            let here = look::arrived(ui.ctx(), Id::unique(("page", sheet.page.name(), sheet.tab as u8)));
            ui.scope_builder(egui::UiBuilder::new().id_salt((sheet.page.name(), sheet.tab as u8)).max_rect(body), |ui| {
                ui.set_clip_rect(body.intersect(ui.clip_rect()));
                ui.multiply_opacity(here);
                ui.label(RichText::new(sheet.page.name()).font(look::strong(20.0)));
                ui.add_space(6.0 + 8.0 * (1.0 - here));
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 14.0);
                    match sheet.page {
                        Page::General => general(ui, &mut sheet.prefs),
                        Page::Appearance => self.appearance_page(ui, &mut sheet),
                        Page::Layout => super::looks::layout_page(ui, &mut sheet.prefs),
                        Page::Hotkeys => self.hotkeys_page(ui, &mut sheet),
                        Page::Accessibility => accessibility(ui, &mut sheet.prefs),
                        Page::Stream => self.stream_page(ui, &mut sheet),
                        Page::Output => self.output_page(ui, &mut sheet),
                        Page::Audio => self.audio_page(ui, &mut sheet),
                        Page::Video => self.video_page(ui, &mut sheet),
                        Page::Advanced => self.advanced_page(ui, &mut sheet),
                    }
                    ui.add_space(12.0);
                });
            });
            // Where the user is in it is no change, nor is a key's field that is still empty.
            let mut now = Sheet { page: before.page, tab: before.tab, wanted: String::new(), find: String::new(), told: String::new(), layout: before.layout.clone(), choosing: None, ..sheet.clone() };
            now.keys.retain(|_, key| !key.is_empty());
            let changed = now != before;
            ui.painter().hline(page.left()..=page.right(), foot.top(), egui::Stroke::new(1.0, tone().raised));
            ui.scope_builder(egui::UiBuilder::new().id_salt("answers").max_rect(foot).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                for (n, name, can, fill) in [(0, "OK", true, Some(tone().select)), (2, "Apply", changed, None), (1, "Cancel", true, None)] {
                    if ui.add_enabled_ui(can, |ui| look::pill(ui, vec2(88.0, 28.0), None, name, name, fill)).inner.clicked() {
                        answer = Some(n);
                    }
                }
            });
        });
        match answer {
            Some(0) => self.take_over(sheet),
            Some(2) => {
                let (page, tab, wanted, find) = (sheet.page, sheet.tab, sheet.wanted.clone(), sheet.find.clone());
                self.take_over(sheet);
                self.open_settings();
                self.dialogs.sheet.iter_mut().for_each(|s| (s.page, s.tab, s.wanted, s.find) = (page, tab, wanted.clone(), find.clone()));
            }
            Some(_) => {}
            None if left && self.asking.is_none() => {}
            None => self.dialogs.sheet = Some(sheet),
        }
        if self.dialogs.sheet.is_none() {
            self.dialogs.setup = None;
        }
    }

    fn take_over(&mut self, mut sheet: Sheet) {
        for destination in &mut sheet.settings.destinations {
            // Nothing typed changes nothing.
            let Some(key) = sheet.keys.get(&destination.id).map(|k| k.trim()).filter(|k| !k.is_empty()) else { continue };
            match secret::seal(key) {
                Some(sealed) => destination.sealed = sealed,
                None => self.notice(format!("{}: {KEEPER} could not encrypt the stream key, so it was not saved.", destination.title())),
            }
        }
        if !self.busy() && sheet.canvas != self.project.canvas {
            self.project.resize(sheet.canvas);
        }
        if sheet.prefs.hidden != self.prefs.hidden {
            desk::hide_from_capture(self.window, sheet.prefs.hidden);
        }
        for (id, talk, hush) in sheet.pushes {
            self.project.input_mut(id).into_iter().for_each(|i| (i.audio.talk, i.audio.hush) = (talk, hush));
        }
        (sheet.settings.hotkeys, self.project.hotkeys) = sheet.hotkeys.iter().partition(|h| h.act.of().is_none());
        for ((there, wanted), (at, name)) in slots(&self.project).into_iter().zip(sheet.slots).zip(SLOTS.into_iter().enumerate()) {
            let source = |device| if at < DESKTOPS { Source::Desktop { device } } else { Source::Microphone { device } };
            match (there, wanted) {
                (Some((id, _)), None) => self.project.remove_input(id),
                (Some((id, _)), Some(device)) => self.project.input_mut(id).into_iter().for_each(|i| i.source = source(device.clone())),
                (None, Some(device)) => _ = self.project.add_global(name, source(device)),
                (None, None) => {}
            }
        }
        // One that had ended begins again, if it was put right.
        let same = |id: u64| self.settings.destinations.iter().find(|d| d.id == id) == sheet.settings.destinations.iter().find(|d| d.id == id);
        if let Some(broadcast) = &mut self.broadcast {
            let ended = broadcast.channels.iter().filter(|c| c.status.lock().unwrap().phase == Phase::Off).map(|c| c.id);
            ended.filter(|id| !same(*id)).collect::<Vec<_>>().into_iter().for_each(|id| broadcast.remove(id));
        }
        if sheet.prefs.ffmpeg != self.prefs.ffmpeg {
            ffmpeg::choose(&sheet.prefs.ffmpeg);
            self.devices.look_again();
        }
        // These have other ways, which may have been used since it was opened: hotkeys, or a program that controls.
        let (now, new) = (&self.prefs, &mut sheet.prefs);
        new.studio.on = now.studio.on;
        (new.camera, new.window, new.place, new.met_chat) = (now.camera, now.window, now.place, now.met_chat);
        (new.remote, new.timers) = (now.remote.clone(), now.timers.clone());
        if new.layout == sheet.layout {
            new.layout.clone_from(&now.layout);
        } else {
            // Panels that came up by themselves meanwhile are there too.
            new.layout.pages.clone_from(&now.layout.pages);
            new.layout = std::mem::take(&mut new.layout).mended();
            let was = |dock| sheet.layout.places.iter().any(|p| p.dock == dock && p.shown);
            now.layout.places.iter().filter(|p| p.shown && !was(p.dock)).for_each(|p| new.layout.show(p.dock));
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
        ui.label(quiet(format!("All that are switched on get the stream at the same time. {KEEPER} encrypts your keys and your logins so that only you can use them, on this computer.")));
        let backend = self.devices.backend();
        let mut gone = None;
        // To look sizes up in while they are changed.
        let all = sheet.settings.clone();
        for (at, destination) in sheet.settings.destinations.iter_mut().enumerate() {
            let key = sheet.keys.entry(destination.id).or_default();
            egui::Frame::new().fill(tone().sunk.gamma_multiply(0.6)).corner_radius(look::corners()).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.push_id(destination.id, |ui| {
                    if self.edit_destination(ui, destination, key, &Choices { backend: backend.as_deref(), settings: &all, canvas: sheet.canvas }) {
                        gone = Some(at);
                    }
                });
            });
        }
        if let Some(at) = gone {
            sheet.keys.remove(&sheet.settings.destinations.remove(at).id);
        }
        let nothing = Backend::default();
        let on: Vec<Coding> = sheet.settings.destinations.iter().filter(|d| d.on).map(|d| sheet.settings.coding(d, sheet.canvas, backend.as_deref().unwrap_or(&nothing))).collect();
        if on.len() > 1 {
            // With 160 for the sound.
            let rate: u32 = on.iter().map(|c| c.rate + 160).sum();
            let encoders = on.iter().enumerate().filter(|(n, c)| !on[..*n].contains(c)).count();
            let by = if encoders == 1 { "one encoder makes the picture for all of them".to_owned() } else { format!("{encoders} encoders work at the same time") };
            ui.label(quiet(format!("{} platforms together need {:.1} Mbit/s of upload, and {by}.", on.len(), rate as f32 / 1000.0)));
        }
    }

    /// Returns whether it should be removed.
    fn edit_destination(&mut self, ui: &mut Ui, destination: &mut Destination, key: &mut String, choices: &Choices) -> bool {
        // One that has ended can be put right while the others go on.
        let live = self.broadcast.as_ref().is_some_and(|b| b.channels.iter().any(|c| c.id == destination.id && c.status.lock().unwrap().phase != Phase::Off));
        let title = destination.title().to_owned();
        let gone = ui
            .horizontal(|ui| {
                look::switch(ui, &mut destination.on, &format!("Use {title}"));
                let (mark, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                look::platform_mark(ui.painter(), mark, destination.platform, 1.0);
                ui.label(RichText::new(&title).font(look::strong(13.5)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add_enabled_ui(!live, |ui| look::icon_button(ui, Icon::Remove, &format!("Remove {title}"))).inner.clicked()).inner
            })
            .inner;
        ui.add_enabled_ui(!live, |ui| {
            field(ui, "Name", |ui| ui.add(TextEdit::singleline(&mut destination.name).hint_text(destination.platform.name()).desired_width(ui.available_width()).char_limit(40)));
            if destination.platform != Platform::Other {
                self.edit_connection(ui, destination);
            }
            let by_key = !destination.account;
            by_key.then(|| field(ui, "Stream Key", |ui| {
                let saved = !destination.sealed.is_empty();
                let hint = if saved { "Saved. Paste another one to replace it" } else { "Paste it here" };
                let wide = ui.available_width() - if saved { 90.0 } else { 0.0 };
                let typed = ui.add(TextEdit::singleline(key).id_salt(destination.id).password(true).hint_text(hint).desired_width(wide).char_limit(500));
                if saved && ui.button("Forget It").clicked() {
                    destination.sealed.clear();
                }
                look::forget(ui, &typed);
                typed
            }));
            // Of an account, the platform itself says where to. Twitch has many places.
            if by_key || destination.platform == Platform::Twitch {
                self.edit_server(ui, destination);
            }
            let (platform, now) = (destination.platform, destination.way.clone());
            let best = format!("Best for {}", platform.name());
            let ways = [(Way::Best, best.as_str()), (Way::Shared, "As set on the page Output"), (Way::Own(Coding::default()), "Its own")];
            // Nobody knows what is best for a server of the user's own.
            let at = match now {
                Way::Best if platform != Platform::Other => 0,
                Way::Best | Way::Shared => 1,
                Way::Own(_) => 2,
            };
            field(ui, "Encoder Settings", |ui| {
                ComboBox::from_id_salt("way").width(280.0).selected_text(ways[at].1).show_ui(ui, |ui| {
                    for (n, (way, name)) in ways.iter().enumerate().skip(usize::from(platform == Platform::Other)) {
                        if ui.selectable_label(n == at, *name).clicked() && n != at {
                            // Its own begin as what it had.
                            let had = choices.settings.coding(destination, choices.canvas, choices.backend.unwrap_or(&Backend::default()));
                            destination.way = if n == 2 { Way::Own(had) } else { way.clone() };
                        }
                    }
                }).response
            });
            if let Way::Own(coding) = &mut destination.way {
                choices.stream(ui, coding, platform);
            }
        });
        field(ui, "", |ui| ui.add(egui::Label::new(quiet(choices.said(destination))).wrap()));
        if !destination.account {
            field(ui, "", |ui| ui.add(egui::Label::new(quiet(destination.platform.where_is_the_key())).wrap()));
        }
        match destination.address() {
            None if destination.platform == Platform::Other && destination.server.trim().is_empty() => {}
            None => _ = ui.colored_label(tone().warn, "The server has to look like rtmps://live.example.com/app"),
            Some(address) if !address.encrypted && !address.is_here() => {
                ui.colored_label(tone().warn, "This server is not encrypted: others on the way can read your key and your stream. Use rtmps:// if the platform has it.");
                ui.add_enabled_ui(!live, |ui| toggle(ui, &mut destination.unencrypted, "Stream to it all the same"));
            }
            Some(_) if destination.account && destination.own().is_none() && !destination.server.trim().is_empty() && destination.platform == Platform::Twitch => {
                _ = ui.colored_label(tone().warn, "This is not an encrypted server of Twitch. The key of your account only goes to those, so the nearest one is used.");
            }
            Some(_) => {}
        }
        gone
    }

    fn output_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        ui.horizontal(|ui| {
            for (tab, name) in Tab::ALL {
                if look::pill(ui, vec2(112.0, 28.0), None, name, name, (sheet.tab == tab).then_some(tone().select)).clicked() {
                    sheet.tab = tab;
                }
            }
        });
        ui.add_space(8.0);
        match sheet.tab {
            Tab::Streaming => self.streaming_tab(ui, sheet),
            Tab::Recording => self.recording_tab(ui, sheet),
            Tab::Audio => audio_tab(ui, &mut sheet.settings, self.busy()),
            Tab::Replay => self.replay_tab(ui, sheet),
        }
    }

    fn streaming_tab(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        let backend = self.devices.backend();
        let all = sheet.settings.clone();
        let choices = Choices { backend: backend.as_deref(), settings: &all, canvas: sheet.canvas };
        ui.add_enabled_ui(self.broadcast.is_none(), |ui| {
            field(ui, "Audio Track", |ui| {
                let all = (0..TRACKS).map(|n| ui.radio_value(&mut sheet.settings.stream_track, n, (n + 1).to_string()));
                all.reduce(|a, b| a | b).unwrap_or_else(|| ui.label(""))
            });
            heading(ui, "Streaming Quality");
            ui.label(quiet("This is for servers of your own, and for platforms that are set to it on the page Stream. All others get what is best for them."));
            let stream = &mut sheet.settings.stream;
            let sets = [("Slow internet", "720p, 2500 kbps", 720, 2500, Effort::Normal), ("Usual", "Full size, 6000 kbps", 0, 6000, Effort::Normal), ("Fast internet", "Full size, 9000 kbps, best picture", 0, 9000, Effort::High), ("Busy computer", "720p, 4000 kbps, little work", 720, 4000, Effort::Low)];
            let all = sets.map(|(name, about, height, rate, effort)| (name, about, (stream.height, stream.rate, stream.effort) == (height, rate, effort)));
            if let Some(n) = ready_made(ui, &all) {
                (stream.height, stream.rate, stream.effort) = (sets[n].2, sets[n].3, sets[n].4);
            }
            ui.push_id("stream", |ui| choices.stream(ui, &mut sheet.settings.stream, Platform::Other));
        });
    }

    fn replay_tab(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        let backend = self.devices.backend();
        ui.label(quiet("The last moments are always kept in memory, and written to a file when you save a replay: with its button, or with a hotkey."));
        ui.add_enabled_ui(self.replay.is_none(), |ui| {
            let replay = &mut sheet.settings.replay;
            field(ui, "", |ui| toggle(ui, &mut replay.on, "Enable Replay Buffer"));
            ui.add_enabled_ui(replay.on, |ui| {
                field(ui, "Maximum Replay Time", |ui| ui.add(DragValue::new(&mut replay.seconds).range(1..=6 * 3600).suffix(" s")));
                field(ui, "Maximum Memory", |ui| ui.add(DragValue::new(&mut replay.megabytes).range(16..=65_536).speed(8).suffix(" MB")));
            });
        });
        let settings = &sheet.settings;
        let take = backend.as_deref().and_then(|b| settings.recording(sheet.canvas, b).ok());
        if take.as_ref().is_some_and(|t| t.encoding.codec == Codec::Raw) {
            ui.colored_label(tone().warn, format!("There is no replay buffer with {}: nothing is encoded before the file is written. Choose H.264, H.265 or AV1 on the tab Recording.", settings.record.codec.name()));
        } else if let Some(Quality::Steady(rate)) = take.map(|t| t.encoding.quality) {
            let sound: u32 = settings.tracks.iter().enumerate().filter(|(n, _)| settings.record_tracks >> n & 1 == 1).map(|(_, t)| t.rate).sum();
            let needs = u64::from(settings.replay.seconds) * u64::from(rate / 1000 + sound) / 8000;
            let enough = needs <= u64::from(settings.replay.megabytes);
            ui.label(quiet(format!("It needs about {needs} MB of memory{}.", if enough { "" } else { ", so with less it is shorter" })));
        } else {
            ui.label(quiet("It has the format, the encoder and the tracks of recordings. If the memory is full, it is shorter."));
        }
    }

    fn recording_tab(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        let backend = self.devices.backend();
        let all = sheet.settings.clone();
        let choices = Choices { backend: backend.as_deref(), settings: &all, canvas: sheet.canvas };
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
            let settings = &mut sheet.settings;
            field(ui, "", |ui| toggle(ui, &mut settings.naming.no_spaces, "Generate File Name without Space"));
            field(ui, "Audio Track", |ui| {
                ui.horizontal(|ui| {
                    let was = settings.record_tracks;
                    tracks(ui, &mut settings.record_tracks, "recordings");
                    if settings.record_tracks == 0 {
                        settings.record_tracks = was;
                    }
                }).response
            });
            split(ui, &mut settings.split);
            field(ui, "", |ui| toggle(ui, &mut settings.record_stream, "Record what is streamed, with the same encoder"));
            let codec = if settings.record_stream { Codec::H264 } else { settings.record.codec };
            field(ui, "Recording Format", |ui| {
                ComboBox::from_id_salt("file").width(280.0).selected_text(settings.file.name()).show_ui(ui, |ui| {
                    for file in Container::ALL {
                        let fits = settings.record_stream || recorded(codec).is_ok_and(|r| r.files.contains(&file));
                        let one = ui.add_enabled_ui(fits, |ui| ui.selectable_value(&mut settings.file, file, file.name())).inner;
                        one.on_disabled_hover_text(format!("{} does not fit into it.", codec.name()));
                    }
                }).response
            });
            if !settings.record_stream {
                heading(ui, "Quality");
                let sets = [("Small files", "To keep a lot of them", 45, Effort::Normal), ("Good", "For most videos", 65, Effort::Normal), ("Best", "Hardly any loss, large files", 88, Effort::High), ("Busy computer", "Little work while you play", 65, Effort::Low)];
                let all = sets.map(|(name, about, quality, effort)| (name, about, !settings.steady && (settings.quality, settings.record.effort) == (quality, effort)));
                if let Some(n) = ready_made(ui, &all) {
                    (settings.steady, settings.quality, settings.record.effort) = (false, sets[n].2, sets[n].3);
                }
                ui.push_id("record", |ui| recording(ui, &choices, settings));
            }
        });
        if let Some(why) = backend.as_deref().and_then(|b| sheet.settings.recording(sheet.canvas, b).err()) {
            ui.colored_label(tone().warn, why);
        }
        ui.label(quiet(match sheet.settings.file {
            Container::Avi => "If the computer stops in the middle, an AVI file may be lost. MP4 and MKV can still be played.",
            _ => "If Umbercast is stopped in the middle, the file can still be played; the last seconds are missing.",
        }));
    }

    fn audio_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        let found = self.devices.found();
        heading(ui, "Global Audio Devices");
        ui.label(quiet("They are heard in every scene. A sound that belongs to one scene only is added there as a source."));
        for (at, slot) in sheet.slots.iter_mut().enumerate() {
            let list = found.heard(at < DESKTOPS);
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
        self.more_audio(ui, sheet, &found.speakers);
    }

    /// How the user hears sounds, and with which keys others do.
    fn more_audio(&self, ui: &mut Ui, sheet: &mut Sheet, speakers: &[Device]) {
        heading(ui, "Meters");
        field(ui, "Decay Rate", |ui| {
            let name = |decay: Decay| match decay {
                Decay::Fast => "Fast",
                Decay::Medium => "Medium",
                Decay::Slow => "Slow",
            };
            ComboBox::from_id_salt("decay").width(220.0).selected_text(name(sheet.prefs.decay)).show_ui(ui, |ui| {
                [Decay::Fast, Decay::Medium, Decay::Slow].into_iter().for_each(|d| _ = ui.selectable_value(&mut sheet.prefs.decay, d, name(d)));
            }).response
        });
        heading(ui, "Monitoring");
        field(ui, "Monitoring Device", |ui| {
            let monitor = &mut sheet.settings.monitor;
            let mine = if monitor.is_empty() { "Default" } else { speakers.iter().find(|d| d.id == *monitor).map_or("Not connected", |d| d.name.as_str()) };
            ComboBox::from_id_salt("monitoring").width(ui.available_width()).selected_text(mine).truncate().show_ui(ui, |ui| {
                ui.selectable_value(monitor, String::new(), "Default");
                for device in speakers {
                    ui.selectable_value(monitor, device.id.clone(), &device.name);
                }
            }).response
        });
        ui.label(quiet("Where you hear the sounds that are set to be monitored: Edit, Advanced Audio Properties."));
        heading(ui, "Push-to-talk and Push-to-mute");
        ui.label(quiet("The keys for them are on the page Hotkeys."));
        for (id, talk, hush) in &mut sheet.pushes {
            let Some(name) = self.project.input(*id).map(|i| i.name.as_str()) else { continue };
            for (push, what, title) in [(hush, "Push-to-mute", name), (talk, "Push-to-talk", "")] {
                field(ui, title, |ui| {
                    ui.horizontal(|ui| {
                        let on = ui.checkbox(&mut push.on, format!("Enable {what}"));
                        ui.ctx().accesskit_node_builder(on.id, |node| node.set_label(format!("Enable {what} for {name}")));
                        ui.add_enabled(push.on, DragValue::new(&mut push.delay).range(0..=LINGER).speed(5).suffix(" ms"));
                        ui.label(quiet("longer than the key is held"));
                    }).response
                });
            }
        }
    }

    fn video_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        heading(ui, "Size and Speed");
        if self.busy() {
            ui.label(quiet("These can be changed when nothing is recorded or streamed."));
        }
        ui.add_enabled_ui(!self.busy(), |ui| {
            let settings = &mut sheet.settings;
            let canvas = sheet.canvas;
            // As high as the canvas is written as 0.
            let sets = [("Sharp", "1080p, 60 FPS", 1080, 60), ("Smooth", "720p, 60 FPS", 720, 60), ("Light", "720p, 30 FPS, for older computers", 720, 30), ("Cinema", "1080p, 24 FPS", 1080, 24)].map(|(name, about, height, fps)| (name, about, if height < canvas.1 { height } else { 0 }, fps));
            let all = sets.map(|(name, about, height, fps)| (name, about, (settings.height, settings.fps) == (height, fps)));
            if let Some(n) = ready_made(ui, &all) {
                (settings.height, settings.fps) = (sets[n].2, sets[n].3);
            }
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
                    let (w, h) = Settings { height, ..Settings::default() }.size(0, canvas);
                    format!("{w}x{h}")
                };
                let combo = ComboBox::from_id_salt("height").width(220.0).selected_text(label(settings.height)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut settings.height, 0, label(0));
                    for height in HEIGHTS.into_iter().filter(|h| *h < canvas.1) {
                        ui.selectable_value(&mut settings.height, height, label(height));
                    }
                });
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

    fn advanced_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        if cfg!(windows) {
            heading(ui, "General");
            field(ui, "Process Priority", |ui| ui.checkbox(&mut sheet.settings.first, "Go before games while streaming or recording"));
            ui.label(quiet("An encoder that works on the processor needs it, or a heavy game takes its frames. Turn it off if the game stutters."));
        }
        heading(ui, "Recording");
        let naming = &mut sheet.settings.naming;
        field(ui, "Filename Formatting", |ui| ui.add(TextEdit::singleline(&mut naming.pattern).hint_text(USUAL).desired_width(ui.available_width()).char_limit(150))).on_hover_ui(|ui| {
            for (part, what) in PARTS {
                ui.label(format!("{part}  {what}"));
            }
        });
        let fps = sheet.settings.fps;
        field(ui, "", |ui| ui.add(egui::Label::new(quiet(format!("Now it would be: {}", sheet.settings.naming.name("", "", fps, sheet.canvas)))).truncate()));
        let replay = &mut sheet.settings.replay;
        field(ui, "Replay Prefix", |ui| ui.add(TextEdit::singleline(&mut replay.prefix).desired_width(220.0).char_limit(60)));
        field(ui, "Replay Suffix", |ui| ui.add(TextEdit::singleline(&mut replay.suffix).desired_width(220.0).char_limit(60)));
        heading(ui, "Stream Delay");
        ui.add_enabled_ui(self.broadcast.is_none(), |ui| {
            field(ui, "Duration", |ui| ui.add(DragValue::new(&mut sheet.settings.delay).range(0..=MOST_DELAY).speed(0.2).custom_formatter(|n, _| if n == 0.0 { "No delay".into() } else { format!("{n} s") })));
        });
        ui.label(quiet("Viewers see everything that much later. What waits is in memory, and not on the disk."));
        heading(ui, "Network");
        field(ui, "Slow Connection", |ui| ui.checkbox(&mut sheet.settings.adapt, "Lower the bitrate for as long as it is needed"));
        ui.label(quiet("Otherwise frames are dropped. It works with all encoders but those of FFmpeg. A recording with the same encoder keeps its quality."));
        heading(ui, "Hotkeys");
        field(ui, "Hotkey Focus Behavior", |ui| {
            let name = |when: When| match when {
                When::Always => "Never disable hotkeys",
                When::Behind => "Disable hotkeys when main window is in focus",
                When::InFront => "Disable hotkeys when main window is not in focus",
            };
            ComboBox::from_id_salt("focus").width(ui.available_width()).selected_text(name(sheet.prefs.hotkeys)).show_ui(ui, |ui| {
                [When::Always, When::Behind, When::InFront].into_iter().for_each(|w| _ = ui.selectable_value(&mut sheet.prefs.hotkeys, w, name(w)));
            }).response
        });
        heading(ui, "Files");
        let path = |ui: &mut Ui, text: String, button: &str| {
            let mut shown = text;
            ui.add(TextEdit::singleline(&mut shown).interactive(false).desired_width(ui.available_width() - 88.0));
            ui.add(egui::Button::new(button).min_size(vec2(82.0, 24.0)))
        };
        field(ui, "Settings Folder", |ui| {
            let open = path(ui, home().display().to_string(), "Open");
            if open.clicked() {
                _ = std::fs::create_dir_all(home());
                ask::open_folder(&home());
            }
            open
        });
        ui.label(quiet("Everything that Umbercast knows is in this folder, and stays on this computer."));
        heading(ui, "FFmpeg");
        let backend = self.devices.backend();
        let there = backend.as_ref().and_then(|b| b.ffmpeg.as_ref());
        ui.add_enabled_ui(!self.busy(), |ui| {
            field(ui, "Program", |ui| {
                let chosen = &sheet.prefs.ffmpeg;
                let shown = if chosen.as_os_str().is_empty() { there.map_or(String::new(), |f| f.file.display().to_string()) } else { chosen.display().to_string() };
                let browse = path(ui, shown, "Browse");
                if browse.clicked() {
                    self.ask(Purpose::Ffmpeg);
                }
                browse
            });
            if !sheet.prefs.ffmpeg.as_os_str().is_empty() {
                field(ui, "", |ui| {
                    let find = ui.button("Find It Automatically");
                    if find.clicked() {
                        sheet.prefs.ffmpeg.clear();
                    }
                    find
                });
            }
        });
        ui.label(quiet(match (&backend, there) {
            _ if sheet.prefs.ffmpeg != self.prefs.ffmpeg => "It is looked at when you press Apply.".to_owned(),
            (None, _) => "Looking for it".to_owned(),
            (_, Some(ffmpeg)) => {
                let does = if cfg!(windows) { "It encodes what Windows cannot, and writes MOV, WebM and AVI" } else { "It encodes, and it writes MOV, WebM and AVI" };
                format!("Version {}. {does}. It gets the picture and the sound, and never a stream key.", ffmpeg.version)
            }
            #[cfg(unix)]
            (_, None) => format!("Not found. Umbercast needs this free program to record and to stream. {}.", umbercast_win::ffmpeg::HELP),
            #[cfg(windows)]
            (_, None) => "Not found. Umbercast records and streams without it. With this free program from ffmpeg.org there are more codecs, such as ProRes, FFV1 and VP9, and MOV, WebM and AVI files.".to_owned(),
        }));
    }
}

/// What there is to choose from for an encoder.
struct Choices<'a> {
    /// Nothing until it is found.
    backend: Option<&'a Backend>,
    settings: &'a Settings,
    canvas: Size,
}

impl Choices<'_> {
    fn has(&self, codec: Codec) -> bool {
        self.backend.is_none_or(|b| b.has(codec))
    }

    fn makers(&self, codec: Codec) -> impl Iterator<Item = &Maker> {
        self.backend.into_iter().flat_map(|b| &b.makers).filter(move |m| m.codec == codec)
    }

    /// The encoder that would be used.
    fn maker(&self, coding: &Coding) -> Option<&Maker> {
        self.makers(coding.codec).find(|m| m.name == coding.by).or_else(|| self.makers(coding.codec).next())
    }

    /// Which codec it is, of a list in groups. Returns the one that was chosen.
    fn codec(&self, ui: &mut Ui, now: Codec, list: &[(Family, Codec)]) -> Option<Codec> {
        let mut chosen = None;
        field(ui, "Video Codec", |ui| {
            ComboBox::from_id_salt("codec").width(280.0).height(420.0).selected_text(now.name()).show_ui(ui, |ui| {
                for family in Family::ALL {
                    let mine: Vec<Codec> = list.iter().filter(|(f, _)| *f == family).map(|(_, c)| *c).collect();
                    if mine.is_empty() {
                        continue;
                    }
                    ui.label(quiet(family.name()));
                    for codec in mine {
                        let there = self.has(codec);
                        let one = ui.add_enabled_ui(there, |ui| ui.selectable_label(codec == now, codec.name())).inner;
                        if one.clicked() {
                            chosen = Some(codec);
                        }
                        if !there {
                            let ffmpeg = self.backend.is_some_and(|b| b.ffmpeg.is_some());
                            one.on_disabled_hover_text(if ffmpeg { "The FFmpeg on this computer has no encoder for it." } else { "It needs FFmpeg: see the page Advanced." });
                        }
                    }
                }
            }).response
        });
        chosen
    }

    /// Which of the encoders for its codec.
    fn encoder(&self, ui: &mut Ui, coding: &mut Coding) {
        let best = self.makers(coding.codec).next().map_or("Automatic".to_owned(), |m| format!("Automatic ({})", m.label()));
        let shown = match self.makers(coding.codec).find(|m| m.name == coding.by) {
            Some(maker) => maker.label(),
            None if coding.by.is_empty() => best.clone(),
            // Until they are found.
            None if self.backend.is_none() => coding.by.clone(),
            None => format!("{} is gone, so automatic", coding.by),
        };
        field(ui, "Video Encoder", |ui| {
            ComboBox::from_id_salt("encoder").width(280.0).selected_text(shown).show_ui(ui, |ui| {
                for (by, name) in std::iter::once((String::new(), best)).chain(self.makers(coding.codec).map(|m| (m.name.clone(), m.label()))) {
                    ui.selectable_value(&mut coding.by, by, name);
                }
            }).response
        });
        if self.maker(coding).and_then(|m| m.tool).is_some_and(|t| t.slow) {
            ui.label(quiet("This encoder is slow. Most computers cannot keep up with a large picture at 60 FPS, and what comes too late is left out."));
        }
    }

    /// How it works. `rate`: it has a steady one.
    fn details(&self, ui: &mut Ui, coding: &mut Coding, rate: bool) {
        field(ui, "Rescale Output", |ui| {
            let label = |height: u32| {
                let (w, h) = self.settings.size(height, self.canvas);
                if height == 0 { format!("No ({w}x{h})") } else { format!("{w}x{h}") }
            };
            ComboBox::from_id_salt("rescale").width(160.0).selected_text(label(coding.height)).show_ui(ui, |ui| {
                for height in std::iter::once(0).chain(HEIGHTS.into_iter().filter(|h| *h < self.canvas.1)) {
                    ui.selectable_value(&mut coding.height, height, label(height));
                }
            }).response
        });
        let tool = self.maker(coding).and_then(|m| m.tool);
        if rate && tool.is_none_or(|t| t.steady.is_some()) {
            field(ui, "Bitrate", |ui| ui.add(DragValue::new(&mut coding.rate).range(300..=200_000).speed(20).suffix(" kbps")));
        }
        if tool.is_none_or(|t| t.keyed) {
            field(ui, "Keyframe Interval", |ui| {
                let key = ui.add(DragValue::new(&mut coding.key).range(1..=10).speed(0.05).suffix(" s"));
                ui.label(quiet("Platforms want 2 s"));
                key
            });
        }
        if tool.is_none_or(|t| t.effort[0] != t.effort[2]) {
            field(ui, "Preset", |ui| {
                let name = |effort: Effort| match effort {
                    Effort::Low => "Fast, for a busy computer",
                    Effort::Normal => "Balanced",
                    Effort::High => "Best picture, takes longer",
                };
                ComboBox::from_id_salt("preset").width(200.0).selected_text(name(coding.effort)).show_ui(ui, |ui| {
                    [Effort::Low, Effort::Normal, Effort::High].into_iter().for_each(|e| _ = ui.selectable_value(&mut coding.effort, e, name(e)));
                }).response
            });
        }
    }

    /// Everything about a stream.
    fn stream(&self, ui: &mut Ui, coding: &mut Coding, platform: Platform) {
        let list: Vec<_> = STREAMED.iter().filter(|s| platform.takes(s.codec)).map(|s| (s.family, s.codec)).collect();
        if let Some(codec) = self.codec(ui, coding.codec, &list) {
            (coding.codec, coding.by) = (codec, String::new());
        }
        self.encoder(ui, coding);
        self.details(ui, coding, true);
    }

    /// In a few words, what a platform gets.
    fn said(&self, destination: &Destination) -> String {
        let nothing = Backend::default();
        let coding = self.settings.coding(destination, self.canvas, self.backend.unwrap_or(&nothing));
        let (w, h) = self.settings.size(coding.height, self.canvas);
        let by = self.maker(&coding).map_or(String::new(), |m| format!(" from {}", m.label()));
        format!("It gets {}{by}, {w}x{h}, {} FPS, {} kbps.", coding.codec.name(), destination.platform.fps(self.settings.fps), coding.rate)
    }
}

/// How the pictures of a recording are made.
fn recording(ui: &mut Ui, choices: &Choices, settings: &mut Settings) {
    let list: Vec<_> = RECORDED.iter().map(|r| (r.family, r.codec)).collect();
    if let Some(codec) = choices.codec(ui, settings.record.codec, &list) {
        settings.record_as(codec);
    }
    let Ok(entry) = recorded(settings.record.codec) else { return };
    choices.encoder(ui, &mut settings.record);
    let tool = choices.maker(&settings.record).and_then(|m| m.tool);
    if !entry.profiles.is_empty() {
        let names: Vec<&str> = entry.profiles.iter().map(|p| p.name).collect();
        field(ui, "Profile", |ui| {
            ComboBox::from_id_salt("profile").width(160.0).selected_text(settings.record.profile.as_str()).show_ui(ui, |ui| {
                names.into_iter().for_each(|name| _ = ui.selectable_value(&mut settings.record.profile, name.to_owned(), name));
            }).response
        });
    }
    let raw = entry.codec == Codec::Raw;
    let (steady, quality) = (!raw && tool.is_none_or(|t| t.steady.is_some()), !raw && tool.is_none_or(|t| t.scale != Scale::Fixed));
    if steady && quality {
        field(ui, "Rate Control", |ui| {
            let name = |steady: bool| if steady { "CBR, the same bitrate all the time" } else { "Quality, as much as the picture needs" };
            ComboBox::from_id_salt("control").width(280.0).selected_text(name(settings.steady)).show_ui(ui, |ui| {
                [false, true].into_iter().for_each(|steady| _ = ui.selectable_value(&mut settings.steady, steady, name(steady)));
            }).response
        });
    }
    choices.details(ui, &mut settings.record, settings.steady);
    if quality && !(steady && settings.steady) {
        field(ui, "Recording Quality", |ui| {
            ui.spacing_mut().slider_width = 200.0;
            let slider = ui.add(Slider::new(&mut settings.quality, 20..=95));
            ui.label(quiet(match settings.quality {
                ..=45 => "Small files",
                46..=75 => "Good, files of medium size",
                _ => "Hardly any loss, large files",
            }));
            slider
        });
    }
    if entry.lossless {
        ui.label(quiet("Nothing of the picture is lost, and the files are very large."));
    }
}

/// How the six tracks are encoded, and what they are called.
fn audio_tab(ui: &mut Ui, settings: &mut Settings, busy: bool) {
    if busy {
        ui.label(quiet("These can be changed when nothing is recorded or streamed."));
    }
    ui.add_enabled_ui(!busy, |ui| {
        for (n, track) in settings.tracks.iter_mut().enumerate() {
            heading(ui, &format!("Track {}", n + 1));
            field(ui, "Audio Bitrate", |ui| {
                ComboBox::from_id_salt(("rate", n)).width(120.0).selected_text(format!("{} kbps", track.rate)).show_ui(ui, |ui| {
                    for rate in SOUND_RATES {
                        ui.selectable_value(&mut track.rate, rate, format!("{rate} kbps"));
                    }
                }).response
            });
            field(ui, "Name", |ui| ui.add(TextEdit::singleline(&mut track.name).id_salt(("name", n)).desired_width(280.0).char_limit(60)));
        }
    });
    ui.label(quiet("Which sounds are in which track is set under Edit, Advanced Audio Properties."));
}

/// When a recording goes on in another file.
fn split(ui: &mut Ui, split: &mut Split) {
    field(ui, "Automatic File Splitting", |ui| {
        ui.horizontal(|ui| {
            let on = ui.checkbox(&mut split.on, "");
            ui.ctx().accesskit_node_builder(on.id, |node| node.set_label("Automatic File Splitting"));
            ui.add_enabled_ui(split.on, |ui| {
                let name = |by: By| match by {
                    By::Time => "Split by Time",
                    By::Size => "Split by Size",
                    By::Hand => "Only split manually",
                };
                ComboBox::from_id_salt("split").width(160.0).selected_text(name(split.by)).show_ui(ui, |ui| {
                    [By::Time, By::Size, By::Hand].into_iter().for_each(|by| _ = ui.selectable_value(&mut split.by, by, name(by)));
                });
                match split.by {
                    By::Time => _ = ui.add(DragValue::new(&mut split.minutes).range(1..=24 * 60).speed(0.1).suffix(" min")),
                    By::Size => _ = ui.add(DragValue::new(&mut split.megabytes).range(20..=1_000_000).speed(20).suffix(" MB")),
                    By::Hand => {}
                }
            });
        }).response
    });
}

fn accessibility(ui: &mut Ui, prefs: &mut Prefs) {
    heading(ui, "Ready-made Colors");
    let sets = [("Umbercast", Colors::default()), ("Color Blind Alternative", Colors::APART), ("Classic", Colors::CLASSIC), ("Neon", Colors::NEON)];
    let names = sets.map(|(name, colors)| (name, prefs.colors == colors));
    let clicked = cards(ui, 150.0, 62.0, &names, |ui, rect, n| {
        let c = &sets[n].1;
        look::short_text(ui.painter(), rect.min + vec2(12.0, 18.0), rect.width() - 20.0, sets[n].0, look::strong(13.0), tone().text);
        for (at, [r, g, b]) in [c.chosen, c.cropped, c.over, c.quiet, c.loud, c.hot].into_iter().enumerate() {
            ui.painter().circle_filled(rect.min + vec2(19.0 + 18.0 * at as f32, 43.0), 6.5, egui::Color32::from_rgb(r, g, b));
        }
        if names[n].1 {
            look::icon(ui.painter(), Rect::from_center_size(rect.right_bottom() - vec2(16.0, 19.0), vec2(16.0, 16.0)), Icon::Check, tone().line);
        }
    });
    if let Some(n) = clicked {
        prefs.colors = sets[n].1;
    }
    let colors = &mut prefs.colors;
    for (group, all) in [
        ("Colors of the Preview", [("Selected Source", &mut colors.chosen), ("Cropped Side", &mut colors.cropped), ("Source under the Mouse", &mut colors.over)]),
        ("Colors of the Meters", [("Normal", &mut colors.quiet), ("Loud", &mut colors.loud), ("Too Loud", &mut colors.hot)]),
    ] {
        heading(ui, group);
        for (name, rgb) in all {
            field(ui, name, |ui| ui.color_edit_button_srgb(rgb));
        }
    }
}

/// Begins a part of a page.
pub(super) fn heading(ui: &mut Ui, text: &str) {
    if ui.cursor().top() > ui.min_rect().top() + 1.0 {
        ui.add_space(10.0);
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0, tone().raised);
        ui.add_space(8.0);
    }
    ui.label(RichText::new(text).font(look::strong(14.0)));
    ui.add_space(2.0);
}

/// The settings that are looked for by name, and where they are.
const FIND: &[(Page, Option<Tab>, &str)] = &[
    (Page::General, None, "Automatically check for updates on startup"),
    (Page::General, None, "Automatically record when streaming"),
    (Page::General, None, "Source Alignment Snapping"),
    (Page::General, None, "Snap Sensitivity"),
    (Page::General, None, "Studio Mode"),
    (Page::General, None, "Projectors"),
    (Page::General, None, "Hide Umbercast windows from screen capture"),
    (Page::General, None, "Always On Top"),
    #[cfg(windows)]
    (Page::General, None, "Minimize to system tray"),
    (Page::Appearance, None, "Theme"),
    (Page::Appearance, None, "Colors"),
    (Page::Appearance, None, "Roundness"),
    (Page::Appearance, None, "Spacing"),
    (Page::Appearance, None, "Text Size"),
    (Page::Appearance, None, "Font"),
    (Page::Appearance, None, "Motion"),
    (Page::Appearance, None, "Size of Everything"),
    (Page::Layout, None, "Control Bar"),
    (Page::Layout, None, "Panels"),
    (Page::Layout, None, "Scenes as live pictures"),
    (Page::Layout, None, "Status bar with every number at the bottom"),
    (Page::Stream, None, "Platforms"),
    (Page::Output, Some(Tab::Streaming), "Streaming Quality"),
    (Page::Output, Some(Tab::Streaming), "Bitrate"),
    (Page::Output, Some(Tab::Streaming), "Keyframe Interval"),
    (Page::Output, Some(Tab::Recording), "Recording Path"),
    (Page::Output, Some(Tab::Recording), "Recording Quality"),
    (Page::Output, Some(Tab::Recording), "Recording Format"),
    (Page::Output, Some(Tab::Recording), "Automatic File Splitting"),
    (Page::Output, Some(Tab::Audio), "Audio Bitrate"),
    (Page::Output, Some(Tab::Replay), "Enable Replay Buffer"),
    (Page::Output, Some(Tab::Replay), "Maximum Replay Time"),
    (Page::Audio, None, "Global Audio Devices"),
    (Page::Audio, None, "Meters"),
    (Page::Audio, None, "Monitoring Device"),
    (Page::Audio, None, "Push-to-talk and Push-to-mute"),
    (Page::Video, None, "Base (Canvas) Resolution"),
    (Page::Video, None, "Output (Scaled) Resolution"),
    (Page::Video, None, "Common FPS Values"),
    (Page::Hotkeys, None, "Hotkeys"),
    (Page::Accessibility, None, "Colors of the Preview"),
    (Page::Accessibility, None, "Colors of the Meters"),
    #[cfg(windows)]
    (Page::Advanced, None, "Process Priority"),
    (Page::Advanced, None, "Filename Formatting"),
    (Page::Advanced, None, "Replay Prefix"),
    (Page::Advanced, None, "Stream Delay"),
    (Page::Advanced, None, "Slow Connection"),
    (Page::Advanced, None, "Hotkey Focus Behavior"),
    (Page::Advanced, None, "Settings Folder"),
    (Page::Advanced, None, "FFmpeg"),
];

/// In a window that is not as wide, pages are chosen by their icons.
const NARROW: f32 = 620.0;

/// The list of the pages, or what was found among all settings.
fn choose_page(ui: &mut Ui, sheet: &mut Sheet) {
    ui.spacing_mut().item_spacing.y = 2.0;
    let narrow = ui.available_width() < 100.0;
    if narrow {
        sheet.find.clear();
        return pages(ui, sheet, true);
    }
    let search = ui.add(TextEdit::singleline(&mut sheet.find).hint_text("Find a setting").desired_width(ui.available_width()).margin(vec2(8.0, 6.0)).background_color(tone().raised).char_limit(60));
    ui.ctx().accesskit_node_builder(search.id, |node| node.set_label("Find a setting"));
    ui.add_space(8.0);
    let wanted = sheet.find.trim().to_lowercase();
    if !wanted.is_empty() {
        let found: Vec<_> = FIND.iter().filter(|(page, _, name)| name.to_lowercase().contains(&wanted) || page.name().to_lowercase().contains(&wanted)).collect();
        if found.is_empty() {
            ui.label(quiet("Nothing has this name."));
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (page, tab, name) in found {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name}, {}", page.name())));
                let warm = look::eased(ui.ctx(), response.id, response.hovered() || response.has_focus());
                ui.painter().rect_filled(rect, look::corners(), tone().raised.gamma_multiply(warm));
                look::short_text(ui.painter(), rect.min + vec2(8.0, 13.0), rect.width() - 14.0, name, look::plain(13.0), tone().text);
                look::short_text(ui.painter(), rect.min + vec2(8.0, 29.0), rect.width() - 14.0, page.name(), look::plain(11.0), tone().dim);
                if response.clicked() {
                    (sheet.page, sheet.tab, sheet.choosing) = (*page, tab.unwrap_or(sheet.tab), None);
                }
            }
        });
        return;
    }
    pages(ui, sheet, false);
}

/// On a low screen not all of them are seen at once.
fn pages(ui: &mut Ui, sheet: &mut Sheet, narrow: bool) {
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| page_list(ui, sheet, narrow));
}

fn page_list(ui: &mut Ui, sheet: &mut Sheet, narrow: bool) {
    let mut rows = Vec::new();
    for group in Page::GROUPS {
        for page in group {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, sheet.page == *page, page.name()));
            let response = if narrow { response.on_hover_text(page.name()) } else { response };
            if response.clicked() {
                (sheet.page, sheet.choosing) = (*page, None);
            }
            if response.gained_focus() {
                response.scroll_to_me(None);
            }
            rows.push((*page, rect, response));
        }
        ui.add_space(10.0);
    }
    // What is chosen glides from one to the other.
    let first = rows[0].1.top();
    if let Some((_, rect, response)) = rows.iter().find(|(page, ..)| *page == sheet.page) {
        let top = first + look::glide(ui.ctx(), Id::unique("page"), rect.top() - first);
        ui.painter().rect_filled(rect.translate(vec2(0.0, top - rect.top())), look::corners(), tone().select);
        look::focus_ring(ui, *rect, response);
    }
    for (page, rect, response) in rows {
        let on = look::eased(ui.ctx(), response.id, page == sheet.page || response.hovered() || response.has_focus());
        let ink = tone().dim.lerp_to_gamma(tone().text, on);
        look::icon(ui.painter(), Rect::from_center_size(pos2(if narrow { rect.center().x } else { rect.left() + 18.0 }, rect.center().y), vec2(16.0, 16.0)), page.icon(), ink);
        if !narrow {
            look::short_text(ui.painter(), pos2(rect.left() + 36.0, rect.center().y), rect.width() - 40.0, page.name(), look::plain(13.0), ink);
        }
        if page != sheet.page {
            look::focus_ring(ui, rect, &response);
        }
    }
}

fn general(ui: &mut Ui, prefs: &mut Prefs) {
    heading(ui, "Updates");
    toggle(ui, &mut prefs.updates, "Automatically check for updates on startup").on_hover_text("Asks GitHub for the newest version. Nothing about you is sent.");
    heading(ui, "Output");
    toggle(ui, &mut prefs.ask_start_stream, "Show confirmation dialog when starting streams");
    toggle(ui, &mut prefs.ask_stop_stream, "Show confirmation dialog when stopping streams");
    toggle(ui, &mut prefs.ask_stop_record, "Show confirmation dialog when stopping recordings");
    toggle(ui, &mut prefs.record_streams, "Automatically record when streaming");
    ui.add_enabled_ui(prefs.record_streams, |ui| ui.indent("keep", |ui| toggle(ui, &mut prefs.keep_recording, "Keep recording when stream stops")));
    toggle(ui, &mut prefs.replay_streams, "Automatically start replay buffer when streaming");
    ui.add_enabled_ui(prefs.replay_streams, |ui| ui.indent("keep replay", |ui| toggle(ui, &mut prefs.keep_replay, "Keep replay buffer active when stream stops")));
    heading(ui, "Source Alignment Snapping");
    toggle(ui, &mut prefs.snap.on, "Enable");
    ui.add_enabled_ui(prefs.snap.on, |ui| {
        toggle(ui, &mut prefs.snap.edges, "Snap Sources to edge of screen");
        toggle(ui, &mut prefs.snap.centre, "Snap Sources to horizontal and vertical center");
        toggle(ui, &mut prefs.snap.sources, "Snap Sources to other sources");
        field(ui, "Snap Sensitivity", |ui| ui.add(Slider::new(&mut prefs.snap.reach, 1.0..=50.0).max_decimals(0)));
    });
    heading(ui, "Studio Mode");
    toggle(ui, &mut prefs.studio.double, "Transition to scene when double-clicked");
    toggle(ui, &mut prefs.studio.stacked, "Enable portrait/vertical layout");
    toggle(ui, &mut prefs.studio.names, "Show preview/program labels");
    heading(ui, "Projectors");
    toggle(ui, &mut prefs.projectors.hide_pointer, "Hide cursor over projectors");
    toggle(ui, &mut prefs.projectors.on_top, "Make projectors always on top");
    toggle(ui, &mut prefs.projectors.keep, "Save projectors on exit");
    heading(ui, "Window");
    toggle(ui, &mut prefs.hidden, "Hide Umbercast windows from screen capture");
    if cfg!(target_os = "macos") {
        ui.label(quiet("From macOS 15.4 on, only Umbercast leaves them out. Other programs that capture this display still see them."));
    }
    toggle(ui, &mut prefs.on_top, "Always On Top");
    if cfg!(windows) {
        toggle(ui, &mut prefs.tray, "Minimize to system tray").on_hover_text("Minimized, Umbercast is an icon beside the clock and not in the taskbar. Click it to get the window back. Right-click it to stream or record.");
    }
}
