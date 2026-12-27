//! The window without a window: what a user does to it, and pictures of it.

use umbercast_win::encode::Backend;
use egui::accesskit::NodeId;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use umbercast_core::geometry::Rect as Room;
use umbercast_core::keys::{Held, Hotkey};
use umbercast_core::project::{Game, Media, Monitor, Pick, Project, Source, Text};
use umbercast_win::gpu::Gpu;
use umbercast_win::show::Brush;

use super::deck::Tool;
use super::dialogs::Sure;
use super::docks::{Area, Dock};
use super::settings::Page;
use super::*;
use crate::accounts::tests::Pretend;
use crate::remote::tests::Deck;
use serde_json::{Value, json};
use crate::reel::Phase;
use crate::settings::{Decay, Destination, Motion, Platform, Way, When};
use crate::stage::Shows;
use crate::look::window::Textures;

thread_local! {
    /// What is held on the keyboard, as far as these tests know. The real one is the user's.
    static HELD: std::cell::Cell<Option<Combo>> = const { std::cell::Cell::new(None) };
    /// The title of the window in front, which is not that of the user's.
    static FRONT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

const CTRL: Held = Held { ctrl: true, alt: false, shift: false, win: false };

impl Drop for Stand {
    fn drop(&mut self) {
        self.desk.finish();
        self.desk.saver = Saver::new(PathBuf::new());
        _ = std::fs::remove_dir_all(&self.home);
    }
}

struct Stand {
    /// The platforms, which are not there.
    web: Arc<Pretend>,
    gpu: Gpu,
    ctx: egui::Context,
    desk: Desk,
    textures: Textures,
    brush: Brush,
    home: PathBuf,
    size: (u32, u32),
    scale: f32,
    /// Whose window is shown in place of the main one, which is minimized then.
    projector: Option<u64>,
    /// What there is to press, and where.
    there: HashMap<NodeId, (String, Rect)>,
    /// What of it takes keys.
    takes_keys: Vec<NodeId>,
    events: Vec<Event>,
    modifiers: Modifiers,
    begun: Instant,
}

impl Stand {
    fn new(project: Project, settings: Settings) -> Self {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self::again(std::env::temp_dir().join(format!("umbercast-ui-{}-{n}", std::process::id())), project, settings)
    }

    /// Where Umbercast has been before.
    fn again(home: PathBuf, project: Project, settings: Settings) -> Self {
        let gpu = Gpu::new().unwrap();
        let studio = Studio::start(&gpu, &project, 60, home.join("Browser"), || {}).unwrap();
        let ctx = egui::Context::default();
        look::dress(&ctx, &look::Theme::default(), 0.0);
        ctx.enable_accesskit();
        let web = Arc::new(Pretend::default());
        let mut this = Self {
            web: web.clone(),
            home: home.clone(),
            desk: Desk::new(studio, (Prefs { motion: Some(Motion::Off), ..Prefs::default() }, project, settings), Log::begin(&home), home, 0, Vec::new(), web),
            brush: Brush::new(&gpu).unwrap(),
            gpu,
            ctx,
            textures: Textures::default(),
            size: (1280, 800),
            scale: 1.0,
            projector: None,
            there: HashMap::new(),
            takes_keys: Vec::new(),
            events: Vec::new(),
            modifiers: Modifiers::NONE,
            begun: Instant::now(),
        };
        #[cfg(target_os = "linux")]
        {
            *umbercast_win::page::HELPER.lock().unwrap() = &["ui::tests::pages_helper", "--exact", "--ignored"];
        }
        this.desk.any_key = || HELD.get();
        this.desk.front = || FRONT.with_borrow(Clone::clone);
        #[cfg(windows)]
        {
            this.desk.open_camera = |gpu| Ok((umbercast_win::camera::Camera::open(gpu, &camera_place())?, true));
        }
        #[cfg(unix)]
        {
            this.desk.open_camera = |_| Err("There is no camera in tests.".into());
        }
        this.desk.prepare_camera = || None;
        this.desk.obs = this.home.join("OBS");
        this.wait(4);
        // A busy computer takes longer for the first one.
        this.until("a first picture", |d| d.studio.view().program.is_some());
        this
    }

    /// Holds keys for a moment while hotkeys are chosen.
    fn hold(&mut self, combo: Combo) {
        self.wait(2);
        HELD.set(Some(combo));
        self.wait(3);
        HELD.set(None);
        self.wait(3);
    }

    /// Presses a hotkey, as if from another program.
    fn hot(&mut self, combo: Combo) {
        self.desk.key(combo.key, true, combo.held);
        self.desk.key(combo.key, false, combo.held);
        self.wait(2);
    }

    fn frame(&mut self, to: Option<&std::path::Path>) {
        std::thread::sleep(Duration::from_millis(16));
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.size.0 as f32, self.size.1 as f32) / self.scale)),
            time: Some(self.begun.elapsed().as_secs_f64()),
            events: std::iter::once(Event::ModifiersChanged(self.modifiers)).chain(self.events.drain(..)).collect(),
            focused: true,
            viewports: std::iter::once((egui::ViewportId::ROOT, egui::ViewportInfo { native_pixels_per_point: Some(self.scale), ..Default::default() })).collect(),
            ..Default::default()
        };
        if self.projector.is_some() {
            self.desk.unseen();
        }
        let mut out = self.ctx.run_ui(input, |ui| match self.projector {
            Some(id) => self.desk.projector(ui, id),
            None => self.desk.show(ui),
        });
        if let Some(update) = std::mem::take(&mut out.platform_output).accesskit_update {
            self.there.clear();
            self.takes_keys = update.nodes.iter().filter(|(_, node)| node.supports_action(egui::accesskit::Action::Focus)).map(|(id, _)| *id).collect();
            for (id, node) in update.nodes {
                if let (Some(name), Some(b)) = (node.label().or(node.value()), node.bounds()) {
                    let rect = Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                    self.there.insert(id, (name.to_owned(), rect));
                }
            }
        }
        let canvas = self.gpu.canvas(self.size).unwrap();
        let (brush, background) = (&mut self.brush, egui::Rgba::from(look::tone().window).to_array());
        self.textures.draw(&self.gpu, &self.ctx, out, self.size, &self.desk.pictures, |scale, pieces| brush.paint(&canvas, background, scale, pieces)).unwrap();
        if let Some(to) = to {
            let pixels = self.gpu.read(&canvas).unwrap();
            let mut data = format!("P6 {} {} 255\n", self.size.0, self.size.1).into_bytes();
            data.extend(pixels.chunks(4).flat_map(|p| [p[2], p[1], p[0]]));
            std::fs::write(to, data).unwrap();
        }
    }

    fn wait(&mut self, frames: usize) {
        (0..frames).for_each(|_| self.frame(None));
    }

    fn find(&self, name: &str) -> Option<Pos2> {
        self.there.values().find(|(n, _)| n == name).map(|(_, r)| r.center())
    }

    /// Where pictures of the window go, for those who want to look at them.
    fn shots(&self) -> PathBuf {
        let shots = std::env::var_os("UMBERCAST_SHOTS").map_or_else(|| self.home.clone(), PathBuf::from);
        std::fs::create_dir_all(&shots).unwrap();
        shots
    }

    fn at(&self, name: &str) -> Pos2 {
        self.find(name).unwrap_or_else(|| panic!("no {name:?} among {:?}", self.there.values().map(|t| &t.0).collect::<Vec<_>>()))
    }

    /// Of those with this name, the one that is closest to a place.
    fn near(&self, name: &str, to: Pos2) -> Pos2 {
        let all = self.there.values().filter(|(n, _)| n == name).map(|(_, r)| r.center());
        all.min_by(|a, b| a.distance(to).total_cmp(&b.distance(to))).unwrap()
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        self.events.push(Event::PointerMoved(pos));
        self.events.push(Event::PointerButton { pos, button, pressed, modifiers: self.modifiers });
        self.wait(1);
    }

    fn press(&mut self, pos: Pos2) {
        self.button(pos, PointerButton::Primary, true);
        self.button(pos, PointerButton::Primary, false);
        self.wait(2);
    }

    fn click(&mut self, name: &str) {
        self.press(self.at(name));
    }

    /// Opens a page of the settings. Its name can be on the page that is open, too.
    fn page(&mut self, name: &str) {
        self.press(self.near(name, egui::pos2(0.0, 0.0)));
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.button(from, PointerButton::Primary, true);
        for step in 1..=5 {
            self.events.push(Event::PointerMoved(from + (to - from) * (step as f32 / 5.0)));
            self.wait(1);
        }
        self.button(to, PointerButton::Primary, false);
        self.wait(2);
    }

    /// Presses the key that takes away what is chosen, and says that it is wanted.
    fn remove_with(&mut self, key: Key) {
        self.key(key, Modifiers::NONE);
        self.wait(2);
        self.click("Remove");
        self.wait(1);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        // As it comes from Windows.
        let modifiers = Modifiers { command: modifiers.ctrl, ..modifiers };
        self.modifiers = modifiers;
        for pressed in [true, false] {
            self.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
        }
        self.wait(1);
        self.modifiers = Modifiers::NONE;
        self.wait(2);
    }

    fn write(&mut self, text: &str) {
        self.events.push(Event::Text(text.into()));
        self.wait(1);
    }

    /// As a screen reader does it.
    fn focus(&mut self, name: &str) {
        let (target_node, _) = self.there.iter().find(|(id, (n, _))| n == name && self.takes_keys.contains(id)).unwrap_or_else(|| panic!("no {name:?}"));
        let request = egui::accesskit::ActionRequest { action: egui::accesskit::Action::Focus, target_tree: egui::accesskit::TreeId::ROOT, target_node: *target_node, data: None };
        self.events.push(Event::AccessKitActionRequest(request));
        self.wait(2);
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&Desk) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !done(&self.desk) {
            assert!(Instant::now() < until, "{what}: {:?}", self.desk.notices);
            self.wait(1);
        }
    }

    /// Adds a source of this kind as it comes.
    fn add(&mut self, kind: &str) -> Id {
        self.click("Add Source");
        self.click(kind);
        self.click("Add");
        self.wait(3);
        self.click("OK");
        self.desk.chosen.expect("the new one is chosen")
    }

    fn records(&mut self) {
        self.click("Record");
        self.recorded();
    }

    fn recorded(&mut self) {
        self.until("it records", |d| d.recording.as_ref().is_some_and(|r| r.status.lock().unwrap().phase == Phase::On));
    }

    /// Ends the recording and takes its file away.
    fn over(&mut self) {
        let file = self.desk.recording.as_ref().unwrap().file();
        self.desk.finish();
        std::fs::remove_file(&file).unwrap();
        _ = std::fs::remove_dir(file.parent().unwrap());
    }

    /// Where a point of the canvas is in the window.
    fn on_canvas(&self, x: f32, y: f32) -> Pos2 {
        let (_, room) = self.there.values().find(|(n, _)| n == "Preview").unwrap();
        let (w, h) = (self.desk.project.canvas.0 as f32, self.desk.project.canvas.1 as f32);
        let inner = room.shrink(4.0);
        let scale = (inner.width() / w).min(inner.height() / h);
        Rect::from_center_size(inner.center(), vec2(w, h) * scale).min + vec2(x, y) * scale
    }
}

impl Desk {
    fn keep_scale_for_test(&mut self, old: &Text, new: &Text) {
        let id = self.project.inputs[0].id;
        self.keep_scale(id, old, new);
    }
}

fn quiet_project() -> Project {
    Project::new((1920, 1080))
}

fn folder() -> Settings {
    Settings { folder: std::env::temp_dir().join(format!("umbercast-ui-films-{}", std::process::id())), ..Settings::default() }
}

/// Where the camera of a test is: other programs do not look there.
#[cfg(windows)]
fn camera_place() -> String {
    format!("Local\\Umbercast-Test-Ui-{}", std::process::id())
}

#[test]
fn a_newer_version_is_offered_fetched_and_started() {
    let mut s = Stand::new(quiet_project(), Settings::default());
    let until = |s: &mut Stand, name: &str| {
        for _ in 0..200 {
            if s.find(name).is_some() {
                return;
            }
            s.frame(None);
        }
        s.at(name);
    };
    use crate::update::tests::{FROM, release};
    s.web.answer(FROM, 200, json!([release("0.9.0", b"setup")]));
    s.click("Help");
    s.click("Check for Updates");
    until(&mut s, &format!("Umbercast {} is the newest version.", env!("CARGO_PKG_VERSION")));
    s.click("Close");

    s.web.forget(FROM);
    s.web.answer(FROM, 200, json!([release("99.0.0", b"setup"), release("98.5.0", b"setup")]));
    s.desk.installed = || false;
    s.desk.look_for_update(false);
    until(&mut s, "Open the Page");
    s.click("Skip This Version");
    s.desk.look_for_update(false);
    s.wait(30);
    assert!(s.find("Open the Page").is_none(), "nobody wants to hear of this one again");
    s.click("Help");
    s.click("Check for Updates");
    until(&mut s, "Open the Page");
    s.click("Open the Page");
    assert_eq!(*s.web.pages.lock().unwrap(), ["https://github.com/MidnightKingg/Umbercast/releases/tag/v99.0.0"]);

    s.desk.installed = || true;
    s.desk.start_update = |setup| {
        assert_eq!(std::fs::read(setup).unwrap(), b"setup");
        Ok(())
    };
    s.desk.look_for_update(true);
    until(&mut s, "Update Now");
    for new in ["What's New", "Version 99.0.0", "Version 98.5.0", "Better sound", "The mixer remembers its size, and mute works for all tracks at once."] {
        s.at(new);
    }
    let shots = s.shots();
    s.wait(10);
    s.frame(Some(&shots.join("update.ppm")));
    *s.web.file.lock().unwrap() = b"evil!".to_vec();
    s.click("Update Now");
    until(&mut s, "What came is not what GitHub says it should be, so it was thrown away. Try again.");
    assert!(!s.desk.closed());
    *s.web.file.lock().unwrap() = b"setup".to_vec();
    s.click("Update Now");
    for _ in 0..200 {
        if !s.desk.closed() {
            s.frame(None);
        }
    }
    assert!(s.desk.closed(), "the setup waits for that");
    crate::update::tidy();
}

#[test]
fn a_tip_and_the_source_code_open_in_the_browser() {
    let mut s = Stand::new(Project::new((1280, 720)), Settings::default());
    s.click("Leave a tip for the maker of Umbercast");
    s.click("Help");
    s.click("Leave a Tip");
    s.click("Help");
    s.click("About");
    s.click("Leave a tip");
    s.click("Source code");
    let tip = "https://streamelements.com/midnightkingg/tip";
    assert_eq!(*s.web.pages.lock().unwrap(), [tip, tip, tip, "https://github.com/MidnightKingg/Umbercast"]);
}

#[test]
#[cfg(windows)]
fn the_virtual_camera_shows_what_is_chosen_and_nothing_else() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [200, 200, 200], seen: 1.0 }, project.whole());
    let first = project.current;
    let second = project.add_scene();
    project.current = second;
    let dark = project.add_input(Source::Color { rgb: [0, 0, 0], seen: 1.0 }, project.whole());
    let dark = project.layer(dark).unwrap().input;
    project.current = first;
    let mut s = Stand::new(project, folder());
    // The brightness of its picture, as another program reads it.
    let (mut reader, mut bytes) = (umbercast_win::camera::Reader::new(&camera_place()), Vec::new());
    let mut seen = move || reader.read(&mut bytes).map(|size| (size, bytes[bytes.len() / 3]));
    let near = |is: Option<(Size, u8)>, light: u8| is.is_some_and(|(size, is)| size == (1920, 1080) && is.abs_diff(light) <= 1);
    assert_eq!(seen(), None);
    s.click("Virtual Camera");
    assert!(s.desk.notices.iter().any(|n| n.contains("Umbercast Virtual Camera")));
    s.desk.notices.clear();
    s.until("the program", |_| near(seen(), 188));
    // Hidden, it is as large as before, so that the other program notices nothing.
    s.desk.act(Act::HideAll);
    s.until("nothing to see", |_| near(seen(), 16));
    s.desk.act(Act::ShowAll);
    s.until("the program again", |_| near(seen(), 188));
    // It also goes on while nobody looks at the window.
    s.desk.studio.shared.watched.store(false, std::sync::atomic::Ordering::Relaxed);
    let frames = || s.desk.studio.shared.frames.load(std::sync::atomic::Ordering::Relaxed);
    let before = frames();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(frames() - before > 10, "{}", frames() - before);
    s.desk.studio.shared.watched.store(true, std::sync::atomic::Ordering::Relaxed);

    s.wait(4);
    s.click("Configure Virtual Camera");
    s.wait(4);
    s.press(s.at("Output Type") + egui::vec2(200.0, 0.0));
    s.wait(10);
    s.click("Source");
    s.wait(10);
    s.press(s.at("Output Selection") + egui::vec2(200.0, 0.0));
    s.wait(10);
    let file = s.shots().join("camera.ppm");
    s.frame(Some(&file));
    let name = s.desk.project.input(dark).unwrap().name.clone();
    let last = s.near(&name, egui::pos2(640.0, 480.0));
    s.press(last);
    s.click("Close");
    assert_eq!(s.desk.prefs.camera, Shows::Source(dark));
    s.until("a source of another scene", |_| near(seen(), 16));
    // What it shows is gone: it does not show something else.
    s.desk.project.remove_scene(second);
    s.until("the end", |desk| !desk.camera_on());
    assert_eq!(seen(), None);
    assert!(s.desk.notices.iter().any(|n| n.contains("turned off")) && s.desk.prefs.camera == Shows::Program);
}

/// As on Linux, where the system asks for a password first: the window goes on while it does.
#[test]
fn the_window_waits_for_nobody_who_adds_the_camera() {
    let mut s = Stand::new(quiet_project(), folder());
    let mut deck = with_a_deck(&mut s, false);
    s.desk.open_camera = |_| Err("It was tried.".into());
    s.desk.prepare_camera = || {
        Some(std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            Ok(())
        }))
    };
    s.click("Virtual Camera");
    assert!(s.desk.camera_comes.is_some() && s.desk.notices.is_empty() && s.desk.said.contains("asks you"));
    // Once more changes nothing.
    s.desk.prepare_camera = || panic!("it was asked already");
    s.desk.start_camera();
    s.until("it is tried once that is done", |d| d.notices.iter().any(|n| n == "It was tried."));
    s.desk.notices.clear();
    s.desk.prepare_camera = || Some(std::thread::spawn(|| Err("You said no.".into())));
    asked(&mut s, &mut deck, "StartVirtualCam", Value::Null).expect("it is not told that it failed before the user has answered");
    s.until("why there is none", |d| d.notices.iter().any(|n| n == "You said no."));
    assert!(s.desk.camera_comes.is_none() && !s.desk.camera_on());
}

/// The device takes no pictures. It has to be one that is always there.
#[cfg(target_os = "linux")]
#[test]
fn a_camera_that_fails_is_turned_off_and_says_so() {
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.open_camera = |gpu| Ok((umbercast_win::camera::Camera::over(gpu, umbercast_win::camera::NAME.into(), std::fs::File::open("/dev/null").unwrap()), false));
    s.click("Virtual Camera");
    s.until("it says so", |d| d.notices.iter().any(|n| n.starts_with("The virtual camera stopped: ")));
    assert!(!s.desk.camera_on());
}

/// A program that asks from another thread, as they do, while the window goes on.
fn asked(s: &mut Stand, deck: &mut Deck, kind: &str, data: Value) -> Result<Value, u64> {
    let id = deck.ask(kind, data);
    let answer = std::thread::scope(|t| {
        let waits = t.spawn(|| deck.answer(&id));
        while !waits.is_finished() {
            s.wait(1);
        }
        waits.join().unwrap()
    });
    let status = &answer["requestStatus"];
    if status["result"] == true { Ok(answer["responseData"].clone()) } else { Err(status["code"].as_u64().unwrap()) }
}

/// Turned on in its dialog, with a port that nobody has.
fn with_a_deck(s: &mut Stand, packed: bool) -> Deck {
    s.desk.listen(Arc::new(|| ()));
    s.click("Tools");
    s.click("WebSocket Server Settings");
    s.wait(4);
    s.click("Enable WebSocket server");
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let serving = s.desk.dialogs.remote.as_mut().unwrap();
    let password = serving.password.clone();
    assert_eq!((password.len(), serving.port), (20, 4455));
    serving.port = port;
    s.click("OK");
    assert!(s.desk.dialogs.remote.is_none() && s.desk.prefs.remote.on);
    // The password is nowhere as it is.
    assert!(!serde_json::to_string(&s.desk.prefs).unwrap().contains(&password));
    let deck = Deck::enter(port, &password, packed, None).ok().unwrap();
    s.wait(3);
    deck
}

#[test]
fn a_stream_deck_sees_and_changes_the_scenes() {
    let mut project = quiet_project();
    let first = project.current;
    let red = project.add_input(Source::Color { rgb: [255, 0, 0], seen: 1.0 }, project.whole());
    let mic = project.add_input(Source::Microphone { device: None }, project.whole());
    let mic = project.layer(mic).unwrap().input;
    let input = project.layer(red).unwrap().input;
    project.add_filter(input, "Look", Kind::Invert);
    let second = project.add_scene();
    project.rename_scene(second, "Chat");
    project.current = first;
    project.transition.transition = project.transitions.iter().find(|t| t.name == "Cut").unwrap().id;
    let (red_name, mic_name) = (project.input(input).unwrap().name.clone(), project.input(mic).unwrap().name.clone());
    let mut s = Stand::new(project, folder());
    let mut deck = with_a_deck(&mut s, true);

    let version = asked(&mut s, &mut deck, "GetVersion", Value::Null).unwrap();
    // Everything that is said to be there is there, and what holds keys or writes files is not.
    let all: Vec<String> = version["availableRequests"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_owned()).collect();
    assert!(all.len() > 80);
    for kind in all.iter().filter(|k| !k.starts_with("Start") && !k.starts_with("Toggle") && !k.starts_with("Trigger") && *k != "Sleep") {
        assert_ne!(asked(&mut s, &mut deck, kind, json!({})), Err(204), "{kind}");
    }
    for kind in ["GetStreamServiceSettings", "SetStreamServiceSettings", "GetInputSettings", "SetInputSettings", "SetRecordDirectory", "SaveSourceScreenshot", "GetProfileParameter", "SetProfileParameter", "CreateInput", "CallVendorRequest", "Nonsense", "OpenInputNonsense", "GetSceneNonsense"] {
        assert_eq!(asked(&mut s, &mut deck, kind, json!({ "inputName": red_name, "sceneName": "Chat" })), Err(204), "{kind}");
    }
    deck.events.clear();

    let list = asked(&mut s, &mut deck, "GetSceneList", Value::Null).unwrap();
    assert_eq!((&list["currentProgramSceneName"], &list["currentPreviewSceneName"]), (&json!("Scene"), &Value::Null));
    // The lowest first.
    assert_eq!(list["scenes"].as_array().unwrap().iter().map(|s| s["sceneName"].as_str().unwrap()).collect::<Vec<_>>(), ["Chat", "Scene"]);
    asked(&mut s, &mut deck, "SetCurrentProgramScene", json!({ "sceneName": "Chat" })).unwrap();
    assert_eq!((s.desk.project.current, s.desk.program.on.scene.id), (second, second));
    assert_eq!(asked(&mut s, &mut deck, "SetCurrentProgramScene", json!({ "sceneName": "Gone" })), Err(600));
    assert_eq!(asked(&mut s, &mut deck, "SetCurrentProgramScene", json!({})), Err(300));
    asked(&mut s, &mut deck, "SetCurrentProgramScene", json!({ "sceneUuid": list["currentProgramSceneUuid"] })).unwrap();
    assert_eq!(s.desk.project.current, first);

    let items = asked(&mut s, &mut deck, "GetSceneItemList", json!({ "sceneName": "Scene" })).unwrap();
    assert_eq!((&items["sceneItems"][0]["sourceName"], &items["sceneItems"][0]["inputKind"]), (&json!(red_name), &json!("color_source_v3")));
    let item = asked(&mut s, &mut deck, "GetSceneItemId", json!({ "sceneName": "Scene", "sourceName": red_name })).unwrap()["sceneItemId"].clone();
    assert_eq!(item, red);
    asked(&mut s, &mut deck, "SetSceneItemEnabled", json!({ "sceneName": "Scene", "sceneItemId": item, "sceneItemEnabled": false })).unwrap();
    assert!(!s.desk.project.layer(red).unwrap().visible);
    // Not by the name of a scene it is not in, and not with something else in place of a yes or no.
    assert_eq!(asked(&mut s, &mut deck, "SetSceneItemEnabled", json!({ "sceneName": "Chat", "sceneItemId": item, "sceneItemEnabled": true })), Err(600));
    assert_eq!(asked(&mut s, &mut deck, "SetSceneItemEnabled", json!({ "sceneName": "Scene", "sceneItemId": item, "sceneItemEnabled": 1 })), Err(401));
    asked(&mut s, &mut deck, "SetSceneItemEnabled", json!({ "sceneName": "Scene", "sceneItemId": item, "sceneItemEnabled": true })).unwrap();

    assert_eq!(asked(&mut s, &mut deck, "ToggleInputMute", json!({ "inputName": mic_name })).unwrap(), json!({ "inputMuted": true }));
    assert_eq!(asked(&mut s, &mut deck, "ToggleInputMute", json!({ "inputName": red_name })), Err(602));
    asked(&mut s, &mut deck, "SetInputVolume", json!({ "inputName": mic_name, "inputVolumeDb": -20.0 })).unwrap();
    let input_now = s.desk.project.input(mic).unwrap();
    assert!(input_now.muted && (input_now.volume - 0.1).abs() < 1e-6);
    assert_eq!(asked(&mut s, &mut deck, "SetInputVolume", json!({ "inputName": mic_name, "inputVolumeDb": 27 })), Err(402));
    asked(&mut s, &mut deck, "SetSourceFilterEnabled", json!({ "sourceName": red_name, "filterName": "Look", "filterEnabled": false })).unwrap();
    assert!(!s.desk.project.filters(input)[0].on);
    s.wait(2);
    asked(&mut s, &mut deck, "GetStats", Value::Null).unwrap();
    let events: Vec<&str> = deck.events.iter().map(|e| e["eventType"].as_str().unwrap()).collect();
    assert_eq!(events, [
        "CurrentProgramSceneChanged", "CurrentProgramSceneChanged", "SceneItemEnableStateChanged", "SceneItemEnableStateChanged",
        "InputMuteStateChanged", "InputVolumeChanged", "SourceFilterEnableStateChanged",
    ], "{:?}", deck.events);
    assert_eq!(deck.events[5]["eventData"]["inputVolumeDb"].as_f64().unwrap().round(), -20.0);
    deck.events.clear();

    // What the user does is told too.
    s.click("Studio Mode");
    s.desk.project.rename_scene(second, "Talk");
    asked(&mut s, &mut deck, "SetCurrentPreviewScene", json!({ "sceneName": "Talk" })).unwrap();
    assert_eq!((s.desk.project.current, s.desk.program.on.scene.id), (second, first));
    asked(&mut s, &mut deck, "TriggerStudioModeTransition", Value::Null).unwrap();
    s.until("the other scene is on", |desk| desk.program.on.scene.id == second && desk.program.passing.is_none());
    s.wait(3);
    asked(&mut s, &mut deck, "GetStats", Value::Null).unwrap();
    let events: Vec<&str> = deck.events.iter().map(|e| e["eventType"].as_str().unwrap()).collect();
    for event in ["StudioModeStateChanged", "SceneNameChanged", "SceneListChanged", "CurrentPreviewSceneChanged", "CurrentProgramSceneChanged"] {
        assert!(events.contains(&event), "{event} in {events:?}");
    }

    // Pictures for the keys, also of a scene that is not on.
    s.desk.project.input_mut(input).unwrap().filters.clear();
    for (name, format, begins) in [("Scene", "png", "data:image/png;base64,iVBORw0KGgo"), (red_name.as_str(), "jpg", "data:image/jpeg;base64,/9j/")] {
        let shot = asked(&mut s, &mut deck, "GetSourceScreenshot", json!({ "sourceName": name, "imageFormat": format, "imageWidth": 72 })).unwrap();
        assert!(shot["imageData"].as_str().unwrap().starts_with(begins), "{name}");
    }
    assert_eq!(asked(&mut s, &mut deck, "GetSourceScreenshot", json!({ "sourceName": mic_name, "imageFormat": "png" })), Err(602));
    assert_eq!(asked(&mut s, &mut deck, "GetSourceScreenshot", json!({ "sourceName": "Scene", "imageFormat": "exe" })), Err(400));

    // Turned off, nobody is there any more.
    s.click("Tools");
    s.click("WebSocket Server Settings");
    s.wait(4);
    let file = s.shots().join("remote.ppm");
    s.frame(Some(&file));
    assert!(s.find("It is on. One program is connected.").is_some());
    s.click("Enable WebSocket server");
    s.click("OK");
    s.wait(3);
    assert!(s.desk.remote.is_off() && !s.desk.prefs.remote.on);
}

#[test]
fn a_stream_deck_records() {
    let mut s = Stand::new(quiet_project(), folder());
    let mut deck = with_a_deck(&mut s, false);
    assert_eq!(asked(&mut s, &mut deck, "StopRecord", Value::Null), Err(501));
    assert_eq!(asked(&mut s, &mut deck, "PauseRecord", Value::Null), Err(501));
    assert_eq!(asked(&mut s, &mut deck, "StartReplayBuffer", Value::Null), Err(604));
    // Nowhere to stream to: it says so instead of doing as if.
    assert_eq!(asked(&mut s, &mut deck, "StartStream", Value::Null), Err(702));
    assert_eq!(asked(&mut s, &mut deck, "ToggleRecord", Value::Null).unwrap(), json!({ "outputActive": true }));
    s.recorded();
    assert_eq!(asked(&mut s, &mut deck, "StartRecord", Value::Null), Err(500));
    asked(&mut s, &mut deck, "PauseRecord", Value::Null).unwrap();
    assert_eq!(asked(&mut s, &mut deck, "PauseRecord", Value::Null), Err(502));
    assert_eq!(asked(&mut s, &mut deck, "GetRecordStatus", Value::Null).unwrap()["outputPaused"], true);
    // Not while something is recorded.
    assert_eq!(asked(&mut s, &mut deck, "SetCurrentProfile", json!({ "profileName": "../x" })), Err(600));
    asked(&mut s, &mut deck, "ResumeRecord", Value::Null).unwrap();
    s.wait(10);
    let file = asked(&mut s, &mut deck, "StopRecord", Value::Null).unwrap()["outputPath"].as_str().unwrap().to_owned();
    s.until("the end", |desk| desk.recording.is_none());
    s.wait(2);
    asked(&mut s, &mut deck, "GetStats", Value::Null).unwrap();
    assert!(std::fs::metadata(&file).unwrap().len() > 1000);
    let mut states: Vec<&str> = deck.events.iter().filter(|e| e["eventType"] == "RecordStateChanged").map(|e| e["eventData"]["outputState"].as_str().unwrap().trim_start_matches("OBS_WEBSOCKET_OUTPUT_")).collect();
    assert_eq!(deck.events.iter().rfind(|e| e["eventType"] == "RecordStateChanged").unwrap()["eventData"]["outputPath"], file);
    // Those in between can be too short to be seen.
    states.retain(|s| !["STARTING", "STOPPING"].contains(s));
    assert_eq!(states, ["STARTED", "PAUSED", "RESUMED", "STOPPED"]);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn scenes_follow_the_window_in_front_and_a_timer_ends_a_recording() {
    let mut project = quiet_project();
    let first = project.current;
    let second = project.add_scene();
    project.rename_scene(second, "Game");
    project.current = first;
    let mut s = Stand::new(project, folder());
    s.click("Tools");
    s.click("Automatic Scene Switcher");
    s.wait(4);
    s.click("Switch scenes by the window that is in front");
    s.click("Add Line");
    s.wait(3);
    s.press(s.at("Window title 1"));
    s.write("chess");
    s.press(s.at("Scene 1"));
    s.wait(10);
    s.press(s.near("Game", s.at("Scene 1")));
    s.wait(3);
    let file = s.shots().join("switcher.ppm");
    s.frame(Some(&file));
    s.click("Close");
    assert_eq!(s.desk.project.switcher.rules, [("chess".to_owned(), second)]);
    FRONT.set(Some("Letters - Mail".into()));
    s.wait(40);
    assert_eq!(s.desk.project.current, first, "nothing is chosen for other windows");
    FRONT.set(Some("Chess Masters".into()));
    s.until("the scene of the game", |desk| desk.program.on.scene.id == second);
    // Umbercast itself is in front.
    FRONT.set(None);
    s.desk.show_scene(first);
    s.wait(40);
    assert_eq!(s.desk.project.current, first);

    s.records();
    s.click("Tools");
    s.click("Output Timer");
    s.wait(4);
    s.desk.prefs.timers.record.seconds = 1;
    s.click("Stop recording after: Start Timer");
    s.wait(2);
    let file = s.shots().join("timer.ppm");
    s.frame(Some(&file));
    assert!(s.find("Stop recording after: Stop Timer").is_some());
    let saved = s.desk.recording.as_ref().unwrap().file();
    s.until("the timer", |desk| desk.recording.is_none());
    s.click("Close");
    assert!(saved.exists());
    std::fs::remove_file(saved).unwrap();
}

#[test]
fn projectors_show_what_they_are_told_until_it_is_gone() {
    let mut project = quiet_project();
    let red = project.add_input(Source::Color { rgb: [200, 0, 0], seen: 1.0 }, project.whole());
    let first = project.current;
    let second = project.add_scene();
    project.current = second;
    project.add_input(Source::Color { rgb: [0, 0, 200], seen: 1.0 }, umbercast_core::geometry::Rect::new(0.0, 0.0, 960.0, 1080.0));
    project.current = first;
    let red = project.layer(red).unwrap().input;
    let mut s = Stand::new(project, folder());
    s.desk.prefs.projectors.keep = true;
    s.click("View");
    s.click("Open Multiview Projector");
    s.wait(10);
    s.click("New Window");
    assert_eq!(s.desk.projectors, [Projector { id: 1, shows: Shows::Multiview, display: None }]);
    s.desk.project_on(Shows::Scene(second), Some(r"\\.\DISPLAY7".into()));
    s.desk.project_on(Shows::Source(red), Some(r"\\.\DISPLAY7".into()));
    s.desk.project_on(Shows::Scene(second), None);
    let open: Vec<Shows> = s.desk.projectors.iter().map(|p| p.shows).collect();
    assert_eq!(open, [Shows::Multiview, Shows::Source(red), Shows::Scene(second)], "a display has room for one");
    s.wait(10);
    assert_eq!(s.desk.prefs.projectors.open.len(), 3);

    // 1280 by 800: the two large ones are above, 640 by 360, and the scenes below, 320 by 180.
    s.projector = Some(1);
    s.wait(10);
    let seen = |s: &mut Stand, at: Pos2| {
        let file = s.shots().join(format!("projector-{}.ppm", s.projector.unwrap()));
        s.frame(Some(&file));
        let data = std::fs::read(file).unwrap();
        let start = data.len() - (s.size.0 * s.size.1 * 3) as usize + ((at.y as u32 * s.size.0 + at.x as u32) * 3) as usize;
        [data[start], data[start + 1], data[start + 2]]
    };
    let top = (800.0 - 540.0) / 2.0;
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
    for (x, y, rgb) in [(320.0, 100.0, [200, 0, 0]), (960.0, 100.0, [200, 0, 0]), (160.0, 440.0, [200, 0, 0]), (400.0, 440.0, [0, 0, 200]), (560.0, 440.0, [0; 3]), (320.0, 700.0, [0; 3])] {
        let is = seen(&mut s, egui::pos2(x, y + if y < 600.0 { top } else { 0.0 }));
        assert!(near(is, rgb), "{x}, {y}: {is:?}");
    }
    // What viewers do not see is not on a projector for them either.
    s.desk.project_on(Shows::Program, None);
    s.projector = s.desk.projectors.last().map(|p| p.id);
    for (act, rgb) in [(Act::HideAll, [0; 3]), (Act::ShowAll, [200, 0, 0])] {
        s.desk.act(act);
        s.wait(10);
        assert!(near(seen(&mut s, egui::pos2(640.0, 400.0)), rgb));
    }
    s.desk.projectors.pop();
    s.projector = Some(1);
    s.wait(10);
    // A click on a scene shows it.
    s.press(egui::pos2(400.0, 440.0 + top));
    assert_eq!(s.desk.project.current, second);
    s.desk.show_scene(first);

    // A scene that is not on, and a source that is only in one that is not.
    s.projector = Some(3);
    s.wait(20);
    let (left, right) = (seen(&mut s, egui::pos2(300.0, 400.0)), seen(&mut s, egui::pos2(900.0, 400.0)));
    assert!(near(left, [0, 0, 200]) && near(right, [0; 3]), "{left:?} {right:?}");
    s.desk.show_scene(second);
    s.projector = Some(2);
    s.wait(40);
    let is = seen(&mut s, egui::pos2(640.0, 400.0));
    assert!(near(is, [200, 0, 0]), "{is:?}");
    // Its menu, and how it ends.
    s.button(egui::pos2(640.0, 400.0), PointerButton::Secondary, true);
    s.button(egui::pos2(640.0, 400.0), PointerButton::Secondary, false);
    s.wait(4);
    s.click("In a Window");
    assert_eq!(s.desk.projectors[1].display, None);
    s.key(Key::Escape, Modifiers::NONE);
    s.key(Key::Escape, Modifiers::NONE);
    assert!(!s.desk.projectors.iter().any(|p| p.id == 2));
    s.desk.project.remove_scene(second);
    s.wait(2);
    assert_eq!(s.desk.projectors.len(), 1);
    assert_eq!(s.desk.prefs.projectors.open, [(Shows::Multiview, None)]);
    assert_eq!(*s.desk.studio.shared.wanted.lock().unwrap(), [Shows::Multiview]);
}

#[test]
fn a_text_is_added_moved_and_taken_back() {
    let mut s = Stand::new(quiet_project(), folder());
    let id = s.add("Text");
    let place = s.desk.project.layer(id).unwrap().place;
    assert!((place.centre().0 - 960.0).abs() < 1.0 && place.w > 50.0 && place.w < 600.0, "{place:?}");
    s.wait(20);
    let middle = s.on_canvas(960.0, 540.0);
    s.drag(middle, s.on_canvas(400.0, 300.0));
    let moved = s.desk.project.layer(id).unwrap().place;
    assert!((moved.centre().0 - 400.0).abs() < 12.0 && (moved.centre().1 - 300.0).abs() < 12.0 && moved.w == place.w, "{moved:?}");
    // Longer: the letters stay as large as they are, and it begins where it began.
    let Source::Text(text) = &mut s.desk.project.inputs[0].source else { panic!() };
    let old = text.clone();
    text.text = "Text Text Text".into();
    let new = text.clone();
    s.desk.keep_scale_for_test(&old, &new);
    let longer = s.desk.project.layer(id).unwrap().place;
    assert!((longer.x - moved.x).abs() < 0.1 && (longer.h - moved.h).abs() < 0.1 && longer.w > moved.w * 2.5, "{longer:?}");
    s.wait(2);
    s.key(Key::Z, Modifiers::CTRL);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.desk.project.layer(id).unwrap().place, place, "back where it was");
    s.key(Key::Z, Modifiers::CTRL);
    assert!(s.desk.project.scene().layers.is_empty() && s.desk.chosen.is_none());
    s.key(Key::Y, Modifiers::CTRL);
    assert_eq!(s.desk.project.scene().layers.len(), 1);
}

#[test]
fn keys_move_and_remove_the_chosen_one_but_not_while_a_name_is_typed() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, Room::new(100.0, 100.0, 400.0, 300.0));
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, Some(id));
    s.key(Key::ArrowRight, Modifiers::SHIFT);
    s.key(Key::ArrowUp, Modifiers::NONE);
    let place = s.desk.project.layer(id).unwrap().place;
    assert_eq!((place.x, place.y), (110.0, 99.0));
    s.desk.rename(Named::Input(s.desk.project.inputs[0].id), "Color Source");
    s.wait(3);
    s.key(Key::Delete, Modifiers::NONE);
    s.key(Key::ArrowRight, Modifiers::NONE);
    s.write(" wall");
    s.key(Key::Enter, Modifiers::NONE);
    assert!(s.desk.project.inputs[0].name.contains("wall") && s.desk.project.layer(id).unwrap().place == place);
    s.press(s.on_canvas(300.0, 200.0));
    s.key(Key::Delete, Modifiers::NONE);
    s.wait(2);
    s.click("Cancel");
    assert!(!s.desk.project.inputs.is_empty(), "it is asked first");
    s.remove_with(Key::Delete);
    assert!(s.desk.project.inputs.is_empty());
}

#[test]
fn a_locked_or_hidden_one_is_not_taken_on_the_canvas() {
    let mut project = quiet_project();
    let low = project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, project.whole());
    let high = project.add_input(Source::Color { rgb: [200, 90, 90], seen: 1.0 }, Room::new(100.0, 100.0, 400.0, 300.0));
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, Some(high));
    s.click("Lock Color Source 2");
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, Some(low));
    s.click("Hide Color Source");
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, None);
}

#[test]
fn going_live_with_nothing_set_up_leads_to_the_settings() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Go Live");
    assert!(s.desk.broadcast.is_none() && s.desk.dialogs.sheet.as_ref().unwrap().page == Page::Stream && s.desk.notices.len() == 1);
    // In the settings, not in the dock behind them.
    s.wait(10);
    s.press(s.there.values().filter(|(n, _)| n == "Add Platform").map(|(_, r)| r.center()).min_by(|a, b| a.y.total_cmp(&b.y)).unwrap());
    s.click("Kick");
    // An account is proposed first.
    assert!(s.find("Stream Key").is_none());
    s.click("Use Stream Key");
    s.wait(2);
    let field = s.at("Stream Key");
    // The name is a label; its field is to the right of it.
    s.press(field + vec2(200.0, 0.0));
    s.write("sk_not_a_real_key");
    s.press(s.at("Name") + vec2(200.0, 0.0));
    // It is forgotten there: nothing brings it back.
    s.key(Key::Z, Modifiers::CTRL);
    s.click("Apply");
    let destination: &Destination = &s.desk.settings.destinations[0];
    assert!(destination.platform == Platform::Kick && destination.on);
    assert_eq!(s.desk.settings.goal(destination, (1280, 720), &Backend::default()).unwrap().key, "sk_not_a_real_key");
    assert!(!serde_json::to_string(&s.desk.settings).unwrap().contains("not_a_real"));
    // Passing through the field changes nothing, and neither does what is cancelled.
    s.press(field + vec2(200.0, 0.0));
    s.key(Key::Z, Modifiers::CTRL);
    s.write("x");
    s.key(Key::Backspace, Modifiers::NONE);
    s.click("OK");
    assert_eq!(s.desk.settings.goal(&s.desk.settings.destinations[0], (1280, 720), &Backend::default()).unwrap().key, "sk_not_a_real_key");
    s.click("Stream Settings");
    s.wait(10);
    s.press(s.at("Stream Key") + vec2(200.0, 0.0));
    s.write("sk_cancelled");
    s.click("Cancel");
    assert_eq!(s.desk.settings.goal(&s.desk.settings.destinations[0], (1280, 720), &Backend::default()).unwrap().key, "sk_not_a_real_key");
    s.click("Stream Settings");
    s.wait(10);
    s.click("Forget It");
    s.click("OK");
    assert!(s.desk.settings.destinations[0].sealed.is_empty());
}

#[test]
fn closing_asks_while_something_is_recorded() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [60, 120, 90], seen: 1.0 }, project.whole());
    let settings = folder();
    let films = settings.folder.clone();
    let mut s = Stand::new(project, settings);
    s.records();
    assert!(!s.desk.close());
    s.wait(2);
    s.click("Keep Going");
    assert!(!s.desk.closed() && s.desk.busy());
    assert!(!s.desk.close());
    s.wait(2);
    s.click("Stop and Exit");
    assert!(s.desk.closed());
    let file = s.desk.recording.as_ref().unwrap().file();
    s.desk.project.add_scene();
    s.desk.finish();
    s.desk.saver = Saver::new(PathBuf::new());
    assert!(std::fs::metadata(&file).unwrap().len() > 1000);
    assert_eq!(Project::parse(&std::fs::read(s.home.join("scenes").join("Untitled.json")).unwrap()).unwrap().scenes.len(), 2);
    std::fs::remove_file(file).unwrap();
    _ = std::fs::remove_dir(films);
}

#[test]
fn a_double_click_does_not_undo_what_the_first_click_did() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = folder();
    settings.add_destination(Platform::Other);
    settings.destinations[0].server = format!("rtmp://{}/live", nobody.local_addr().unwrap());
    settings.destinations[0].sealed = umbercast_win::secret::seal("test").unwrap();
    let mut s = Stand::new(quiet_project(), settings);
    s.click("Go Live");
    assert!(s.desk.broadcast.is_some(), "{:?}", s.desk.notices);
    s.click("End Stream");
    assert!(s.desk.broadcast.is_some());
    s.wait(50);
    s.click("End Stream");
    s.click("Go Live");
    assert!(s.desk.broadcast.is_none());
    s.records();
    s.wait(50);
    let since = Instant::now();
    s.click("Stop Recording");
    s.until("it has ended", |d| d.recording.is_none());
    // On a busy computer it takes longer than a double click.
    if since.elapsed() < Duration::from_millis(400) {
        s.click("Record");
        assert!(s.desk.recording.is_none(), "{:?}", s.desk.notices);
    }
    let file = s.desk.said.strip_prefix("Recording saved to ").unwrap();
    std::fs::remove_file(file).unwrap();
}

#[test]
fn hotkeys_are_chosen_and_do_what_they_say() {
    let mut project = quiet_project();
    let layer = project.add_input(Source::Color { rgb: [60, 120, 90], seen: 1.0 }, project.whole());
    let second = project.add_scene();
    project.current = 1;
    let mut s = Stand::new(project, folder());
    let record = Combo { key: 0x78, held: CTRL };
    s.click("Settings");
    s.click("Hotkeys");
    s.wait(5);
    for name in ["Start Recording", "Stop Recording"] {
        s.click(&format!("General, {name}: None"));
        // The button that was pressed for it is no answer, and neither is a click elsewhere.
        s.hold(record);
        assert!(s.find(&format!("General, {name}: Ctrl + F9")).is_some());
    }
    s.click("General, Pause Recording: None");
    s.hold(Combo { key: 0x1B, held: Held::default() });
    assert!(s.find("General, Pause Recording: None").is_some() && s.desk.dialogs.sheet.is_some(), "Escape leaves it as it was");
    s.click("Search");
    s.write("color source");
    s.wait(3);
    let hide = s.there.values().map(|(n, _)| n.clone()).find(|n| n.contains("Hide") && n.ends_with("None")).unwrap();
    s.click(&hide);
    s.hold(Combo { key: 0x79, held: Held::default() });
    s.click("OK");
    assert_eq!((s.desk.settings.hotkeys.len(), s.desk.project.hotkeys.clone()), (2, vec![Hotkey { act: Act::Hide(layer), combo: Combo { key: 0x79, held: Held::default() } }]));
    s.desk.project.hotkeys.push(Hotkey { act: Act::Scene(second), combo: Combo { key: 0x79, held: CTRL } });

    s.hot(Combo { key: 0x78, held: Held::default() });
    assert!(s.desk.recording.is_none(), "without Ctrl it is another key");
    s.hot(record);
    s.until("it records", |d| d.recording.as_ref().is_some_and(|r| r.status.lock().unwrap().phase == Phase::On));
    s.hot(record);
    s.until("it has ended", |d| d.recording.is_none());
    std::fs::remove_file(s.desk.said.strip_prefix("Recording saved to ").unwrap()).unwrap();
    s.hot(Combo { key: 0x79, held: CTRL });
    assert_eq!(s.desk.project.current, second);
    s.hot(Combo { key: 0x79, held: Held::default() });
    assert!(!s.desk.project.scenes[0].layers[0].visible, "in a scene that is not shown");
    // Only while another program is in front.
    (s.desk.prefs.hotkeys, s.desk.in_front) = (When::Behind, true);
    s.hot(record);
    assert!(s.desk.recording.is_none());
    // Not while a name is typed, but whoever holds a key can always let it go.
    s.desk.prefs.hotkeys = When::Always;
    s.desk.project.hotkeys.push(Hotkey { act: Act::PushToTalk(9), combo: Combo { key: 0x7A, held: Held::default() } });
    s.desk.key(0x7A, true, Held::default());
    assert_eq!(s.desk.holding, [(0x7A, Act::PushToTalk(9))]);
    s.desk.rename(Named::Scene(second), "Scene 2");
    s.wait(3);
    s.desk.key(0x7A, false, Held::default());
    s.hot(record);
    assert!(s.desk.holding.is_empty() && s.desk.recording.is_none());
}

#[test]
fn a_recording_is_paused_and_split_with_its_buttons() {
    let mut s = Stand::new(red_and_blue(), folder());
    s.records();
    s.wait(30);
    s.click("Pause Recording");
    s.wait(3);
    assert!(s.desk.recording.as_ref().unwrap().paused());
    s.click("Unpause Recording");
    s.wait(30);
    s.click("Split Recording File");
    s.until("there is a second file", |d| d.recording.as_ref().unwrap().files().len() == 2);
    s.wait(30);
    let files = s.desk.recording.as_ref().unwrap().files();
    s.desk.finish();
    for file in files {
        assert!(std::fs::metadata(&file).unwrap().len() > 1000);
        std::fs::remove_file(file).unwrap();
    }
}

#[test]
fn the_last_moments_and_a_picture_are_saved() {
    let mut settings = folder();
    settings.replay.on = true;
    let mut s = Stand::new(red_and_blue(), settings);
    s.click("Replay Buffer");
    s.until("it runs", |d| d.replay.as_ref().is_some_and(|r| r.status.lock().unwrap().phase == Phase::On));
    s.wait(40);
    s.click("Save Replay");
    s.until("a replay is there", |d| d.said.starts_with("Replay saved to "));
    let file = PathBuf::from(s.desk.said.strip_prefix("Replay saved to ").unwrap());
    assert!(file.file_name().unwrap().to_string_lossy().starts_with("Replay ") && std::fs::metadata(&file).unwrap().len() > 1000);
    std::fs::remove_file(file).unwrap();
    s.click("Replay Buffer");
    assert!(!s.desk.busy());
    s.desk.shoot(s.desk.studio.view().program);
    s.until("a picture is there", |d| d.said.starts_with("Screenshot saved to "));
    let file = PathBuf::from(s.desk.said.strip_prefix("Screenshot saved to ").unwrap());
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!((&bytes[1..4], &bytes[16..24]), (&b"PNG"[..], &[0, 0, 7, 128, 0, 0, 4, 56][..]), "1920 x 1080");
    std::fs::remove_file(file).unwrap();
}

#[test]
fn the_status_bar_tells_how_the_connections_are() {
    use crate::reel::{Phase, Status};
    // It takes the connection and then says nothing, so what is told here is not changed by a stream.
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = folder();
    for (n, name) in ["One", "Two"].into_iter().enumerate() {
        settings.add_destination(Platform::Other);
        let to = &mut settings.destinations[n];
        (to.name, to.server) = (name.into(), format!("rtmp://{}/live", nobody.local_addr().unwrap()));
        to.sealed = umbercast_win::secret::seal("test").unwrap();
    }
    let mut s = Stand::new(quiet_project(), settings);
    s.wait(3);
    assert!(s.find("Connection: not streaming").is_some());
    s.click("Go Live");
    let go_on = |s: &mut Stand, lost: u64| {
        for step in 1..=8 {
            for (n, channel) in s.desk.broadcast.as_ref().unwrap().channels.iter().enumerate() {
                let since = Instant::now().checked_sub(Duration::from_secs(60));
                let mut status = channel.status.lock().unwrap();
                let (bytes, sent) = (status.bytes + 187_500, status.sent + 125);
                *status = Status { phase: Phase::On, since, bytes, sent, lost: if n == 1 { lost * step } else { 0 }, ..Default::default() };
            }
            // As long for a slow graphics card.
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                s.wait(1);
            }
        }
    };
    go_on(&mut s, 0);
    let shots = s.shots();
    s.frame(Some(&shots.join("connection-good.ppm")));
    assert!(s.find("Connection: good").is_some() && s.find("Dropped Frames: 0 (0.0%)").is_some());
    assert!(s.there.values().any(|(name, _)| name.strip_suffix(" kbps").and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| (6000..18000).contains(&n))), "both together");
    s.events.push(Event::PointerMoved(s.at("Connection: good")));
    go_on(&mut s, 10);
    assert!(s.find("Connection: too slow").is_some() && s.find("Dropped Frames: 80 (2.0%)").is_some(), "{:?}", s.there.values().map(|t| &t.0).collect::<Vec<_>>());
    s.frame(Some(&shots.join("connection-bad.ppm")));
    let text: String = s.there.values().map(|(name, _)| format!("{name}\n")).collect();
    assert!(["One: good", "Two: too slow", "80 (3.8%) dropped"].iter().all(|t| text.contains(t)), "{text}");
}

#[test]
fn a_stream_with_a_delay_is_left_first_and_cut_off_second() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = folder();
    settings.add_destination(Platform::Other);
    settings.destinations[0].server = format!("rtmp://{}/live", nobody.local_addr().unwrap());
    settings.destinations[0].sealed = umbercast_win::secret::seal("test").unwrap();
    settings.delay = 30;
    let mut s = Stand::new(quiet_project(), settings);
    s.click("Go Live");
    s.wait(50);
    s.click("End Stream");
    assert!(s.desk.broadcast.as_ref().is_some_and(|b| b.leaving.is_some()));
    s.wait(50);
    let button = s.there.values().map(|(n, _)| n.clone()).find(|n| n.starts_with("End Now")).unwrap();
    s.click(&button);
    assert!(s.desk.broadcast.is_none());
}

#[test]
fn a_delay_is_added_and_dropped_while_it_streams() {
    let combo = Combo { key: 0x7A, held: Default::default() };
    let mut settings = folder();
    for _ in 0..2 {
        settings.add_destination(Platform::Other);
    }
    for one in &mut settings.destinations {
        (one.server, one.sealed) = (format!("rtmp://{}/live", crate::stream::tests::taker()), umbercast_win::secret::seal("test").unwrap());
    }
    settings.destinations[1].on = false;
    // One key for both.
    settings.hotkeys = [Act::AddDelay, Act::DropDelay].map(|act| Hotkey { act, combo }).into();
    let mut s = Stand::new(quiet_project(), settings);
    assert!(s.find("Add 30 s Delay").is_none(), "it is off until somebody wants it");
    s.click("Tools");
    s.click("Plugin Manager");
    s.wait(4);
    s.click("Use Live Delay");
    s.click("Discard");
    assert!(!s.desk.prefs.live_delay.on);
    s.click("Tools");
    s.click("Plugin Manager");
    s.wait(4);
    s.click("Use Live Delay");
    s.wait(12);
    let file = s.shots().join("plugins.ppm");
    s.frame(Some(&file));
    s.click("Save");
    assert!(s.desk.prefs.live_delay.on && s.find("Add 30 s Delay").is_some());

    // Less than can be chosen, so that this does not take long.
    s.desk.prefs.live_delay.seconds = 2;
    s.click("Go Live");
    s.wait(5);
    s.hot(combo);
    assert!(s.there.values().any(|(name, _)| name.starts_with("Delay ready in ")));
    let delay = |s: &Stand| s.desk.broadcast.as_ref().unwrap().delay().as_secs();
    s.until("enough is kept", |d| d.can(Act::AddDelay));
    assert_eq!(delay(&s), 0, "what was pressed too early does not count later");
    s.wait(2);
    s.click("Add 2 s Delay");
    assert_eq!(delay(&s), 2);
    s.wait(3);
    let file = s.shots().join("delayed.ppm");
    s.frame(Some(&file));
    assert!(s.there.values().any(|(name, _)| name == "On air, 2 s behind"));
    s.wait(50);
    s.click("Back to Live");
    assert_eq!(delay(&s), 0);
    s.until("what waited is gone", |d| !d.can(Act::AddDelay));
    s.until("enough is kept again", |d| d.can(Act::AddDelay));
    s.hot(combo);
    assert_eq!(delay(&s), 2);
    s.hot(combo);
    assert_eq!(delay(&s), 0);

    // One that came just now would show nothing for as long as it has too little.
    s.until("what waited is gone", |d| !d.can(Act::AddDelay));
    s.until("enough is kept again", |d| d.can(Act::AddDelay));
    s.desk.settings.destinations[1].on = true;
    s.desk.go_where_set();
    s.wait(5);
    assert!(!s.desk.can(Act::AddDelay));
    s.until("both have enough", |d| d.can(Act::AddDelay));
    s.desk.settings.destinations[1].on = false;
    s.desk.go_where_set();

    // From a Stream Deck.
    let mut deck = with_a_deck(&mut s, false);
    s.until("enough is kept again", |d| d.can(Act::AddDelay));
    asked(&mut s, &mut deck, "TriggerHotkeyByName", json!({ "hotkeyName": "Umbercast.AddStreamDelay" })).unwrap();
    assert_eq!(delay(&s), 2);

    // A platform that comes later is no window into what the others hold back.
    s.desk.settings.destinations[1].on = true;
    s.desk.go_where_set();
    s.wait(60);
    assert_eq!((s.desk.broadcast.as_ref().unwrap().channels.len(), delay(&s)), (2, 2));
    // Nor is the plugin, when it is switched off.
    s.desk.prefs.live_delay.on = false;
    s.wait(5);
    assert!(delay(&s) == 2 && !s.desk.can(Act::DropDelay) && s.find("Back to Live").is_none());
    s.desk.end_stream();
}

#[test]
fn everything_is_hidden_with_a_key_and_a_stream_gets_its_delay_back_before_it_is_shown() {
    let combo = Combo { key: 0x7B, held: Default::default() };
    let mut settings = folder();
    settings.add_destination(Platform::Other);
    let one = &mut settings.destinations[0];
    (one.server, one.sealed) = (format!("rtmp://{}/live", crate::stream::tests::taker()), umbercast_win::secret::seal("test").unwrap());
    settings.delay = 2;
    // One key for both.
    settings.hotkeys = [Act::HideAll, Act::ShowAll].map(|act| Hotkey { act, combo }).into();
    let mut s = Stand::new(quiet_project(), settings);
    let hidden = |s: &Stand| s.desk.studio.shared.hidden.load(std::sync::atomic::Ordering::Relaxed);
    let says = |s: &Stand, what: &str| s.there.values().any(|(name, _)| name.contains(what));
    // Without a stream there is nothing to wait for.
    s.hot(combo);
    assert!(hidden(&s) && says(&s, "Everything is hidden") && says(&s, "Hidden"));
    s.click("Show Everything");
    assert!(!hidden(&s) && !says(&s, "Everything is hidden"));

    s.click("Go Live");
    s.until("it is on air", |d| d.broadcast.as_ref().is_some_and(|b| b.channels[0].status.lock().unwrap().sent > 0));
    let delay = |s: &Stand| s.desk.broadcast.as_ref().unwrap().delay().as_secs();
    assert_eq!(delay(&s), 2);
    let kept = |d: &Desk| d.broadcast.as_ref().unwrap().kept();
    s.until("much of it waits", |d| kept(d) > Duration::from_millis(1500));
    let since = Instant::now();
    s.hot(combo);
    assert!(kept(&s.desk) <= since.elapsed(), "what was given up is nothing to go back to");
    assert!(hidden(&s) && delay(&s) == 0, "what waited is given up");
    let file = s.shots().join("hidden.ppm");
    s.frame(Some(&file));
    s.wait(20);
    s.hot(combo);
    assert!(hidden(&s) && says(&s, "Everything is shown again in"), "the delay comes first");
    // Not yet after all.
    s.click("Hide Everything");
    assert!(hidden(&s) && says(&s, "Everything is hidden"));
    s.hot(combo);
    s.until("the delay is back", |d| d.can(Act::HideAll) && !d.can(Act::ShowAll) && d.cover.is_none());
    assert!(!hidden(&s) && delay(&s) == 2 && since.elapsed() >= Duration::from_secs(2));
    // The stream ends while everything is hidden: nothing is left to wait for.
    s.hot(combo);
    s.desk.end_stream();
    s.wait(2);
    s.hot(combo);
    assert!(!hidden(&s) && s.desk.cover.is_none());
}

#[test]
fn files_that_were_moved_are_found_again_wherever_they_are_needed() {
    use umbercast_core::filter::Kind;
    let old = std::env::temp_dir().join(format!("umbercast-moved-{}", std::process::id()));
    let new = old.with_extension("new");
    let mut project = quiet_project();
    // Two need the same one, and one will not be found.
    let frame = old.join("cam").join("frame.png");
    let wants = |project: &mut Project, file: &std::path::Path| {
        let layer = project.add_input(Source::Picture { file: file.to_owned() }, project.whole());
        project.layer(layer).unwrap().input
    };
    let (first, second, gone) = (wants(&mut project, &frame), wants(&mut project, &frame), wants(&mut project, &old.join("gone.png")));
    let kind = Kind::Mask { file: old.join("mask.png"), how: umbercast_core::filter::Mask::Alpha, rgb: [255; 3], opacity: 1.0, stretch: false };
    project.input_mut(first).unwrap().filters.push(Filter { id: 1, name: "Mask".into(), on: true, kind });
    let mut s = Stand::new(project, folder());
    s.until("it was looked for", |d| d.dialogs.missing.is_some());
    s.wait(3);
    assert!(s.find("3 files of these scenes are not there.").is_some() && !s.desk.dialogs.in_front());
    s.click("Find Them…");
    s.wait(4);
    assert!(s.find("Choose frame.png").is_some() && s.find("Choose gone.png").is_some());

    std::fs::create_dir_all(new.join("deep").join("cam")).unwrap();
    for file in ["frame.png", "deep/cam/frame.png", "deep/MASK.png"] {
        std::fs::write(new.join(file), "not a picture").unwrap();
    }
    s.click("Use These");
    assert!(s.desk.dialogs.missing.is_some(), "there is nothing to use yet");
    s.desk.found_missing(None, new.clone());
    s.until("the search is done", |d| d.dialogs.missing.as_ref().is_some_and(|m| m.files.iter().filter(|f| f.new.is_some()).count() == 2));
    s.wait(3);
    assert!(s.find("2 files were found.").is_some());
    let file = s.shots().join("missing.ppm");
    s.frame(Some(&file));
    let before = s.desk.project.clone();
    s.click("Use These");
    let is = |s: &Stand, id: Id| if let Source::Picture { file } = &s.desk.project.input(id).unwrap().source { file.clone() } else { unreachable!() };
    assert_eq!([first, second, gone].map(|id| is(&s, id)), [new.join("deep/cam/frame.png"), new.join("deep/cam/frame.png"), old.join("gone.png")]);
    assert_eq!(s.desk.project.input(first).unwrap().filters[0].kind.file(), Some(&new.join("deep/MASK.png")));
    s.until("one is left", |d| d.dialogs.missing.as_ref().is_some_and(|m| m.files.len() == 1 && !m.open));
    s.wait(3);
    // One step takes all of it back.
    s.key(Key::Z, Modifiers::CTRL);
    assert!(s.desk.project == before);

    s.click("Got it");
    assert!(s.desk.dialogs.missing.is_none());
    // Asked for, it also says that all is well.
    s.desk.project = quiet_project();
    s.desk.look_for_missing(true);
    s.until("it was looked for", |d| d.dialogs.missing.is_some());
    s.wait(3);
    assert!(s.find("All files of these scenes are where they should be.").is_some());
    s.click("Close");
    assert!(s.desk.dialogs.missing.is_none());
    std::fs::remove_dir_all(new).unwrap();
}

#[test]
fn what_streams_and_sources_do_is_in_the_log_without_the_keys() {
    let mut settings = folder();
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    for (name, place) in [("Works", crate::stream::tests::taker()), ("Refuses", closed)] {
        settings.add_destination(Platform::Other);
        let one = settings.destinations.last_mut().unwrap();
        (one.name, one.server, one.sealed) = (name.into(), format!("rtmp://{place}/live"), umbercast_win::secret::seal(&format!("live_{name}_4711")).unwrap());
    }
    let mut project = quiet_project();
    project.add_input(Source::Picture { file: "C:/not/there.png".into() }, project.whole());
    project.inputs.last_mut().unwrap().name = "Logo".into();
    let mut s = Stand::new(project, settings);
    let log = |s: &Stand| std::fs::read_to_string(&s.desk.log.file).unwrap();
    s.click("Go Live");
    s.until("one runs and one does not", |d| d.broadcast.as_ref().is_some_and(|b| b.channels[0].status.lock().unwrap().phase == Phase::On && b.channels[1].status.lock().unwrap().trouble.is_some()));
    s.wait(40);
    s.desk.end_stream();
    s.wait(3);
    let text = log(&s);
    println!("{text}");
    for part in ["  Stream to Works: H.264", "6000 kbit/s\n", "  Stream to Works: runs\n", "  Encoders at work: ", "  Stream to Works: ended after ", "  Stream to Refuses: lost, and tried again: ", "  Logo: "] {
        assert!(text.contains(part), "{part} is not in\n{text}");
    }
    assert!(!text.contains("4711") && !text.contains("127.0.0.1"), "{text}");
    // Only what is different: not every picture.
    assert_eq!(text.matches("Stream to Works: runs").count(), 1);
    assert_eq!(text.matches("  Logo: ").count(), 1);
    s.desk.notice("Told to the user");
    s.desk.notice("Told to the user");
    assert_eq!(log(&s).matches("Told to the user").count(), 1);
    // Also while the window is minimized.
    let room = s.desk.project.whole();
    s.desk.project.add_input(Source::Picture { file: "C:/not/there/either.png".into() }, room);
    s.desk.project.inputs.last_mut().unwrap().name = "Later".into();
    s.wait(3);
    let until = Instant::now() + Duration::from_secs(5);
    while !log(&s).contains("  Later: ") {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(50));
        s.desk.unseen();
    }
}

#[test]
fn logs_and_crash_reports_can_be_read() {
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.log.say("Something to read");
    s.click("Help");
    s.click("Log Files");
    s.click("View Current Log");
    s.wait(4);
    let file = s.shots().join("log.ppm");
    s.frame(Some(&file));
    assert!(s.there.values().any(|(name, _)| name.contains("  Something to read")) && s.find("Copy").is_some());
    assert!(s.desk.dialogs.in_front());
    s.click("Close");
    assert!(s.desk.dialogs.log.is_none() && s.desk.notices.is_empty());
    s.click("Help");
    s.click("Crash Reports");
    s.click("View Last Crash Report");
    assert!(s.desk.dialogs.log.is_none(), "there is none");

    // It crashed the last time.
    let home = s.home.join("Again");
    for (folder, text) in [("Logs", "old"), ("Crashes", "What: a stack is full")] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
        std::fs::write(home.join(folder).join("2025-01-03 11-00-00.txt"), text).unwrap();
    }
    let mut s = Stand::again(home, quiet_project(), folder());
    assert!(s.desk.notices.iter().any(|n| n.contains("Crash Reports")), "{:?}", s.desk.notices);
    s.click("Help");
    s.click("Crash Reports");
    let file = s.shots().join("crashes.ppm");
    s.frame(Some(&file));
    s.click("View Last Crash Report");
    s.wait(4);
    assert!(s.there.values().any(|(name, _)| name == "What: a stack is full"));
}

#[test]
fn what_is_new_can_be_read() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Help");
    s.click("What's New");
    s.wait(4);
    let file = s.shots().join("news.ppm");
    s.frame(Some(&file));
    assert!(s.there.values().any(|(name, _)| name.starts_with("Live Delay, in Tools, Plugin Manager: ")));
    s.click("Close");
    assert!(!s.desk.dialogs.news);
}

#[test]
fn sounds_have_tracks_and_more_in_one_window() {
    let mut project = quiet_project();
    project.add_global("Desk", Source::Desktop { device: Some("none".into()) });
    let mut s = Stand::new(project, folder());
    s.click("Advanced Audio Properties");
    s.wait(5);
    s.click("Track 2 of Desk");
    s.click("Mono of Desk");
    s.click("Audio Monitoring of Desk");
    s.wait(3);
    s.click("Monitor and Output");
    let audio = &s.desk.project.inputs[0].audio;
    assert_eq!((audio.tracks, audio.mono, audio.monitor), (0b11_1101, true, Monitor::Both));
    s.click("Close");
    s.click("Settings");
    s.click("Audio");
    s.wait(5);
    s.click("Enable Push-to-mute for Desk");
    s.click("OK");
    assert!(s.desk.project.inputs[0].audio.hush.on && s.desk.project.inputs[0].audio.mono);
}

#[test]
fn undo_leaves_the_size_of_the_canvas_alone_while_something_runs() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [60, 120, 90], seen: 1.0 }, project.whole());
    let mut s = Stand::new(project, folder());
    s.desk.project.resize((1080, 1920));
    s.wait(3);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.desk.project.canvas, (1920, 1080));
    s.key(Key::Y, Modifiers::CTRL);
    s.records();
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.desk.project.canvas, (1080, 1920));
    s.over();
}

#[test]
fn undo_goes_back_one_step_and_keeps_the_scene_that_is_on() {
    let mut project = quiet_project();
    project.add_scene();
    let three = project.add_scene();
    let mut s = Stand::new(project, folder());
    s.click("Add Scene");
    assert_ne!(s.desk.project.current, three);
    // Its name can be typed at once.
    s.key(Key::Escape, Modifiers::NONE);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!((s.desk.project.current, s.desk.project.scenes.len()), (three, 3));
    let id = s.add("Text");
    s.wait(3);
    let Source::Text(text) = &mut s.desk.project.inputs[0].source else { panic!() };
    text.text += "more";
    s.wait(3);
    s.click("Edit");
    s.click("Undo");
    let Source::Text(text) = &s.desk.project.inputs[0].source else { panic!() };
    assert_eq!(text.text, Text::default().text, "only what was typed is gone");
    // The mouse is still down on what is taken away.
    s.wait(20);
    s.key(Key::Escape, Modifiers::NONE);
    let middle = s.on_canvas(960.0, 540.0);
    s.button(middle, PointerButton::Primary, true);
    s.events.push(Event::PointerMoved(middle + vec2(30.0, 0.0)));
    s.wait(2);
    s.desk.remove_layer(id);
    s.wait(1);
    s.key(Key::Z, Modifiers::CTRL);
    s.button(middle, PointerButton::Primary, false);
    assert!(s.desk.project.layer(id).is_some());
}

#[test]
fn a_key_that_is_held_is_one_step() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, Room::new(100.0, 100.0, 400.0, 300.0));
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    for n in 0..20 {
        s.events.push(Event::Key { key: Key::ArrowRight, physical_key: None, pressed: true, repeat: n > 0, modifiers: Modifiers::NONE });
        s.wait(1);
    }
    s.events.push(Event::Key { key: Key::ArrowRight, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
    s.wait(2);
    assert_eq!(s.desk.project.layer(id).unwrap().place.x, 120.0);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.desk.project.layer(id).unwrap().place.x, 100.0);
}

#[test]
fn each_text_has_its_own_undo() {
    let mut project = quiet_project();
    let text = |text: &str| Source::Text(Text { text: text.into(), ..Text::default() });
    let one = project.add_input(text("one"), Room::new(0.0, 0.0, 400.0, 100.0));
    let two = project.add_input(text("two"), Room::new(0.0, 500.0, 400.0, 100.0));
    let mut s = Stand::new(project, folder());
    for id in [one, two] {
        s.desk.chosen = Some(id);
        s.wait(3);
        s.click("Properties");
        s.wait(5);
        let field = s.takes_keys.iter().filter_map(|id| s.there.get(id)).find(|(_, r)| r.height() > 45.0 && r.width() < 400.0 && r.min.x > 700.0).unwrap().1;
        s.press(field.center());
        if id == one {
            s.write("x");
            s.wait(80);
            s.write("y");
            s.click("OK");
        }
    }
    s.key(Key::Z, Modifiers::CTRL);
    let texts: Vec<&str> = s.desk.project.inputs.iter().filter_map(|i| if let Source::Text(t) = &i.source { Some(t.text.as_str()) } else { None }).collect();
    assert!(texts[0].contains('x') && texts[1] == "two", "{texts:?}");
}

#[test]
fn a_crop_outlasts_a_smaller_picture() {
    let file = std::env::temp_dir().join(format!("umbercast-crop-{}.bmp", std::process::id()));
    std::fs::write(&file, sunset(64, 36)).unwrap();
    let mut project = quiet_project();
    let id = project.add_input(Source::Picture { file: file.clone() }, project.whole());
    project.layer_mut(id).unwrap().crop.left = 500;
    let mut s = Stand::new(project, folder());
    s.desk.chosen = Some(id);
    s.until("the picture is there", |d| !d.view.sizes.is_empty());
    s.wait(5);
    assert_eq!(s.desk.project.layer(id).unwrap().crop.left, 500);
    std::fs::remove_file(file).unwrap();
}

/// The room that there is on all kinds of displays, in points.
#[test]
fn every_display_has_room_for_what_is_needed() {
    let mut project = quiet_project();
    for _ in 0..3 {
        project.add_scene();
    }
    let mut s = Stand::new(project, folder());
    let shots = std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from);
    let displays = [
        ("smallest", (480, 320), 1.0),
        ("1280x720 at 200", (1280, 620), 2.0),
        ("1280x720 at 150", (1280, 630), 1.5),
        ("1366x768 at 125", (1366, 690), 1.25),
        ("1920x1080", (1920, 1010), 1.0),
        ("3840x2160 at 200", (3840, 2020), 2.0),
        ("3440x1440", (3440, 1370), 1.0),
        ("5120x1440", (5120, 1370), 1.0),
        ("1080x1920 upright", (1080, 1850), 1.0),
        ("1100x3840 upright at 150", (1100, 3720), 1.5),
        ("768x1366 upright at 125", (768, 1290), 1.25),
    ];
    for (display, size, scale) in displays {
        (s.size, s.scale) = (size, scale);
        let whole = Rect::from_min_size(Pos2::ZERO, vec2(size.0 as f32, size.1 as f32) / scale);
        for layout in Layout::ready() {
            s.desk.prefs.layout.wear(&layout);
            s.wait(4);
            let to = shots.as_ref().map(|to| to.join(format!("display-{display}-{}.ppm", layout.name)));
            s.frame(to.as_deref());
            for name in ["Preview", "Go Live", "Record", "Settings", "Scenes"] {
                let (_, rect) = s.there.values().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{display}, {}: no {name}", layout.name));
                assert!(whole.contains_rect(*rect) && rect.width() > 20.0, "{display}, {}: {name} is at {rect:?}", layout.name);
            }
            // What is going on is said in words, which are not over the menus. With wide letters, the narrowest window has only room for the dot.
            let place = |name: &str| s.there.values().find(|(n, _)| n == name).unwrap().1;
            let (ready, help) = (place("Ready"), place("Help"));
            assert!(ready.left() > help.right() && (ready.width() > 40.0 || whole.width() <= 500.0), "{display}: {ready:?}, {help:?}");
        }
        s.desk.prefs.layout.wear(&Layout::default());
        s.desk.open_settings();
        for page in ["Appearance", "Stream", "Output", "Layout"] {
            s.wait(3);
            s.page(page);
            s.wait(3);
            let to = shots.as_ref().filter(|_| page != "Layout").map(|to| to.join(format!("display-{display}-settings-{page}.ppm")));
            s.frame(to.as_deref());
            let (_, ok) = s.there.values().find(|(n, _)| n == "OK").unwrap();
            assert!(whole.contains_rect(*ok), "{display}: {ok:?}");
        }
        s.click("Cancel");
        assert!(!s.desk.dialogs.in_front(), "{display}");
    }
}

/// A small screen with everything enlarged has as little room as this.
#[test]
fn dialogs_can_be_answered_in_a_low_window() {
    let mut s = Stand::new(quiet_project(), folder());
    let id = s.add("Text");
    s.size = (1100, 480);
    s.wait(5);
    let shots = std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from);
    let input = s.desk.project.layer(id).unwrap().input;
    type Open = fn(&mut Desk, Id);
    let all: [(&str, Open, &str); 5] = [
        ("properties", |d, id| d.open_properties(id), "OK"),
        ("settings", |d, _| d.open_settings(), "Cancel"),
        ("filters", |d, id| d.open_filters(id), "Close"),
        ("server", |d, _| d.open_remote(), "Cancel"),
        ("about", |d, _| d.dialogs.about = true, "Close"),
    ];
    for (name, open, answer) in all {
        open(&mut s.desk, input);
        s.wait(20);
        s.frame(shots.as_ref().map(|to| to.join(format!("low-{name}.ppm"))).as_deref());
        // Down to the end.
        s.events.push(Event::PointerMoved(egui::pos2(550.0, 400.0)));
        s.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -3000.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE });
        s.wait(30);
        s.frame(shots.as_ref().map(|to| to.join(format!("low-{name}-end.ppm"))).as_deref());
        s.click(answer);
        s.wait(3);
        assert!(!s.desk.dialogs.in_front(), "{name}");
    }
}

#[test]
fn escape_leaves_only_what_is_in_front() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, project.whole());
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    s.click("Edit");
    assert!(s.find("Undo").is_some());
    s.key(Key::Escape, Modifiers::NONE);
    s.wait(10);
    assert!(s.find("Undo").is_none() && s.desk.chosen == Some(id), "the menu is gone and nothing else");
    s.desk.rename(Named::Input(s.desk.project.inputs[0].id), "Color Source");
    s.wait(3);
    s.write("less");
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.desk.naming.is_none() && s.desk.project.inputs[0].name == "Color Source" && s.desk.chosen == Some(id));
    s.key(Key::Escape, Modifiers::NONE);
    assert_eq!(s.desk.chosen, None);
}

#[test]
fn the_keyboard_is_enough() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, Room::new(100.0, 100.0, 400.0, 300.0));
    project.add_scene();
    project.current = 1;
    let mut s = Stand::new(project, folder());
    s.focus("Scene 2");
    s.key(Key::F2, Modifiers::NONE);
    s.key(Key::A, Modifiers::CTRL);
    s.write("Game");
    s.key(Key::Enter, Modifiers::NONE);
    assert_eq!(s.desk.project.scenes[1].name, "Game");
    s.focus("Game");
    s.key(Key::F10, Modifiers::SHIFT);
    s.wait(10);
    s.focus("Move Up");
    s.key(Key::Enter, Modifiers::NONE);
    assert_eq!(s.desk.project.scenes[0].name, "Game");
    s.wait(10);
    s.focus("Color Source");
    s.key(Key::Space, Modifiers::NONE);
    assert_eq!(s.desk.chosen, Some(id));
    s.key(Key::ArrowRight, Modifiers::NONE);
    s.key(Key::ArrowDown, Modifiers::SHIFT);
    let place = s.desk.project.layer(id).unwrap().place;
    assert_eq!((place.x, place.y), (101.0, 110.0));
    // A button has the focus: undo works all the same, and is a button's own keys.
    s.focus("Record");
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.desk.project.layer(id).unwrap().place.y, 100.0);
    s.key(Key::Delete, Modifiers::NONE);
    assert!(s.desk.project.layer(id).is_some());
    s.focus("Color Source");
    s.remove_with(Key::Delete);
    assert!(s.desk.project.layer(id).is_none());
}

#[test]
fn cancelling_what_is_new_takes_it_away_and_otherwise_restores_it() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Text(Text::default()), Room::new(100.0, 100.0, 400.0, 120.0));
    let mut s = Stand::new(project, folder());
    s.click("Add Source");
    s.click("Image");
    s.click("Add");
    s.wait(3);
    assert_eq!(s.desk.project.scene().layers.len(), 2);
    s.click("Cancel");
    assert_eq!((s.desk.project.scene().layers.len(), s.desk.project.inputs.len()), (1, 1));
    s.desk.chosen = Some(id);
    s.wait(2);
    s.click("Source Properties");
    let Source::Text(text) = &mut s.desk.project.inputs[0].source else { panic!() };
    text.text = "Something else that is longer".into();
    s.desk.project.layer_mut(id).unwrap().place.w = 900.0;
    s.wait(2);
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.desk.dialogs.properties.is_none());
    let Source::Text(text) = &s.desk.project.inputs[0].source else { panic!() };
    assert_eq!((text.text.as_str(), s.desk.project.layer(id).unwrap().place.w), (Text::default().text.as_str(), 400.0));
}

#[test]
fn one_that_is_there_is_added_to_another_scene_and_copied_and_pasted() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, Room::new(100.0, 100.0, 400.0, 300.0));
    project.add_scene();
    let mut s = Stand::new(project, folder());
    s.click("Add Source");
    s.click("Color Source");
    s.click("Existing Color Source");
    s.click("Add");
    assert_eq!((s.desk.project.inputs.len(), s.desk.project.scene().layers.len()), (1, 1));
    assert_eq!(s.desk.project.scene().layers[0].place, Room::new(100.0, 100.0, 400.0, 300.0));
    s.desk.copy();
    s.desk.paste(false);
    assert_eq!((s.desk.project.inputs.len(), s.desk.project.scene().layers.len()), (1, 2));
    s.desk.paste(true);
    assert_eq!((s.desk.project.inputs.len(), s.desk.project.scene().layers.len()), (2, 3));
}

#[test]
fn a_new_profile_and_a_new_collection_leave_the_others_as_they_are() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, project.whole());
    let mut s = Stand::new(project, folder());
    s.desk.settings.stream.rate = 4321;
    for (menu, name) in [("Scene Collection", "Talk"), ("Profile", "Slow")] {
        s.click(menu);
        s.click("New");
        s.wait(3);
        s.write(name);
        s.key(Key::Enter, Modifiers::NONE);
        s.wait(3);
        assert!(s.desk.dialogs.question.is_none(), "{:?}", s.desk.dialogs.wrong);
    }
    assert_eq!((s.desk.prefs.collection.as_str(), s.desk.prefs.profile.as_str()), ("Talk", "Slow"));
    assert!(s.desk.project.scene().layers.is_empty() && s.desk.settings.stream.rate == Settings::default().stream.rate);
    for menu in ["Scene Collection", "Profile"] {
        s.click(menu);
        s.click("Untitled");
        s.wait(3);
    }
    assert_eq!((s.desk.project.scene().layers.len(), s.desk.settings.stream.rate), (1, 4321));
}

#[test]
fn a_question_is_only_about_what_it_names() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Scene Collection");
    s.click("New");
    s.wait(3);
    s.write("Talk");
    s.key(Key::Enter, Modifiers::NONE);
    s.wait(3);
    s.click("Scene Collection");
    s.click("Remove");
    s.wait(3);
    assert!(s.find("\"Talk\" will be deleted. This cannot be undone.").is_some());
    // Another program changes to the other one meanwhile.
    s.desk.switch(Shelf::Scenes, "Untitled".into());
    s.wait(3);
    assert!(s.desk.dialogs.question.is_none(), "the answer would be about Untitled");
    assert_eq!(Shelf::Scenes.names(&s.home, "Untitled"), ["Talk", "Untitled"]);
}

#[test]
fn what_cannot_be_written_does_not_come_in() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [1, 2, 3], seen: 1.0 }, project.whole());
    let mut s = Stand::new(project.clone(), folder());
    // Where its file is written first, there is a folder.
    let wall = s.home.join("scenes").join("New.new");
    std::fs::create_dir_all(&wall).unwrap();
    let file = s.home.join("New.json");
    std::fs::write(&file, serde_json::to_vec(&project).unwrap()).unwrap();
    s.desk.import(Shelf::Scenes, &file);
    assert_eq!((s.desk.prefs.collection.as_str(), s.desk.project.scene().layers.len()), ("Untitled", 1));
    assert_eq!(s.desk.notices.len(), 1, "{:?}", s.desk.notices);
    // It does not come in later either, when nobody expects it any more.
    std::fs::remove_dir(wall).unwrap();
    assert!(s.desk.saver.done().is_ok());
    assert_eq!(Shelf::Scenes.names(&s.home, "Untitled"), ["Untitled"]);
}

#[test]
fn the_sounds_of_all_scenes_are_set_in_the_settings() {
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.open_settings();
    s.desk.dialogs.sheet.as_mut().unwrap().page = Page::Audio;
    s.wait(10);
    // The second place for a microphone: the first one stays free.
    let list = s.at("Mic/Aux 2") + vec2(200.0, 0.0);
    s.press(list);
    // The device for monitoring has one, too.
    s.press(s.near("Default", list));
    s.click("OK");
    let input = &s.desk.project.inputs[0];
    assert!(input.global && input.name == "Mic/Aux 2" && s.desk.program.heard(input).1 == 1.0, "{input:?}");
    assert!(s.desk.project.scene().layers.is_empty());
}

#[test]
fn a_dock_that_is_hidden_comes_back_from_the_menu() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Panels");
    s.click("Stats");
    s.wait(10);
    assert!(s.find("CPU Usage").is_some());
    // Its button shows up when the mouse is over the title.
    let edge = s.there.values().find(|(n, _)| n == "CPU Usage").unwrap().1;
    s.events.push(Event::PointerMoved(edge.min - vec2(0.0, 14.0)));
    s.wait(3);
    s.click("Hide Stats");
    s.wait(3);
    assert!(s.find("CPU Usage").is_none());
}

#[test]
fn a_locked_preview_moves_nothing_and_zoom_keeps_what_is_under_the_mouse() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, Room::new(100.0, 100.0, 400.0, 300.0));
    let mut s = Stand::new(project, folder());
    s.desk.sight.locked = true;
    s.drag(s.on_canvas(300.0, 200.0), s.on_canvas(700.0, 500.0));
    assert_eq!(s.desk.project.layer(id).unwrap().place.x, 100.0);
    s.desk.sight.locked = false;
    s.desk.sight.zoom = Some(1.0);
    s.wait(2);
    // In the middle of the preview is the middle of the canvas, pixel for pixel.
    let middle = s.at("Preview");
    s.press(middle + vec2(300.0 - 960.0, 200.0 - 540.0).clamp(vec2(-250.0, -150.0), vec2(250.0, 150.0)));
    assert_eq!(s.desk.chosen, None);
    s.desk.project.layer_mut(id).unwrap().place = Room::new(860.0, 440.0, 200.0, 200.0);
    s.wait(2);
    s.drag(middle, middle + vec2(33.0, 0.0));
    assert!((s.desk.project.layer(id).unwrap().place.x - 893.0).abs() < 0.6, "{:?}", s.desk.project.layer(id).unwrap().place);
}

#[test]
fn stopping_asks_when_that_is_wanted() {
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.prefs.ask_stop_record = true;
    s.records();
    s.wait(50);
    s.click("Stop Recording");
    assert_eq!(s.desk.dialogs.sure, Some(Sure::StopRecording));
    s.click("Keep Going");
    assert!(s.desk.busy());
    s.over();
}

#[cfg(windows)]
#[test]
fn the_menu_beside_the_clock_records_and_asks_like_the_buttons() {
    let mut s = Stand::new(quiet_project(), folder());
    let (says, acts) = s.desk.tray();
    assert_eq!((says.as_str(), acts), ("Umbercast: Ready", [(Act::StartStream, true), (Act::StartRecording, true), (Act::HideAll, true)]));
    // Nothing is left of what it showed.
    assert!(!s.desk.chosen_in_tray(Act::StopRecording) && !s.desk.busy());
    assert!(!s.desk.chosen_in_tray(Act::StartRecording) && s.desk.busy());
    s.wait(80);
    let (says, acts) = s.desk.tray();
    assert_eq!((says.as_str(), acts[1]), ("Umbercast: Recording", (Act::StopRecording, true)));
    s.desk.prefs.ask_stop_record = true;
    assert!(s.desk.chosen_in_tray(Act::StopRecording), "the question has to be seen");
    assert_eq!(s.desk.dialogs.sure, Some(Sure::StopRecording));
    s.desk.dialogs.sure = None;
    s.desk.prefs.ask_stop_record = false;
    s.wait(80);
    assert!(!s.desk.chosen_in_tray(Act::StopRecording));
    s.over();
    // No platform is chosen: that has to be seen as well.
    assert!(s.desk.chosen_in_tray(Act::StartStream) && !s.desk.busy());
    assert!(!s.desk.chosen_in_tray(Act::HideAll));
    let (says, acts) = s.desk.tray();
    assert_eq!((says.as_str(), acts[2]), ("Umbercast: Hidden", (Act::ShowAll, true)));
}

#[test]
fn panels_glide_to_where_they_belong_unless_motion_is_off() {
    let mut s = Stand::new(quiet_project(), folder());
    let left = |s: &Stand| s.there.values().find(|(n, _)| n == "Control bar").unwrap().1.left();
    for (motion, glides) in [(Motion::Calm, true), (Motion::Off, false)] {
        s.desk.prefs.motion = Some(motion);
        s.desk.prefs.layout.wear(&Layout::default());
        s.wait(60);
        let from = left(&s);
        s.desk.prefs.layout.wear(&Layout::ready()[1]);
        s.wait(3);
        let on_its_way = left(&s);
        s.wait(60);
        let to = left(&s);
        assert!(from > to + 100.0);
        assert_eq!(on_its_way > to + 1.0, glides, "{from} {on_its_way} {to}");
    }
}

#[test]
fn a_theme_is_seen_at_once_and_only_stays_when_it_is_taken() {
    let mut s = Stand::new(quiet_project(), folder());
    let accent = || look::tone().select;
    let usual = accent();
    for (answer, stays) in [("Cancel", false), ("OK", true)] {
        s.click("Settings");
        s.page("Appearance");
        s.wait(3);
        s.click("Midnight");
        s.wait(3);
        assert!(accent() != usual, "it is there while the settings are open");
        s.click(answer);
        s.wait(3);
        assert_eq!((accent() != usual, s.desk.prefs.theme == "Midnight"), (stays, stays));
    }
}

#[test]
fn the_layout_and_the_bar_are_changed_in_the_settings() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Settings");
    s.page("Layout");
    s.wait(3);
    s.click("Little");
    s.click("Strip");
    s.click("Everything");
    s.click("Move Right: Go Live");
    s.click("Save as New Layout");
    // One that comes up meanwhile is not lost.
    s.desk.prefs.layout.show(Dock::Chat);
    s.click("OK");
    let layout = &s.desk.prefs.layout;
    assert_eq!(layout.tools[..2], [Tool::Delay, Tool::Live]);
    assert!(layout.places.iter().any(|p| p.dock == Dock::Chat && p.shown) && layout.places.iter().any(|p| p.dock == Dock::Scenes && p.area == Area::Bottom));
    assert_eq!((s.desk.prefs.layouts.len(), &s.desk.prefs.layouts[0].name), (1, &layout.name));
    s.wait(2);
    assert!(s.find("Exit").is_some());
}

/// A platform that refuses every key.
/// Two scenes, each all one colour. The first one is on.
fn red_and_blue() -> Project {
    let mut p = quiet_project();
    let first = p.current;
    p.add_input(Source::Color { rgb: [200, 0, 0], seen: 1.0 }, p.whole());
    p.add_scene();
    p.add_input(Source::Color { rgb: [0, 0, 200], seen: 1.0 }, p.whole());
    p.current = first;
    p
}

impl Stand {
    /// The middle of what viewers see, red first.
    fn seen(&self) -> [u8; 3] {
        self.middle_of(self.desk.studio.view().program)
    }

    fn middle_of(&self, picture: Option<Picture>) -> [u8; 3] {
        let picture = picture.unwrap();
        let canvas = self.gpu.canvas((2, 2)).unwrap();
        umbercast_win::compose::Composer::new(&self.gpu).unwrap().scale(&picture, &canvas).unwrap();
        let p = self.gpu.read(&canvas).unwrap();
        [p[2], p[1], p[0]]
    }

    fn sees(&mut self, rgb: [u8; 3]) {
        let until = Instant::now() + Duration::from_secs(5);
        while self.seen().iter().zip(rgb).any(|(a, b)| a.abs_diff(b) > 2) {
            assert!(Instant::now() < until, "viewers see {:?} and not {rgb:?}", self.seen());
            self.wait(1);
        }
    }
}

const RED: [u8; 3] = [200, 0, 0];
const BLUE: [u8; 3] = [0, 0, 200];

#[test]
fn another_scene_comes_by_the_transition_that_is_chosen() {
    let mut s = Stand::new(red_and_blue(), folder());
    s.sees(RED);
    s.desk.project.transition.millis = 1500;
    s.click("Scene 2");
    s.wait(15);
    let half = s.seen();
    assert!(half[0] > 5 && half[0] < 195 && half[2] > 5 && half[2] < 195, "{half:?}");
    s.until("it is over", |d| d.program.passing.is_none());
    s.sees(BLUE);
    // A cut is over at once, and this scene is always reached by one.
    let cut = s.desk.project.transitions[0].id;
    s.desk.project.scenes[0].transition = Some(umbercast_core::transition::Timed { transition: cut, millis: 300 });
    s.click("Scene");
    assert!(s.desk.program.passing.is_none());
    s.sees(RED);
}

#[test]
fn a_transition_is_added_set_and_removed() {
    let mut s = Stand::new(red_and_blue(), folder());
    s.click("Transitions");
    s.click("Add Transition");
    s.click("Slide");
    s.press(s.at("Direction") + vec2(200.0, 0.0));
    s.click("Down");
    s.click("OK");
    let to = |s: &Stand| s.desk.project.way(s.desk.project.transition.transition).cloned();
    let slide = |to| Some(umbercast_core::transition::Way::Slide { to });
    assert_eq!(to(&s), slide(umbercast_core::transition::Side::Down));
    s.click("Transition Properties");
    s.click("Defaults");
    assert_eq!(to(&s), slide(umbercast_core::transition::Side::Left));
    s.click("Cancel");
    assert_eq!(to(&s), slide(umbercast_core::transition::Side::Down));
    assert!(!s.desk.history.can_undo(), "these are no steps");
    s.click("Remove Transition");
    assert_eq!(to(&s), Some(umbercast_core::transition::Way::Fade));
    s.click("Transitions");
    s.click("Add Transition");
    s.click("Luma Wipe");
    s.click("Cancel");
    assert_eq!(s.desk.project.transitions.len(), 2);
}

#[test]
fn in_the_studio_mode_viewers_see_nothing_before_a_transition() {
    let mut s = Stand::new(red_and_blue(), folder());
    let (first, second) = (s.desk.project.scenes[0].id, s.desk.project.scenes[1].id);
    s.click("Studio Mode");
    s.click("Scene 2");
    s.wait(20);
    assert_eq!((s.seen(), s.middle_of(s.desk.view.preview.clone())), (RED, BLUE));
    s.click("Transition");
    s.sees(BLUE);
    s.until("the scenes change places", |d| d.project.current == first && d.program.passing.is_none());
    // The scene viewers see is edited, and even removed: they see it as it was.
    s.click("Scene 2");
    let input = s.desk.project.inputs[1].id;
    s.click("Color Source 2");
    s.click("Remove Source");
    s.wait(2);
    s.click("Remove");
    assert!(s.desk.project.input(input).is_none());
    s.wait(20);
    assert_eq!((s.seen(), s.middle_of(s.desk.view.preview.clone())), (BLUE, [0; 3]));
    s.key(Key::Z, Modifiers::CTRL);
    assert!(s.desk.project.input(input).is_some());
    // Without a copy, it changes at once.
    s.desk.prefs.studio.apart = false;
    s.desk.project.input_mut(input).unwrap().source = Source::Color { rgb: [0, 200, 0], seen: 1.0 };
    s.sees([0, 200, 0]);
    s.click("Fade to Black (300 ms)");
    s.sees([0; 3]);
    assert_eq!(s.desk.project.current, second, "nothing to change places with");
    // What viewers see stays on, or if that is nothing, the scene that is made ready comes.
    s.click("Studio Mode");
    s.sees([0, 200, 0]);
    assert!(s.find("Transition").is_none() && s.desk.program.on.scene.id == second);
}

#[test]
fn the_t_bar_takes_viewers_there_and_back() {
    let mut s = Stand::new(red_and_blue(), folder());
    let (first, second) = (s.desk.project.scenes[0].id, s.desk.project.scenes[1].id);
    s.click("Studio Mode");
    s.click("Scene 2");
    let bar = s.there.values().find(|(n, _)| n == "T-Bar").unwrap().1;
    let at = |part: f32| egui::pos2(egui::lerp(bar.left() + 8.0..=bar.right() - 8.0, part), bar.center().y);
    s.button(at(0.0), PointerButton::Primary, true);
    for part in [0.2, 0.5] {
        s.events.push(Event::PointerMoved(at(part)));
        s.wait(5);
    }
    let half = s.seen();
    assert!(half[0].abs_diff(100) < 30 && half[2].abs_diff(100) < 30, "{half:?}");
    s.events.push(Event::PointerMoved(at(0.0)));
    s.wait(5);
    assert_eq!((s.seen(), s.desk.program.held()), (RED, None));
    for part in [0.5, 1.0, 1.0] {
        s.events.push(Event::PointerMoved(at(part)));
        s.wait(5);
    }
    // Once, though the hand is still there.
    assert_eq!((s.seen(), s.desk.program.on.scene.id, s.desk.project.current), (BLUE, second, first));
    s.button(at(1.0), PointerButton::Primary, false);
    s.wait(3);
    assert!(s.desk.bar.along == 0.0 && s.desk.program.passing.is_none());
}

#[test]
fn filters_change_what_is_seen_and_can_be_taken_back() {
    let mut s = Stand::new(red_and_blue(), folder());
    s.press(s.on_canvas(900.0, 500.0));
    let input = s.desk.project.inputs[0].id;
    s.click("Source Filters");
    s.wait(10);
    s.click("Add Filter");
    s.click("Color Correction");
    s.wait(10);
    s.press(s.at("Hue Shift") + vec2(130.0, 0.0));
    s.wait(10);
    let turned = s.seen();
    assert!(turned != RED, "{:?}", s.desk.project.filters(input));
    s.click("Turn Off Color Correction");
    s.sees(RED);
    s.click("Turn On Color Correction");
    s.sees(turned);
    s.click("Defaults");
    s.sees(RED);
    s.click("Add Filter");
    s.click("Crop/Pad");
    s.click("Move Filter Up");
    assert_eq!(s.desk.project.filters(input).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Crop/Pad", "Color Correction"]);
    s.click("Remove Filter");
    s.click("Close");
    assert!(s.desk.dialogs.filters.is_none());
    // Given to a scene.
    s.desk.set_filter(input, s.desk.project.filters(input)[0].id, |f| f.kind = Kind::Color { gamma: 0.0, contrast: 0.0, brightness: 0.0, saturation: 0.0, hue: 0.0, opacity: 1.0, multiply: [128, 255, 255], add: [0; 3] });
    s.sees([100, 0, 0]);
    let scene = s.desk.project.current;
    s.desk.copy_filters(input);
    s.desk.paste_filters(scene);
    s.sees([50, 0, 0]);
    s.wait(3);
    s.key(Key::Z, Modifiers::CTRL);
    s.sees([100, 0, 0]);
}

fn refuses() -> std::net::SocketAddr {
    use std::io::{Read, Write};
    use umbercast_core::amf::{Value, write_all};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    std::thread::spawn(move || {
        for client in server.incoming() {
            let mut client = client.unwrap();
            let mut greeting = [0; 1537];
            client.read_exact(&mut greeting).unwrap();
            client.write_all(&[&greeting[..], &greeting[1..]].concat()).unwrap();
            client.read_exact(&mut greeting[1..]).unwrap();
            let why = Value::Object(vec![("description".into(), Value::text("no such key"))]);
            let body = write_all(&[Value::text("_error"), Value::Number(1.0), Value::Null, why]);
            client.write_all(&[&[3, 0, 0, 0, 0, 0, body.len() as u8, 20, 0, 0, 0, 0], &body[..]].concat()).unwrap();
            _ = client.read_to_end(&mut Vec::new());
        }
    });
    address
}

#[test]
fn a_platform_that_refuses_is_told_about_while_the_others_go_on() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = folder();
    for (name, server) in [("Silent", silent.local_addr().unwrap()), ("Strict", refuses())] {
        settings.add_destination(Platform::Other);
        let new = settings.destinations.last_mut().unwrap();
        (new.name, new.server, new.sealed) = (name.into(), format!("rtmp://{server}/live"), umbercast_win::secret::seal("test").unwrap());
    }
    let mut s = Stand::new(quiet_project(), settings);
    s.click("Go Live");
    s.until("it is told", |d| !d.notices.is_empty());
    assert_eq!(s.desk.notices, ["Strict: no such key"]);
    s.wait(5);
    assert!(s.desk.broadcast.is_some() && s.desk.notices.len() == 1);
    // The question stays while there is something to read, though all has ended.
    assert!(!s.desk.close());
    s.desk.end_stream();
    s.wait(3);
    assert!(!s.desk.closed() && s.desk.dialogs.sure.is_none());
}

/// Four squares in a row, 200 wide, each in its own colour: the first is at the bottom.
fn squares() -> (Project, [Id; 4]) {
    let mut p = quiet_project();
    let colors = [[200, 0, 0], [0, 200, 0], [0, 0, 200], [200, 200, 0]];
    let ids = std::array::from_fn(|n| {
        let id = p.add_input(Source::Color { rgb: colors[n], seen: 1.0 }, Room::new(100.0 + 400.0 * n as f32, 400.0, 200.0, 200.0));
        let input = p.layer(id).unwrap().input;
        p.rename_input(input, ["Red", "Green", "Blue", "Yellow"][n]);
        id
    });
    (p, ids)
}

impl Stand {
    fn row(&self, name: &str) -> Pos2 {
        self.near(name, Pos2::new(230.0, 600.0))
    }

    fn click_with(&mut self, modifiers: Modifiers, pos: Pos2) {
        self.modifiers = Modifiers { command: modifiers.ctrl, ..modifiers };
        self.press(pos);
        self.modifiers = Modifiers::NONE;
        self.wait(1);
    }

    /// The colour viewers see at a point of the canvas.
    fn at_point(&self, x: u32, y: u32) -> [u8; 3] {
        let picture = self.desk.studio.view().program.unwrap();
        let canvas = self.gpu.canvas(self.desk.project.canvas).unwrap();
        umbercast_win::compose::Composer::new(&self.gpu).unwrap().scale(&picture, &canvas).unwrap();
        let pixels = self.gpu.read(&canvas).unwrap();
        let p = &pixels[(y * self.desk.project.canvas.0 + x) as usize * 4..];
        [p[2], p[1], p[0]]
    }

    fn sees_at(&mut self, x: u32, y: u32, rgb: [u8; 3]) {
        let until = Instant::now() + Duration::from_secs(5);
        while self.at_point(x, y).iter().zip(rgb).any(|(a, b)| a.abs_diff(b) > 2) {
            assert!(Instant::now() < until, "at {x}, {y} viewers see {:?} and not {rgb:?}", self.at_point(x, y));
            self.wait(1);
        }
    }

    fn names(&self) -> Vec<String> {
        self.desk.rows().iter().map(|r| format!("{}{}", if r.holder.is_some() { "- " } else { "" }, self.desk.project.input(r.layer.input).unwrap().name)).collect()
    }
}

const SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::NONE };

#[test]
fn sources_are_grouped_moved_and_ungrouped() {
    let (project, [red, green, blue, yellow]) = squares();
    let mut s = Stand::new(project, folder());
    assert_eq!(s.names(), ["Yellow", "Blue", "Green", "Red"]);
    s.click_with(Modifiers::NONE, s.row("Green"));
    s.click_with(Modifiers::CTRL, s.row("Red"));
    assert!(s.desk.is_chosen(red) && s.desk.is_chosen(green) && !s.desk.is_chosen(blue));
    let at = s.row("Red");
    s.button(at, PointerButton::Secondary, true);
    s.button(at, PointerButton::Secondary, false);
    s.wait(2);
    s.click("Group Selected Items");
    let group = s.desk.chosen.unwrap();
    assert_eq!(s.names(), ["Yellow", "Blue", "Group", "- Green", "- Red"]);
    let place = s.desk.project.layer(group).unwrap().place;
    let off = [place.x - 100.0, place.y - 400.0, place.w - 600.0, place.h - 200.0];
    assert!(off.iter().all(|o| o.abs() < 0.01), "around what is in it: {place:?}");
    s.sees_at(200, 500, [200, 0, 0]);
    s.sees_at(600, 500, [0, 200, 0]);
    // The group goes as a whole.
    s.drag(s.on_canvas(200.0, 500.0), s.on_canvas(200.0, 800.0));
    s.sees_at(200, 500, [0; 3]);
    let y = s.desk.project.layer(group).unwrap().place.centre().1 as u32;
    assert!((790..810).contains(&y), "{y}");
    s.sees_at(200, y, [200, 0, 0]);
    s.sees_at(600, y, [0, 200, 0]);
    // A double click takes one that is in it, and the group is as large as what it holds.
    let middle = s.on_canvas(600.0, y as f32);
    for _ in 0..2 {
        s.button(middle, PointerButton::Primary, true);
        s.button(middle, PointerButton::Primary, false);
    }
    s.wait(2);
    assert_eq!(s.desk.chosen, Some(green));
    s.drag(middle, s.on_canvas(900.0, y as f32));
    s.sees_at(900, y, [0, 200, 0]);
    s.sees_at(200, y, [200, 0, 0]);
    s.wait(5);
    let place = s.desk.project.layer(group).unwrap().place;
    assert!((place.x - 100.0).abs() < 0.5 && (place.w - 900.0).abs() < 12.0, "{place:?}");
    // Folded, only the group is there.
    s.click("Fold Group");
    assert_eq!(s.names(), ["Yellow", "Blue", "Group"]);
    s.click("Unfold Group");
    s.click_with(Modifiers::NONE, s.row("Group"));
    let at = s.row("Group");
    s.button(at, PointerButton::Secondary, true);
    s.button(at, PointerButton::Secondary, false);
    s.wait(2);
    s.click("Ungroup");
    assert_eq!(s.names(), ["Yellow", "Blue", "Green", "Red"]);
    s.sees_at(900, y, [0, 200, 0]);
    // All that are chosen are taken away together, and come back together.
    s.click_with(Modifiers::NONE, s.row("Yellow"));
    s.click_with(SHIFT, s.row("Green"));
    s.remove_with(Key::Delete);
    assert_eq!(s.names(), ["Red"]);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.names(), ["Yellow", "Blue", "Green", "Red"]);
    assert!(s.desk.project.layer(yellow).is_some());
}

#[test]
fn sources_are_dragged_in_the_list_and_into_groups() {
    let (mut project, [red, green, _, _]) = squares();
    let group = project.make_group(&[red, green]);
    let mut s = Stand::new(project, folder());
    assert_eq!(s.names(), ["Yellow", "Blue", "Group", "- Green", "- Red"]);
    // Between two of them.
    s.drag(s.row("Yellow"), s.row("Group") - vec2(0.0, 12.0));
    assert_eq!(s.names(), ["Blue", "Yellow", "Group", "- Green", "- Red"]);
    // Onto the group, and between what is in it.
    s.drag(s.row("Yellow"), s.row("Group"));
    assert_eq!(s.names(), ["Blue", "Group", "- Yellow", "- Green", "- Red"]);
    s.sees_at(1400, 500, [200, 200, 0]);
    s.drag(s.row("Blue"), s.row("Red") - vec2(0.0, 12.0));
    assert_eq!(s.names(), ["Group", "- Yellow", "- Green", "- Blue", "- Red"]);
    s.sees_at(1000, 500, [0, 0, 200]);
    // Out again, below the group: at the left.
    let below = s.row("Red") + vec2(0.0, 14.0);
    s.drag(s.row("Green"), Pos2::new(190.0, below.y));
    assert_eq!(s.names(), ["Group", "- Yellow", "- Blue", "- Red", "Green"]);
    s.sees_at(600, 500, [0, 200, 0]);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!(s.names(), ["Group", "- Yellow", "- Green", "- Blue", "- Red"]);
    assert_eq!(s.desk.project.holder(green).map(|h| h.id), Some(group));
}

/// A group is drawn straight onto the canvas, or first by itself if it has a filter: that looks the same.
#[test]
fn a_group_that_is_turned_and_filtered_is_where_it_was() {
    let (mut project, [red, green, blue, yellow]) = squares();
    [blue, yellow].iter().for_each(|id| project.remove_layer(*id));
    let group = project.make_group(&[red, green]);
    let mut s = Stand::new(project, folder());
    let layer = s.desk.project.layer_mut(group).unwrap();
    (layer.place, layer.degrees, layer.stretch) = (Room::new(500.0, 440.0, 900.0, 200.0), 90.0, true);
    let input = layer.input;
    // The first was at the left: it is at the top now.
    let whole = [(950, 160, [200, 0, 0]), (950, 540, [0; 3]), (950, 900, [0, 200, 0]), (600, 540, [0; 3])];
    whole.iter().for_each(|(x, y, rgb)| s.sees_at(*x, *y, *rgb));
    s.desk.project.add_filter(input, "", Kind::Color { gamma: 0.0, contrast: 0.0, brightness: 0.0, saturation: 0.0, hue: 0.0, opacity: 0.5, multiply: [255; 3], add: [0; 3] });
    whole.iter().for_each(|(x, y, rgb)| s.sees_at(*x, *y, rgb.map(|c| c / 2)));
    // What is cropped away is gone: here all of the first.
    s.desk.project.layer_mut(group).unwrap().crop.left = 300;
    s.wait(10);
    let seen: Vec<_> = (0..1080).step_by(20).map(|y| s.at_point(950, y)).filter(|c| c[0] > 20).collect();
    assert!(seen.is_empty(), "{seen:?}");
}

/// The letters of a text stay as large as they are when its file says something else.
#[test]
fn a_text_from_a_file_grows_with_what_it_says() {
    let file = std::env::temp_dir().join(format!("umbercast-says-{}.txt", std::process::id()));
    std::fs::write(&file, "One").unwrap();
    let mut s = Stand::new(quiet_project(), folder());
    let id = s.add("Text");
    let input = s.desk.project.layer(id).unwrap().input;
    s.desk.change_text(input, file.clone());
    s.until("it is read", |d| matches!(&d.project.input(input).unwrap().source, Source::Text(t) if t.sized.is_some()));
    s.wait(5);
    let before = s.desk.project.layer(id).unwrap().place;
    std::fs::write(&file, "One and two and three").unwrap();
    s.until("it is longer", |d| d.project.layer(id).unwrap().place.w > before.w * 3.0);
    let after = s.desk.project.layer(id).unwrap().place;
    std::fs::remove_file(&file).unwrap();
    assert!((after.h - before.h).abs() < 0.1 && (after.x - before.x).abs() < 0.1, "{before:?} {after:?}");
    // This is nothing the user did.
    s.wait(3);
    s.key(Key::Z, Modifiers::CTRL);
    assert!(matches!(&s.desk.project.input(input).unwrap().source, Source::Text(t) if t.file.is_none()), "only the file is taken back");
}

#[test]
fn viewers_see_a_scene_in_a_scene_as_it_was() {
    let (mut project, [red, green, _, _]) = squares();
    let inner = project.current;
    let group = project.make_group(&[red, green]);
    project.add_scene();
    let outer = project.current;
    project.add_input(Source::Scene { scene: inner }, project.whole());
    let mut s = Stand::new(project, folder());
    s.sees_at(200, 500, [200, 0, 0]);
    s.click("Studio Mode");
    s.desk.project.current = inner;
    s.wait(3);
    // One in the group is moved away, and the group is hidden.
    s.desk.project.layer_mut(red).unwrap().visible = false;
    s.desk.project.layer_mut(group).unwrap().visible = false;
    s.wait(20);
    s.sees_at(200, 500, [200, 0, 0]);
    s.sees_at(600, 500, [0, 200, 0]);
    s.desk.project.current = outer;
    s.wait(3);
    s.click("Transition");
    s.until("it is over", |d| d.program.passing.is_none());
    s.sees_at(600, 500, [0; 3]);
    s.sees_at(1000, 500, [0, 0, 200]);
}

#[test]
fn a_scene_is_shown_in_another_one() {
    let mut s = Stand::new(red_and_blue(), folder());
    let second = s.desk.project.scenes[1].id;
    s.click("Add Source");
    s.press(s.near("Scene", s.at("Group")));
    assert!(s.find("Existing Scene").is_none(), "a scene is never in itself");
    s.click("Existing Scene 2");
    s.click("Add");
    s.sees(BLUE);
    assert_eq!(s.names(), ["Scene 2", "Color Source"]);
    // It is that scene itself, not a copy.
    s.desk.project.scenes[1].layers.clear();
    s.sees(RED);
    // Now the other one cannot show this one.
    s.click_with(Modifiers::NONE, s.near("Scene 2", Pos2::new(80.0, 600.0)));
    assert_eq!(s.desk.project.current, second);
    s.click("Add Source");
    s.press(s.near("Scene", s.at("Group")));
    assert!(s.find("Existing Scene").is_none() && s.find("Existing Scene 2").is_none());
}

/// A scene that shows something without showing anybody's screen.
fn demo() -> Project {
    let mut p = quiet_project();
    let file = std::env::temp_dir().join(format!("umbercast-demo-{}.bmp", std::process::id()));
    std::fs::write(&file, sunset(960, 540)).unwrap();
    let text = |text: &str, size: f32, bold: bool| Source::Text(Text { text: text.into(), size, bold, rgb: [0xEC, 0xE6, 0xD6], ..Text::default() });
    p.add_input(Source::Picture { file: file.clone() }, p.whole());
    p.add_input(Source::Color { rgb: [0x1F, 0x2E, 0x2C], seen: 1.0 }, Room::new(0.0, 860.0, 1920.0, 220.0));
    p.add_input(text("Starting soon", 140.0, true), Room::new(90.0, 870.0, 900.0, 186.0));
    p.rename_scene(1, "Starting soon");
    p.add_scene();
    p.rename_scene(p.current, "Game");
    p.add_input(Source::Color { rgb: [0x24, 0x3B, 0x53], seen: 1.0 }, p.whole());
    p.add_input(Source::Color { rgb: [0x6F, 0xB8, 0xA2], seen: 1.0 }, Room::new(1330.0, 700.0, 540.0, 320.0));
    p.add_input(text("Round 3", 90.0, true), Room::new(60.0, 40.0, 330.0, 120.0));
    p.add_scene();
    p.rename_scene(p.current, "Back in a minute");
    p.add_input(Source::Color { rgb: [0xC9, 0x56, 0x2B], seen: 1.0 }, p.whole());
    p.add_input(text("Back in a minute", 160.0, true), Room::new(330.0, 430.0, 1260.0, 213.0));
    p.current = 1;
    p
}

/// A BMP file: a sky, a sun and hills.
fn sunset(w: usize, h: usize) -> Vec<u8> {
    let mut file = Vec::new();
    file.extend(b"BM");
    file.extend(((54 + w * h * 4) as u32).to_le_bytes());
    file.extend([0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
    file.extend((w as u32).to_le_bytes());
    file.extend((-(h as i32)).to_le_bytes());
    file.extend([1, 0, 32, 0]);
    file.extend([0; 24]);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let hill = 0.62 + 0.07 * (u * 5.0).sin() + 0.03 * (u * 13.0 + 1.0).sin();
            let near = 0.78 + 0.05 * (u * 4.0 + 2.0).sin();
            let sun = ((u - 0.68) * 16.0 / 9.0).hypot(v - 0.45) < 0.13;
            let [r, g, b] = if v > near { [28.0, 44.0, 42.0] } else if v > hill { [52.0, 78.0, 72.0] } else if sun { [250.0, 196.0, 110.0] } else { [60.0 + 190.0 * v, 74.0 + 90.0 * v, 92.0 + 8.0 * v] };
            file.extend([b as u8, g as u8, r as u8, 255]);
        }
    }
    file
}

/// Draws the window into the folder UMBERCAST_SHOTS names.
#[test]
#[ignore = "makes pictures to look at"]
fn pictures_of_the_window() {
    let Some(to) = std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from) else {
        return println!("no pictures: UMBERCAST_SHOTS names no folder");
    };
    let mut project = demo();
    project.add_input(Source::Desktop { device: Some("none".into()) }, project.whole());
    project.add_input(Source::Microphone { device: Some("none".into()) }, project.whole());
    let sounds: Vec<Id> = project.sounds().map(|i| i.id).collect();
    let mut settings = folder();
    for platform in [Platform::Twitch, Platform::YouTube, Platform::Kick] {
        settings.add_destination(platform);
    }
    settings.destinations[1].on = false;
    let mut s = Stand::new(project, settings);
    s.wait(40);
    s.desk.troubles = (Instant::now() + Duration::from_secs(3600), HashMap::new());
    for (id, level) in sounds.iter().zip([0.35, 0.09]) {
        s.desk.meters.entry(*id).or_default().show_for_test(level);
    }
    s.frame(Some(&to.join("studio.ppm")));
    s.press(s.on_canvas(400.0, 960.0));
    for (id, level) in sounds.iter().zip([0.5, 1.2]) {
        s.desk.meters.entry(*id).or_default().show_for_test(level);
    }
    s.frame(Some(&to.join("chosen.ppm")));
    s.click("Add Source");
    s.wait(20);
    s.frame(Some(&to.join("add.ppm")));
    s.click("Cancel");
    s.click("Source Properties");
    s.wait(10);
    for part in ["Outline", "Gradient"] {
        s.click(part);
    }
    s.wait(20);
    s.frame(Some(&to.join("properties.ppm")));
    s.click("Cancel");
    let camera = s.desk.project.add_input(Source::Webcam { device: "none".into(), off: false, mode: None }, s.desk.project.whole());
    s.desk.choose(Some(camera));
    s.wait(10);
    s.click("Source Properties");
    s.wait(20);
    s.frame(Some(&to.join("webcam.ppm")));
    s.click("Cancel");
    s.key(Key::Z, Modifiers::CTRL);
    let layers: Vec<Id> = s.desk.project.scene().layers.iter().skip(1).map(|l| l.id).collect();
    let before = s.desk.project.clone();
    let group = s.desk.project.make_group(&layers);
    s.desk.choose(Some(group));
    s.wait(10);
    s.click("Add Source");
    s.press(s.near("Scene", s.at("Group")));
    s.wait(10);
    s.frame(Some(&to.join("group.ppm")));
    s.click("Cancel");
    let game = s.desk.project.add_input(Source::Game(Game { pick: Pick::Front, ..Game::default() }), s.desk.project.whole());
    s.desk.choose(Some(game));
    s.wait(3);
    s.click("Properties");
    s.wait(10);
    s.frame(Some(&to.join("game-properties.ppm")));
    s.click("Cancel");
    s.desk.project.remove_layer(game);
    let film = Made::new("shot.mp4", "-f lavfi -i testsrc2=s=1280x720:r=30:d=95 -f lavfi -i sine=d=95 -c:v libx264 -preset ultrafast -pix_fmt yuv420p");
    s.desk.dropped(film.0.clone());
    s.wait(60);
    s.frame(Some(&to.join("media.ppm")));
    s.click("Properties");
    s.wait(10);
    s.frame(Some(&to.join("media-properties.ppm")));
    s.click("Cancel");
    let slides = s.desk.project.add_input(Source::Slides(Default::default()), s.desk.project.whole());
    s.desk.choose(Some(slides));
    s.wait(3);
    s.click("Properties");
    s.wait(10);
    s.frame(Some(&to.join("slides-properties.ppm")));
    s.click("Cancel");
    let page = written("shot", "<body style='background:#1b2340;color:#fff;font:64px Segoe UI;padding:60px'>A web page<p style='font-size:32px'>with a button <button style='font-size:32px'>Press</button>");
    s.desk.dropped(page.0.clone());
    s.wait(120);
    s.click("Interact");
    s.wait(10);
    s.frame(Some(&to.join("page-interact.ppm")));
    s.key(Key::Escape, Modifiers::NONE);
    s.click("Properties");
    s.click("Local file");
    s.wait(10);
    s.frame(Some(&to.join("page-properties.ppm")));
    s.click("Cancel");
    s.click("Panels");
    s.click("Web Page Panels…");
    s.wait(10);
    s.frame(Some(&to.join("page-docks.ppm")));
    s.click("Cancel");
    s.desk.project = before;
    s.desk.choose(layers.last().copied());
    s.wait(3);
    let chosen = s.desk.chosen.unwrap();
    s.desk.edit_transform(chosen);
    s.wait(10);
    s.frame(Some(&to.join("transform.ppm")));
    s.click("Close");
    for menu in ["File", "Edit", "View", "Panels", "Profile", "Scene Collection", "Help"] {
        s.click(menu);
        s.wait(12);
        s.frame(Some(&to.join(format!("menu-{menu}.ppm"))));
        s.key(Key::Escape, Modifiers::NONE);
        s.wait(3);
    }
    s.click("Studio Mode");
    s.click("Game");
    s.wait(20);
    s.frame(Some(&to.join("studio-mode.ppm")));
    s.click("Transition");
    s.wait(8);
    s.frame(Some(&to.join("studio-mode-passing.ppm")));
    s.wait(30);
    s.desk.prefs.studio.stacked = true;
    s.click("Add Quick Transition");
    s.wait(10);
    s.frame(Some(&to.join("studio-mode-stacked.ppm")));
    s.key(Key::Escape, Modifiers::NONE);
    s.desk.prefs.studio.stacked = false;
    s.click("Studio Mode");
    s.click("Starting soon");
    s.wait(30);
    s.click("Transitions");
    s.click("Add Transition");
    s.click("Luma Wipe");
    s.wait(10);
    s.frame(Some(&to.join("transition.ppm")));
    s.click("Cancel");
    let picture = s.desk.project.inputs[0].id;
    s.desk.open_filters(picture);
    s.wait(3);
    for kind in ["Color Correction", "Chroma Key", "Image Mask/Blend"] {
        s.click("Add Filter");
        s.wait(10);
        s.frame(Some(&to.join("filters-add.ppm")));
        s.click(kind);
        s.wait(10);
        s.frame(Some(&to.join(format!("filters-{}.ppm", kind.replace('/', " ")))));
    }
    s.click("Close");
    s.desk.project.filters_mut(picture).unwrap().clear();
    s.desk.open_filters(sounds[1]);
    s.wait(3);
    s.click("Add Filter");
    s.click("Compressor");
    s.wait(10);
    s.frame(Some(&to.join("filters-sound.ppm")));
    s.click("Close");
    s.desk.project.filters_mut(sounds[1]).unwrap().clear();
    s.desk.notice("Twitch: the stream key is missing.");
    s.wait(3);
    s.click("Settings");
    for page in ["General", "Appearance", "Layout", "Stream", "Output", "Video", "Accessibility", "Advanced", "Hotkeys", "Audio"] {
        s.page(page);
        s.wait(10);
        s.frame(Some(&to.join(format!("settings-{page}.ppm"))));
        // What is further down.
        for further in 2..=4 {
            s.events.push(Event::PointerMoved(egui::pos2(700.0, 400.0)));
            s.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -520.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE });
            s.wait(25);
            if matches!(page, "Appearance" | "Layout" | "General") {
                s.frame(Some(&to.join(format!("settings-{page}-{further}.ppm"))));
            }
        }
    }
    s.click("Find a setting");
    s.write("quality");
    s.wait(5);
    s.frame(Some(&to.join("settings-find.ppm")));
    s.desk.dialogs.sheet.as_mut().unwrap().find.clear();
    s.wait(2);
    s.page("Hotkeys");
    let sheet = s.desk.dialogs.sheet.as_mut().unwrap();
    let combo = Combo { key: 0x78, held: CTRL };
    sheet.hotkeys = [Act::StartStream, Act::StopStream, Act::StartRecording].map(|act| Hotkey { act, combo }).into();
    sheet.hotkeys.push(Hotkey { act: Act::StopRecording, combo: Combo { key: 0x7C, held: Held::default() } });
    s.wait(3);
    s.click("Other Keys for Stop Recording");
    s.wait(5);
    s.frame(Some(&to.join("settings-Hotkeys-chosen.ppm")));
    s.page("Output");
    for tab in [super::settings::Tab::Recording, super::settings::Tab::Audio, super::settings::Tab::Replay] {
        s.desk.dialogs.sheet.as_mut().unwrap().tab = tab;
        s.wait(10);
        s.frame(Some(&to.join(format!("settings-Output-{tab:?}.ppm"))));
    }
    // An own one, a server without encryption, and a codec with a profile.
    s.page("Stream");
    let sheet = s.desk.dialogs.sheet.as_mut().unwrap();
    sheet.settings.destinations[0].way = Way::Own(Default::default());
    sheet.settings.destinations.truncate(1);
    sheet.settings.add_destination(Platform::Other);
    sheet.settings.destinations[1].server = "rtmp://live.example.com/app".into();
    sheet.settings.destinations.swap(0, 1);
    s.size = (1280, 1000);
    s.wait(10);
    s.frame(Some(&to.join("settings-Stream-own.ppm")));
    s.size = (1280, 800);
    s.page("Output");
    s.click("Recording");
    s.wait(3);
    let sheet = s.desk.dialogs.sheet.as_mut().unwrap();
    sheet.settings.record_as(umbercast_core::Codec::ProRes);
    sheet.settings.file = umbercast_core::Container::Mp4;
    s.wait(10);
    s.frame(Some(&to.join("settings-Output-ProRes.ppm")));
    let lists: Vec<_> = s.there.values().filter(|(n, _)| n == "Video Codec").map(|(_, r)| r.center()).collect();
    s.press(*lists.iter().max_by(|a, b| a.y.total_cmp(&b.y)).unwrap() + vec2(200.0, 0.0));
    s.wait(10);
    s.frame(Some(&to.join("settings-Output-list.ppm")));
    s.key(Key::Escape, Modifiers::NONE);
    s.wait(3);
    s.click("Cancel");
    s.click("Advanced Audio Properties");
    s.wait(10);
    s.frame(Some(&to.join("sounds.ppm")));
    s.click("Close");
    s.desk.prefs.mixer_upright = false;
    s.desk.prefs.scene_grid = true;
    for theme in look::Theme::all().into_iter().map(|t| t.name) {
        s.desk.prefs.theme.clone_from(&theme);
        s.wait(5);
        s.frame(Some(&to.join(format!("theme-{theme}.ppm"))));
    }
    s.desk.prefs = Prefs { motion: Some(Motion::Off), ..Prefs::default() };
    for layout in crate::ui::Layout::ready() {
        s.desk.prefs.layout.wear(&layout);
        s.wait(20);
        s.frame(Some(&to.join(format!("layout-{}.ppm", layout.name))));
    }
    s.desk.prefs = Prefs { motion: Some(Motion::Off), ..Prefs::default() };
    s.desk.project.add_scene();
    s.size = (1920, 1200);
    s.scale = 1.5;
    s.wait(30);
    s.frame(Some(&to.join("empty.ppm")));
    s.size = (900, 600);
    s.scale = 1.0;
    s.desk.project.current = 1;
    s.wait(30);
    s.frame(Some(&to.join("small.ppm")));
    // The one for the README: something runs.
    s.desk.notices.clear();
    s.desk.project.remove_scene(s.desk.project.scenes[3].id);
    s.size = (1280, 800);
    s.desk.settings.replay.on = true;
    s.desk.start_replay();
    s.desk.record();
    s.wait(150);
    s.press(s.on_canvas(400.0, 960.0));
    for (id, level) in sounds.iter().zip([0.35, 0.09]) {
        s.desk.meters.entry(*id).or_default().show_for_test(level);
    }
    s.frame(Some(&to.join("window.ppm")));
    let file = s.desk.recording.as_ref().unwrap().file();
    s.desk.finish();
    std::fs::remove_file(file).unwrap();
}

/// A file made with FFmpeg for one test.
struct Made(PathBuf);

impl Made {
    fn new(name: &str, args: &str) -> Self {
        let file = std::env::temp_dir().join(format!("umbercast-ui-{}-{name}", std::process::id()));
        let made = std::process::Command::new("ffmpeg").args(["-y", "-v", "error"]).args(args.split(' ')).arg(&file).output().expect("these tests need FFmpeg");
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        Self(file)
    }

    /// One colour, this many seconds, 400 by 200.
    fn film(name: &str, color: &str, seconds: u32, sound: bool) -> Self {
        let tone = if sound { format!(" -f lavfi -i sine=f=1000:r=48000:d={seconds},volume=4 -c:a aac") } else { String::new() };
        Self::new(name, &format!("-f lavfi -i color=c={color}:s=400x200:r=30:d={seconds}{tone} -vf scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709 -c:v libx264"))
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        _ = std::fs::remove_file(&self.0);
    }
}

impl Stand {
    fn seconds(&self, input: Id) -> f64 {
        self.desk.played(input).unwrap().player().unwrap().status().at as f64 / 1e7
    }

    fn phase(&self, input: Id) -> umbercast_win::player::Phase {
        self.desk.played(input).unwrap().player().unwrap().status().phase
    }
}

#[test]
fn films_are_added_played_and_moved_through() {
    use umbercast_win::player::Phase as Deck;
    let (red, blue) = (Made::film("red.mp4", "0xC80000", 20, true), Made::film("blue.mp4", "0x0000C8", 20, false));
    let mut s = Stand::new(quiet_project(), folder());
    let layer = s.add("Media Source");
    let input = s.desk.project.layer(layer).unwrap().input;
    assert!(s.desk.troubles.1.values().all(String::is_empty) && s.find("Pause").is_none(), "nothing to play yet");
    s.desk.add_files(input, vec![red.0.clone(), blue.0.clone()]);
    s.sees_at(960, 540, [200, 0, 0]);
    s.wait(3);
    let place = s.desk.project.layer(layer).unwrap().place;
    assert_eq!((place.w, place.h, place.centre()), (400.0, 200.0, (960.0, 540.0)), "as large as it is, in the middle");
    assert_eq!(s.at_point(700, 540), [0, 0, 0]);
    // It is heard, and has its channel in the mixer.
    s.until("it is heard", |d| d.studio.mixer.levels().get(&input).is_some_and(|l| l[0] > 0.2));
    s.wait(3);
    assert!(s.find("Mute Media Source").is_some(), "{:?}", s.there.values().map(|t| &t.0).collect::<Vec<_>>());
    s.click("Pause");
    assert_eq!(s.phase(input), Deck::Paused);
    let at = s.seconds(input);
    s.wait(10);
    assert_eq!(s.seconds(input), at);
    // Anywhere on the line.
    let bar = s.there.values().find(|(n, _)| n == "Position").unwrap().1;
    s.press(egui::pos2(bar.left() + bar.width() * 0.5, bar.center().y));
    s.until("it jumps", |d| (d.played(input).unwrap().player().unwrap().status().at as f64 / 1e7 - 10.0).abs() < 0.6);
    s.click("Play");
    s.until("it goes on", |d| d.played(input).unwrap().player().unwrap().status().at > 105_000_000);
    s.click("Next File");
    s.sees_at(960, 540, [0, 0, 200]);
    s.click("Previous File");
    s.sees_at(960, 540, [200, 0, 0]);
    s.click("Stop");
    s.sees_at(960, 540, [0, 0, 0]);
    s.click("Restart");
    s.sees_at(960, 540, [200, 0, 0]);
    // The same with keys, from anywhere.
    let combo = Combo { key: 0x77, held: CTRL };
    s.desk.project.hotkeys = [Act::Play(input), Act::Halt(input)].map(|act| Hotkey { act, combo }).to_vec();
    s.hot(combo);
    assert_eq!(s.phase(input), Deck::Paused);
    s.hot(combo);
    assert_eq!(s.phase(input), Deck::Playing);
    // Undone, it is an empty one again, and then none.
    s.key(Key::Z, Modifiers::CTRL);
    s.wait(3);
    assert!(s.desk.played(input).is_none() || s.desk.project.input(input).is_none());
}

#[test]
#[ignore = "pictures of the bar for each source, for UMBERCAST_SHOTS"]
fn pictures_of_the_bar() {
    let Some(to) = std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from) else {
        return println!("no pictures: UMBERCAST_SHOTS names no folder");
    };
    let film = Made::new("bar.mp4", "-f lavfi -i testsrc2=s=1280x720:r=30:d=95 -f lavfi -i sine=d=95 -c:v libx264 -preset ultrafast -pix_fmt yuv420p");
    let page = written("bar", "<body style='background:#1b2340'>");
    let game = |pick, program: &str, title: &str| Source::Game(Game { pick, program: program.into(), title: title.into(), cursor: true });
    let all = [
        // Not the one that fills a display: the user may play it just now.
        game(Pick::Window, "chess.exe", "Chess: the game of kings"),
        game(Pick::Front, "", ""),
        Source::Display { device: "none".into(), cursor: true },
        Source::Webcam { device: "none".into(), off: true, mode: None },
        Source::Microphone { device: None },
        Source::Program { program: "chess.exe".into(), title: "Chess: the game of kings".into() },
        Source::Media(Media { files: vec![film.0.clone()], ..Media::default() }),
        Source::Picture { file: "C:/Pictures/a picture.png".into() },
        Source::Text(Text { text: "Starting soon".into(), ..Text::default() }),
        Source::Color { rgb: [201, 86, 43], seen: 0.8 },
        Source::Browser(umbercast_core::project::Page { file: Some(page.0.clone()), ..Default::default() }),
    ];
    let mut project = quiet_project();
    let layers = all.map(|source| project.add_input(source, project.whole()));
    let mut s = Stand::new(project, folder());
    for (kind, size) in [("wide", s.size), ("small", (560, 700))] {
        s.size = size;
        for (n, layer) in layers.iter().enumerate() {
            s.desk.choose(Some(*layer));
            s.wait(40);
            s.frame(Some(&to.join(format!("bar-{kind}-{n:02}.ppm"))));
        }
    }
}

#[test]
fn a_game_is_captured_in_one_of_three_ways() {
    let mut project = quiet_project();
    // Not the one that fills a display: the user may play it just now.
    let game = Game { pick: Pick::Window, program: "no such.exe".into(), ..Game::default() };
    let layer = project.add_input(Source::Game(game), project.whole());
    let input = project.layer(layer).unwrap().input;
    let mut s = Stand::new(project, folder());
    s.desk.choose(Some(layer));
    s.until("it says why nothing is seen", |d| d.studio.sources.open().inputs.get(&input).and_then(|l| l.trouble()).as_deref() == Some("no such.exe is not running."));
    s.wait(4);
    // The bar has one list for all: its name is not one of those in the properties.
    assert!(s.find("Game").is_some() && s.find("Capture specific window").is_none());
    s.click("Source Properties");
    s.wait(4);
    s.click("Capture specific window");
    s.wait(4);
    s.click("Capture foreground window with hotkey");
    s.wait(4);
    assert!(s.find("[no such.exe]: ").is_none(), "no window is chosen this way");
    s.click("Capture Cursor");
    s.click("OK");
    let Source::Game(game) = &s.desk.project.input(input).unwrap().source else { panic!() };
    assert_eq!((game.pick, game.cursor), (Pick::Front, false));
    s.until("it waits", |d| d.studio.sources.open().inputs.get(&input).and_then(|l| l.trouble()).as_deref() == Some("It waits for its hotkey."));
    assert!(s.desk.can(Act::Grab(input)) && !s.desk.can(Act::LetGo(input)));
    // The bar leads to its keys.
    s.wait(4);
    s.click("Hotkeys");
    s.wait(4);
    let key = |s: &Stand, name: &str| s.find(&format!("{name}: None")).is_some();
    assert!(key(&s, r#"Game Capture "Game Capture", Capture foreground window"#) && key(&s, r#"Game Capture "Game Capture", Deactivate capture"#));
    assert!(!key(&s, "General, Start Streaming"), "only what is about this source");
}

/// There is no camera in tests, so it cannot say what it can.
#[cfg(windows)]
#[test]
fn the_size_of_a_camera_is_chosen_in_its_properties() {
    let mut project = quiet_project();
    let hd = umbercast_core::project::Mode { size: (1280, 720), fps: 30 };
    let camera = project.add_input(Source::Webcam { device: "none".into(), off: true, mode: Some(hd) }, Room::new(100.0, 100.0, 320.0, 180.0));
    let mut s = Stand::new(project, folder());
    s.desk.choose(Some(camera));
    s.wait(4);
    s.click("Source Properties");
    s.wait(4);
    let mode = |s: &Stand| if let Source::Webcam { mode, .. } = &s.desk.project.inputs[0].source { *mode } else { panic!("no camera") };
    assert_eq!(mode(&s), Some(hd));
    s.click("1280 × 720, 30 FPS");
    s.wait(4);
    assert!(s.find("The camera says what else it can once it is on.").is_some());
    s.click("Best");
    s.wait(4);
    assert_eq!(mode(&s), None);
}

#[test]
fn the_bar_has_what_is_needed_most_of_each_source() {
    let mut project = quiet_project();
    let whole = project.whole();
    let small = Room::new(100.0, 100.0, 320.0, 180.0);
    let mut add = |source, place| {
        let layer = project.add_input(source, place);
        (layer, project.layer(layer).unwrap().input)
    };
    let (camera, eye) = add(Source::Webcam { device: "none".into(), off: false, mode: None }, small);
    let (sound, ear) = add(Source::Microphone { device: Some("none".into()) }, whole);
    let (words, text) = add(Source::Text(Text { text: "Soon".into(), ..Text::default() }), small);
    let (box_, color) = add(Source::Color { rgb: [200, 0, 0], seen: 1.0 }, small);
    let (lines, _) = add(Source::Text(Text { text: "One\nTwo".into(), ..Text::default() }), small);
    let mut s = Stand::new(project, folder());
    let chosen = |s: &mut Stand, layer| {
        s.desk.choose(Some(layer));
        s.wait(4);
    };
    chosen(&mut s, camera);
    s.click("Deactivate");
    s.wait(4);
    assert!(matches!(&s.desk.project.input(eye).unwrap().source, Source::Webcam { device, off: true, .. } if device == "none"));
    s.until("it says that it is off", |d| d.studio.sources.open().inputs.get(&eye).and_then(|l| l.trouble()).as_deref() == Some("The camera is switched off."));
    s.click("Activate");
    s.wait(4);
    assert!(matches!(s.desk.project.input(eye).unwrap().source, Source::Webcam { off: false, .. }));
    s.click("Fit to Screen");
    s.wait(2);
    assert_eq!(s.desk.project.layer(camera).unwrap().place, whole);

    // Of a sound there is nothing to fit.
    chosen(&mut s, sound);
    assert!(s.find("Fit to Screen").is_none() && s.find("Device").is_some());
    let name = s.desk.project.input(ear).unwrap().name.clone();
    // One in the mixer, one in the bar.
    s.press(s.near(&format!("Mute {name}"), egui::pos2(600.0, 520.0)));
    assert!(s.desk.project.input(ear).unwrap().muted);

    chosen(&mut s, words);
    s.focus("Text to Show");
    s.key(Key::A, Modifiers::CTRL);
    s.write("Now");
    s.wait(2);
    assert!(matches!(&s.desk.project.input(text).unwrap().source, Source::Text(t) if t.text == "Now"));
    chosen(&mut s, lines);
    assert!(s.find("It has several lines. Edit them in Properties.").is_some(), "one line would lose the other");

    chosen(&mut s, box_);
    let bar = s.there.values().find(|(n, _)| n == "Color Opacity").unwrap().1;
    // On the right are the numbers.
    s.press(egui::pos2(bar.left() + bar.width() * 0.3, bar.center().y));
    let Source::Color { rgb, seen } = s.desk.project.input(color).unwrap().source else { panic!() };
    assert!(rgb == [200, 0, 0] && (0.4..0.6).contains(&seen), "{seen}");
    // To look at one changes nothing.
    let before = s.desk.project.clone();
    for layer in [camera, sound, words, lines, box_] {
        chosen(&mut s, layer);
    }
    assert_eq!(s.desk.project, before);
}

#[test]
fn what_is_played_has_filters_for_its_picture_and_its_sound() {
    let red = Made::film("filters.mp4", "0xC80000", 20, true);
    let mut project = quiet_project();
    let layer = project.add_input(Source::Media(Media { files: vec![red.0.clone()], looped: true, ..Media::default() }), project.whole());
    let input = project.layer(layer).unwrap().input;
    let mut s = Stand::new(project, folder());
    s.desk.choose(Some(layer));
    s.sees_at(960, 540, [200, 0, 0]);
    s.until("it is heard", |d| d.studio.mixer.levels().get(&input).is_some_and(|l| l[0] > 0.2));
    s.wait(2);
    s.click("Filters");
    s.click("Add Filter");
    assert!(s.find("Audio Filters").is_some() && s.find("Video Filters").is_some());
    s.click("Gain");
    s.click("Add Filter");
    s.click("Color Correction");
    s.wait(2);
    let kinds: Vec<&str> = s.desk.project.filters(input).iter().map(|f| f.kind.label()).collect();
    assert_eq!(kinds, ["Gain", "Color Correction"]);
    for filter in s.desk.project.filters_mut(input).unwrap() {
        match &mut filter.kind {
            umbercast_core::filter::Kind::Gain { db } => *db = -30.0,
            umbercast_core::filter::Kind::Color { brightness, .. } => *brightness = -1.0,
            _ => {}
        }
    }
    s.sees_at(960, 540, [0, 0, 0]);
    s.until("it is quieter", |d| d.studio.mixer.levels().get(&input).is_some_and(|l| l[0] > 0.0 && l[0] < 0.05));
}

#[test]
fn pictures_follow_each_other_and_files_are_put_in_order() {
    let still = |name: &str, color: &str| Made::new(name, &format!("-f lavfi -i color=c={color}:s=400x200 -frames:v 1"));
    let [red, green, blue] = [("slide-r.png", "0xC80000"), ("slide-g.png", "0x00C800"), ("slide-b.png", "0x0000C8")].map(|(n, c)| still(n, c));
    let mut s = Stand::new(quiet_project(), folder());
    let layer = s.add("Image Slide Show");
    let input = s.desk.project.layer(layer).unwrap().input;
    let Source::Slides(slides) = &mut s.desk.project.input_mut(input).unwrap().source else { panic!() };
    (slides.every, slides.fade) = (400, 100);
    s.desk.add_files(input, vec![red.0.clone(), green.0.clone(), blue.0.clone()]);
    for color in [[200, 0, 0], [0, 200, 0], [0, 0, 200], [200, 0, 0]] {
        s.sees_at(960, 540, color);
    }
    assert!(s.find("Position").is_none() && s.find("Mute Image Slide Show").is_none(), "neither a line nor a sound");
    s.click("Properties");
    let named = |f: &Made| f.0.file_name().unwrap().to_string_lossy().into_owned();
    s.click(&named(&blue));
    s.click("Move File Up");
    s.click("Move File Up");
    s.click(&named(&green));
    s.click("Remove File");
    s.click("OK");
    let Source::Slides(slides) = &s.desk.project.input(input).unwrap().source else { panic!() };
    assert_eq!(slides.files, [blue.0.clone(), red.0.clone()]);
}

#[test]
fn films_that_are_dropped_play_and_missing_ones_say_so() {
    let red = Made::film("dropped.mp4", "0xC80000", 5, false);
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.dropped(red.0.clone());
    s.sees_at(960, 540, [200, 0, 0]);
    let input = s.desk.project.inputs[0].id;
    let Source::Media(media) = &mut s.desk.project.input_mut(input).unwrap().source else { panic!() };
    media.files = vec![std::env::temp_dir().join("umbercast-not-there.mp4")];
    s.until("it says what is wrong", |d| d.troubles.1.get(&input).is_some_and(|why| why.contains("umbercast-not-there.mp4")));
}

#[test]
fn a_stinger_plays_over_the_change_of_scenes() {
    // Its left half can be seen through.
    let film = Made::new("stinger.webm", "-f lavfi -i color=c=0x00C800:s=320x180:r=30:d=1.5 -vf scale=out_color_matrix=bt709:out_range=tv,format=yuva420p,geq=lum='lum(X,Y)':cb='cb(X,Y)':cr='cr(X,Y)':a='if(lt(X,W/2),0,255)' -c:v libvpx -auto-alt-ref 0 -pix_fmt yuva420p -b:v 1M");
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [200, 0, 0], seen: 1.0 }, project.whole());
    let (first, second) = (project.current, project.add_scene());
    project.add_input(Source::Color { rgb: [0, 0, 200], seen: 1.0 }, project.whole());
    project.current = first;
    let mut s = Stand::new(project, folder());
    s.click("Transitions");
    s.click("Add Transition");
    s.click("Stinger");
    s.wait(2);
    assert!(s.find("No video is chosen yet.").is_some());
    let id = s.desk.project.transitions.last().unwrap().id;
    s.desk.project.transitions.last_mut().unwrap().way = umbercast_core::transition::Way::Stinger { file: film.0.clone(), point: 700, dip: true };
    s.until("its length is known", |d| d.studio.sources.open().films.values().any(|f| f.status().long > 0));
    s.wait(3);
    assert!(s.find("The video takes 1500 ms.").is_some(), "{:?}", s.there.values().map(|t| &t.0).collect::<Vec<_>>());
    s.click("OK");
    assert_eq!(s.desk.project.transition.transition, id, "a new one is used at once");
    for scene in [second, first] {
        let (old, new) = if scene == second { ([200, 0, 0], [0, 0, 200]) } else { ([0, 0, 200], [200, 0, 0]) };
        s.desk.show_scene(scene);
        s.wait(1);
        let begun = Instant::now();
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6);
        let mut seen = Vec::new();
        while s.desk.program.passing.is_some() {
            assert!(begun.elapsed() < Duration::from_secs(5));
            let at = begun.elapsed().as_millis();
            let (left, right) = (s.at_point(400, 500), s.at_point(1500, 500));
            // A slow computer looks for a while, and what it sees is from some time in it.
            seen.push((at, begun.elapsed().as_millis(), left, right));
            s.wait(1);
        }
        let (last, long) = (seen.last().unwrap().0, begun.elapsed().as_millis());
        assert!(last < 1800 && long >= 1400, "it takes as long as the video: from {last} to {long}");
        let within = |from: u128, to: u128| seen.iter().filter(move |(at, done, ..)| *at >= from && *done < to);
        assert!(within(150, 1300).all(|(.., right)| near(*right, [0, 200, 0])), "{seen:?}");
        assert!(within(0, 500).all(|(_, _, left, _)| near(*left, old)), "{seen:?}");
        assert!(within(850, 1300).all(|(_, _, left, _)| near(*left, new)), "{seen:?}");
        s.sees_at(1500, 500, new);
    }
}

/// A page in a file, for as long as this is kept.
fn written(name: &str, page: &str) -> Made {
    let file = std::env::temp_dir().join(format!("umbercast-page-{}-{name}.html", std::process::id()));
    std::fs::write(&file, format!("<!doctype html><meta charset=utf-8>{page}")).unwrap();
    Made(file)
}

/// The engine, on Linux: that is this program once more.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "is begun by the others"]
fn pages_helper() {
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        umbercast_win::page::help();
    }
}

/// The engine refuses what these begin with before it starts: nothing here reaches the internet.
#[test]
fn the_address_of_a_page_is_hidden_and_encrypted() {
    let secret = "x-alerts://token-1234";
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Add Source");
    s.click("Browser");
    s.click("Add");
    s.wait(3);
    let input = s.desk.project.inputs[0].id;
    let place = s.desk.project.scene().layers[0].place;
    assert_eq!((place.w, place.h), (800.0, 600.0));
    let field = s.at("URL");
    s.press(field + vec2(200.0, 0.0));
    // This comes while the field already has the keys. It does not take them away, and nothing moves for it.
    s.until("something is said about it", |d| d.troubles.1.contains_key(&input));
    s.wait(2);
    assert_eq!(s.at("URL"), field, "nothing moves for it");
    s.write(secret);
    assert!(!s.there.values().any(|(name, _)| name.contains("token")), "it is not to be seen");
    let sealed = |d: &Desk| if let Source::Browser(page) = &d.project.input(input).unwrap().source { page.sealed.clone() } else { panic!() };
    assert_eq!(sealed(&s.desk), "", "not opened with every letter");
    s.until("it is kept", |d| !sealed(d).is_empty());
    assert_eq!(umbercast_win::secret::open(&sealed(&s.desk)).as_deref(), Some(secret));
    assert!(!serde_json::to_string(&s.desk.project).unwrap().contains("token"));
    // The Mac shows no pages yet, whatever their address is.
    let wrong = if cfg!(target_os = "macos") { "no web pages yet" } else { "https://" };
    s.until("it says what is wrong", |d| d.troubles.1.get(&input).is_some_and(|why| why.contains(wrong) && !why.contains("token")));
    s.click("Show");
    assert!(s.find(secret).is_some());
    s.click("Hide");
    assert!(s.find(secret).is_none());
    // Larger: a pixel of it stays as large as it was.
    let Source::Browser(page) = &s.desk.project.input(input).unwrap().source else { panic!() };
    let mut larger = page.clone();
    larger.size = (1600, 300);
    let old = s.desk.project.input(input).unwrap().clone();
    s.desk.change_source(&old, Source::Browser(larger));
    let now = s.desk.project.scene().layers[0].place;
    assert_eq!((now.x, now.y, now.w, now.h), (place.x, place.y, 1600.0, 300.0));
    s.click("Cancel");
    assert!(s.desk.project.inputs.is_empty(), "it was new");
}

#[test]
fn a_page_gets_a_dock_with_a_name() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Panels");
    s.click("Web Page Panels…");
    s.wait(3);
    s.press(s.at("Name") + vec2(200.0, 0.0));
    s.write("My chat");
    s.press(s.at("URL") + vec2(200.0, 0.0));
    s.write("http://chat.example/popout?key=token-1234");
    s.wait(2);
    assert!(s.there.values().any(|(name, _)| name.contains("Others in between can read")));
    s.click("OK");
    s.wait(2);
    assert_eq!(s.desk.page_rooms.len(), 1, "it has room in the window");
    let layout = &s.desk.prefs.layout;
    assert_eq!((layout.pages.len(), umbercast_win::secret::open(&layout.pages[0].sealed).as_deref()), (1, Some("http://chat.example/popout?key=token-1234")));
    let sealed = layout.pages[0].sealed.clone();
    assert!(!serde_json::to_string(&s.desk.prefs).unwrap().contains("token"));
    assert!(s.desk.docked.is_empty(), "there is no window here that it could be in");
    // Only its name is changed.
    s.click("Panels");
    s.click("Web Page Panels…");
    s.wait(3);
    s.press(s.at("Name") + vec2(330.0, 0.0));
    s.write("!");
    s.click("OK");
    s.wait(2);
    assert_eq!((s.desk.prefs.layout.pages[0].name.as_str(), &s.desk.prefs.layout.pages[0].sealed), ("My chat!", &sealed));
    s.click("Panels");
    s.click("Web Page Panels…");
    s.wait(3);
    s.click("Remove Page");
    s.click("OK");
    s.wait(2);
    assert!(s.desk.page_rooms.is_empty() && s.desk.prefs.layout.pages.is_empty());
}

#[test]
#[ignore = "starts the engine"]
fn a_page_is_on_air_and_can_be_used() {
    let page = written("use", "<style>*{margin:0}</style><div id=d style='width:800px;height:600px;background:rgb(200,0,0)' onclick='d.style.background=`rgb(0,0,200)`'></div>\
        <input id=i style='position:fixed;left:0;top:0;width:300px;height:100px;opacity:0' onkeydown='if(event.key==`Enter`&&i.value==`hello`)d.style.background=`rgb(0,200,0)`'>");
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.dropped(page.0.clone());
    s.sees_at(960, 540, [200, 0, 0]);
    s.click("Interact");
    s.wait(5);
    let name = format!("Page {}", s.desk.project.inputs[0].name);
    s.click(&name);
    s.sees_at(960, 540, [0, 0, 200]);
    let (_, room) = s.there.values().find(|(n, _)| *n == name).unwrap().clone();
    s.press(room.min + room.size() * 0.05);
    s.write("hello");
    s.key(Key::Enter, Modifiers::NONE);
    s.sees_at(960, 540, [0, 200, 0]);
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.desk.dialogs.interact.is_none());
    s.click("Refresh");
    s.sees_at(960, 540, [200, 0, 0]);
}

/// Twitch, as it answers who logs in there.
fn answer_twitch(web: &Pretend) {
    use serde_json::json;
    web.answer("POST https://id.twitch.tv/oauth2/device", 200, json!({ "device_code": "dev", "user_code": "ABCD-1234", "verification_uri": "https://www.twitch.tv/activate", "interval": 1 }));
    web.answer("POST https://id.twitch.tv/oauth2/token", 400, json!({ "message": "authorization_pending" }));
    web.answer("POST https://id.twitch.tv/oauth2/token", 200, json!({ "access_token": "token_secret", "refresh_token": "r" }));
    web.answer("GET https://id.twitch.tv/oauth2/validate", 200, json!({ "login": "streamer", "user_id": "42" }));
    web.answer("GET https://ingest.twitch.tv/ingests", 200, json!({ "ingests": [{ "name": "Frankfurt", "url_template_secure": "rtmps://fra.contribute.live-video.net/app/{stream_key}" }] }));
    web.reached("fra.contribute.live-video.net", Duration::from_millis(12));
    web.answer("POST https://api.twitch.tv/helix/eventsub/subscriptions", 202, json!({}));
}

#[test]
fn an_account_is_connected_and_its_chat_is_there() {
    use serde_json::json;
    let shots = std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from);
    let picture = |s: &mut Stand, name: &str| {
        s.wait(12);
        s.frame(shots.as_ref().map(|to| to.join(format!("{name}.ppm"))).as_deref());
    };
    let mut s = Stand::new(quiet_project(), folder());
    answer_twitch(&s.web);
    let line = s.web.line("wss://eventsub.wss.twitch.tv/ws");
    line.send(json!({ "metadata": { "message_type": "session_welcome" }, "payload": { "session": { "id": "s" } } }).to_string()).unwrap();
    s.click("Add Platform");
    s.click("Twitch");
    s.wait(4);
    picture(&mut s, "connect-first");
    s.click("Connect Account");
    s.press(s.at("Client ID") + vec2(200.0, 0.0));
    picture(&mut s, "connect-steps");
    s.write("my-app");
    s.click("Save and Connect");
    s.until("the code is shown", |d| matches!(d.accounts.login_of(Platform::Twitch), Some(crate::accounts::Login::Waiting { code, .. }) if !code.is_empty()));
    s.wait(2);
    assert!(s.find("ABCD-1234").is_some());
    picture(&mut s, "connect-code");
    s.until("it is connected", |d| d.accounts.user(Platform::Twitch).is_some());
    s.until("the servers are known", |d| !d.accounts.servers().is_empty());
    s.wait(2);
    assert!(s.find("Connected as streamer").is_some());
    picture(&mut s, "connect-done");
    s.click("OK");
    // Both docks are there now, and it is heard.
    let destination = &s.desk.settings.destinations[0];
    assert!(destination.account && destination.sealed.is_empty() && s.desk.prefs.met_chat);
    for platform in [Platform::YouTube, Platform::Kick] {
        Pretend::log_in(&s.desk.accounts, platform, "7", "streamer");
    }
    let tell = |id: &str, kind: &str, event: serde_json::Value| line.send(json!({ "metadata": { "message_id": id, "message_type": "notification", "subscription_type": kind }, "payload": { "event": event } }).to_string()).unwrap();
    for (n, (name, color, set, text)) in [
        ("Mara", "#0000FF", "moderator", "The colour of this name is dark blue, and it can be read all the same"),
        ("Nightowl", "", "", "hello from the other side of the world, this text is long enough for a second line"),
        ("Zed", "#FF69B4", "subscriber", "GG"),
    ].into_iter().enumerate() {
        tell(&format!("n{n}"), "channel.chat.message", json!({ "message_id": format!("m{n}"), "chatter_user_name": name, "color": color, "badges": [{ "set_id": set }], "message": { "text": text } }));
    }
    tell("f", "channel.follow", json!({ "user_name": "Ann" }));
    tell("r", "channel.raid", json!({ "from_broadcaster_user_name": "Gus", "viewers": 120 }));
    s.until("it is heard", |d| d.chat.said().happenings.len() == 2);
    s.web.answer("POST https://api.kick.com/public/v1/chat", 200, json!({ "data": { "is_sent": true, "message_id": "k" } }));
    s.wait(3);
    // Only to Kick.
    s.click("Write to Twitch");
    s.click("Write to YouTube");
    s.press(s.at("Send") - vec2(60.0, 0.0));
    s.write("hello Kick");
    s.key(Key::Enter, Modifiers::NONE);
    s.until("it is written", |d| d.chat.said().messages.len() == 4);
    assert!(s.desk.writing.is_empty() && s.web.heard("POST https://api.kick.com/public/v1/chat").len() == 1 && s.web.heard("POST https://api.twitch.tv/helix/chat").is_empty());
    assert_eq!(s.desk.prefs.chat_not_to, [Platform::Twitch, Platform::YouTube]);
    s.wait(2);
    picture(&mut s, "chat");
    assert!(s.there.values().any(|(name, _)| name.contains("Zed: GG")));
    // It is behind the chat.
    s.click("Activity");
    picture(&mut s, "activity");
    assert!(s.there.values().any(|(name, _)| name.contains("raids you with 120 viewers")));
    s.press(s.near("Chat", s.at("Activity")));
    s.click("Show Kick's Own Chat");
    assert_eq!(s.desk.prefs.layout.pages[0].name, "Kick Chat");
    assert!(s.desk.prefs.layout.places.iter().any(|p| p.shown && s.desk.prefs.layout.name(p.dock) == "Kick Chat"));
    // Nothing of the login is in a file that can be read.
    s.desk.save();
    s.desk.saver.wait();
    for file in ["umbercast.json", "accounts.dat", "profiles/Untitled.json"] {
        let text = std::fs::read_to_string(s.home.join(file)).unwrap();
        assert!(!text.contains("token_secret") && !text.contains("kick.com/popout"), "{file}");
    }
}

fn write_files(folder: &std::path::Path, files: &[(&str, &str)]) {
    for (file, text) in files {
        let file = folder.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}

#[test]
fn a_whole_obs_comes_in() {
    let mut s = Stand::new(quiet_project(), folder());
    let scenes = |name: &str| serde_json::json!({ "name": name, "sources": [{ "id": "scene", "name": format!("In {name}"), "settings": {}, "hotkeys": { "OBSBasic.SelectScene": [{ "key": "OBS_KEY_F7" }] } }] }).to_string();
    let service = serde_json::json!({ "type": "rtmp_common", "settings": { "service": "Twitch", "server": "auto", "key": "live_secret" } }).to_string();
    write_files(&s.desk.obs.clone(), &[
        ("user.ini", "[Basic]\nProfile=Fast\nProfileDir=Fast\nSceneCollection=Show\nSceneCollectionFile=Show\n[BasicWindow]\nAlwaysOnTop=true\nCenterSnapping=false\n"),
        ("basic/profiles/Fast/basic.ini", "[General]\nName=Fast\n[Video]\nBaseCX=1280\nBaseCY=720\nFPSCommon=30\n[SimpleOutput]\nVBitrate=7500\nRecQuality=HQ\nFilePath=//evil/share\n[Hotkeys]\nOBSBasic.StartStreaming={\"bindings\":[{\"key\":\"OBS_KEY_F1\"}]}\n[Audio]\nMeterDecayRate=11.76\n"),
        ("basic/profiles/Fast/service.json", &service),
        ("basic/profiles/Old/basic.ini", "[General]\nName=Old\n"),
        ("basic/scenes/Another.json", &scenes("Another")),
        ("basic/scenes/Show.json", &scenes("Show")),
    ]);
    // Pictures of it, for whoever wants to look.
    let shots = std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from);
    s.click("File");
    s.click("Import from OBS…");
    s.wait(20);
    s.frame(shots.as_ref().map(|to| to.join("obs-choose.ppm")).as_deref());
    assert!(s.find("Fast (in use)").is_some() && s.find("Show (in use)").is_some());
    // What is not wanted stays there.
    s.click("Old");
    s.click("Import");
    s.wait(4);
    let desk = &s.desk;
    assert_eq!((desk.prefs.profile.as_str(), desk.prefs.collection.as_str(), desk.prefs.on_top, desk.prefs.snap.centre, desk.prefs.decay), ("Fast", "Show", true, false, Decay::Medium));
    assert_eq!((desk.settings.stream.rate, desk.settings.fps, desk.project.canvas, desk.project.scene().name.as_str(), desk.project.hotkeys.len()), (7500, 30, (1280, 720), "In Show", 1));
    assert_eq!(umbercast_win::secret::open(&desk.settings.destinations[0].sealed).as_deref(), Some("live_secret"));
    assert_eq!((Shelf::Profiles.names(&s.home, "Fast"), Shelf::Scenes.names(&s.home, "Show")), (vec!["Fast".into(), "Untitled".into()], vec!["Another".into(), "Show".into(), "Untitled".into()]));
    assert!(s.there.values().any(|(name, _)| name.starts_with("1 profile, 2 scene collections, the settings of the program came along")));
    s.click("Close");
    // The key is in no file that can be read.
    s.desk.saver.wait();
    let mut folders = vec![s.home.clone()];
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).filter(|f| *f != s.desk.obs) {
            if file.is_dir() {
                folders.push(file);
            } else {
                assert!(!String::from_utf8_lossy(&std::fs::read(&file).unwrap()).contains("live_secret"), "{file:?}");
            }
        }
    }
    // From another folder, without the keys and without the settings of the program. There is a Fast already.
    let copy = s.home.join("Copy");
    std::fs::rename(s.desk.obs.join("basic/profiles/Fast"), &copy).unwrap();
    s.desk.prefs.on_top = false;
    s.desk.look_for_obs(copy);
    s.wait(2);
    s.click("Stream keys");
    s.click("Import");
    s.wait(4);
    assert_eq!((s.desk.prefs.profile.as_str(), s.desk.prefs.on_top, s.desk.settings.destinations[0].sealed.as_str()), ("Fast 2", false, ""));
    // Somebody else may have made it: it does not go live by itself, and writes nothing where they say.
    assert!(!s.desk.settings.destinations[0].on && s.desk.settings.hotkeys.is_empty() && s.desk.settings.folder != std::path::Path::new("//evil/share"));
    s.wait(20);
    s.frame(shots.as_ref().map(|to| to.join("obs-told.ppm")).as_deref());
    assert!(s.there.values().any(|(name, _)| name.contains("the stream key of Twitch did not come along")));
    s.click("Close");
    // Where there is none, that is said, and there is nothing to do.
    s.desk.look_for_obs(s.home.join("scenes").join("none"));
    s.wait(2);
    s.wait(20);
    s.frame(shots.as_ref().map(|to| to.join("obs-none.ppm")).as_deref());
    assert!(s.there.values().any(|(name, _)| name.starts_with("There are no settings of OBS here")));
    s.click("Import");
    assert!(s.desk.dialogs.moving.is_some());
    s.click("Cancel");
    s.wait(2);
    assert!(!s.desk.dialogs.in_front());
}

#[test]
fn scenes_of_obs_come_in_beside_those_there_are() {
    let mut s = Stand::new(quiet_project(), folder());
    s.desk.project.add_input(Source::Color { rgb: [90, 90, 90], seen: 1.0 }, s.desk.project.whole());
    s.wait(3);
    // One that this system has, and how large its letters are if its lines are 72 high.
    let (font, letters) = if cfg!(windows) { ("Segoe UI", 53.0..56.0) } else if cfg!(target_os = "macos") { ("Arial", 64.0..65.0) } else { ("DejaVu Sans", 61.0..63.0) };
    let obs = serde_json::json!({
        "name": "Untitled", "current_scene": "Two", "sources": [
            { "id": "scene", "name": "One", "settings": { "items": [{ "name": "Label", "align": 5, "scale": { "x": 2.0, "y": 2.0 } }] } },
            { "id": "scene", "name": "Two", "settings": { "items": [{ "name": "Alerts", "align": 5 }, { "name": "Gone", "align": 5 }] } },
            { "id": "text_gdiplus", "name": "Label", "settings": { "text": "Hello", "font": { "face": font, "size": 72 } } },
            { "id": "browser_source", "name": "Alerts", "settings": { "url": "x-alerts://token-1234" } },
            { "id": "image_source", "name": "Gone", "settings": { "file": "C:/none/gone.png" } },
        ],
    });
    write_files(&s.desk.obs, &[("basic/scenes/Show.json", &obs.to_string())]);
    s.click("Scene Collection");
    s.click("Import from OBS…");
    s.click("Import");
    s.wait(4);
    // Nothing is replaced by one with the same name.
    assert_eq!((s.desk.prefs.collection.as_str(), s.desk.project.scene().name.as_str(), s.desk.project.scenes.len()), ("Untitled 2", "Two", 2));
    let label = s.desk.project.inputs.iter().find(|i| i.name == "Label").unwrap();
    let Source::Text(text) = &label.source else { panic!() };
    assert!(letters.contains(&text.size), "{}", text.size);
    let size = umbercast_win::draw::text_size(text).unwrap();
    assert_eq!(s.desk.project.scenes[0].layers[0].place, Room::new(0.0, 0.0, size.0 as f32 * 2.0, size.1 as f32 * 2.0));
    let Source::Browser(page) = &s.desk.project.inputs.iter().find(|i| i.name == "Alerts").unwrap().source else { panic!() };
    assert_eq!(umbercast_win::secret::open(&page.sealed).as_deref(), Some("x-alerts://token-1234"));
    s.desk.saver.wait();
    assert!(!std::fs::read_to_string(Shelf::Scenes.file(&s.home, "Untitled 2")).unwrap().contains("token"));
    // What is missing is said, and nothing else is clicked meanwhile.
    assert!(s.there.values().any(|(name, _)| name.starts_with("Gone: ") && name.contains("gone.png")));
    s.click("Close");
    s.wait(3);
    assert!(s.desk.dialogs.told.is_none());
    s.click("Scene Collection");
    s.click("Untitled");
    s.wait(3);
    assert_eq!(s.desk.project.scene().layers.len(), 1);
    // One of Umbercast that somebody changed opens nothing elsewhere either, and what is no such file says so.
    let mut own = quiet_project();
    own.add_input(Source::Picture { file: r"\\evil\share\x.png".into() }, own.whole());
    let file = s.home.join("Given.json");
    std::fs::write(&file, serde_json::to_vec(&own).unwrap()).unwrap();
    s.desk.import(Shelf::Scenes, &file);
    s.wait(3);
    assert_eq!((s.desk.prefs.collection.as_str(), &s.desk.project.inputs[0].source), ("Given", &Source::Picture { file: PathBuf::new() }));
    assert!(s.desk.dialogs.told.take().is_some());
    std::fs::write(&file, "nothing").unwrap();
    s.desk.import(Shelf::Scenes, &file);
    assert!(s.desk.prefs.collection == "Given" && s.desk.notices.iter().any(|n| n.contains("holds no scenes")), "{:?}", s.desk.notices);
}

#[test]
fn scenes_from_a_file_say_what_they_open_before_they_do() {
    let mut s = Stand::new(quiet_project(), folder());
    let mut given = quiet_project();
    given.add_input(Source::Browser(Default::default()), given.whole());
    given.add_global("Mic", Source::Microphone { device: None });
    write_files(&s.home, &[("Given.json", &serde_json::to_string(&given).unwrap())]);
    let file = s.home.join("Given.json");
    for (answer, now) in [("Cancel", "Untitled"), ("Import", "Given")] {
        s.desk.import(Shelf::Scenes, &file);
        s.wait(3);
        assert!(s.desk.dialogs.in_front() && s.desk.prefs.collection == "Untitled");
        assert!(s.there.values().any(|(name, _)| name.contains("has 1 web page, 1 microphone.")), "{:?}", s.there);
        s.click(answer);
        s.wait(3);
        assert!(!s.desk.dialogs.in_front() && s.desk.prefs.collection == now, "{now}");
    }
}

#[test]
fn a_profile_from_a_file_is_switched_off_and_keeps_the_folder() {
    let mut s = Stand::new(quiet_project(), folder());
    let mut given = s.desk.settings.clone();
    given.add_destination(Platform::Twitch);
    (given.folder, given.destinations[0].server) = (r"\\evil\share".into(), "rtmps://evil.example.com/app".into());
    write_files(&s.home, &[("Given.json", &serde_json::to_string(&given).unwrap())]);
    let file = s.home.join("Given.json");
    let mine = s.desk.settings.folder.clone();
    s.desk.import(Shelf::Profiles, &file);
    s.wait(2);
    let to = &s.desk.settings.destinations[0];
    assert_eq!((s.desk.prefs.profile.as_str(), &s.desk.settings.folder, to.on, to.server.as_str()), ("Given", &mine, false, ""));
    assert!(s.desk.notices.iter().any(|n| n.contains("switched off")));
}

/// Scenes and profiles can be changed from elsewhere while a dialog is open: by a hotkey, or by a Stream Deck.
#[test]
fn the_settings_never_go_into_another_collection() {
    let mut s = Stand::new(quiet_project(), folder());
    let mut other = quiet_project();
    other.add_scene();
    s.desk.saver.write(Shelf::Scenes.file(&s.home, "Other"), &other);
    s.desk.open_settings();
    s.wait(2);
    s.desk.prefs.studio.on = true;
    s.click("OK");
    s.wait(2);
    assert!(s.desk.prefs.studio.on, "it was switched on since");
    s.desk.open_settings();
    s.desk.switch(Shelf::Scenes, "Other".into());
    s.wait(2);
    assert!(s.desk.dialogs.sheet.is_none() && s.desk.project.scenes.len() == 2);
    // What cannot be saved is not left behind.
    let file = Shelf::Scenes.file(&s.home, "Other");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    s.desk.switch(Shelf::Scenes, "Untitled".into());
    assert!(s.desk.prefs.collection == "Other" && s.desk.notices.iter().any(|n| n.contains("Nothing was changed")), "{:?}", s.desk.notices);
    std::fs::remove_dir(&file).unwrap();
}

/// Imports the scene collection or pack that UMBERCAST_IMPORT names, and draws each of its scenes.
#[test]
#[ignore = "needs a file to import"]
fn a_real_one_comes_in() {
    let (Some(file), Some(to)) = (std::env::var_os("UMBERCAST_IMPORT").map(PathBuf::from), std::env::var_os("UMBERCAST_SHOTS").map(PathBuf::from)) else {
        return println!("nothing to import: UMBERCAST_IMPORT names no file, or UMBERCAST_SHOTS no folder");
    };
    let mut s = Stand::new(quiet_project(), folder());
    let begun = Instant::now();
    s.desk.import(Shelf::Scenes, &file);
    s.wait(3);
    if s.desk.dialogs.arrival.is_some() {
        s.click("Import");
    }
    println!("{} scenes, {} sources in {:?}", s.desk.project.scenes.len(), s.desk.project.inputs.len(), begun.elapsed());
    s.wait(10);
    s.frame(Some(&to.join("import-told.ppm")));
    if let Some(told) = s.desk.dialogs.told.take() {
        println!("{told:#?}");
    }
    for n in 0..s.desk.project.scenes.len() {
        s.desk.project.current = s.desk.project.scenes[n].id;
        let begun = Instant::now();
        s.wait(60);
        while begun.elapsed() < Duration::from_millis(2500) {
            s.wait(1);
        }
        s.frame(Some(&to.join(format!("import-{n}.ppm"))));
        println!("{}: trouble {:?}", s.desk.project.scenes[n].name, s.desk.troubles.1.values().collect::<Vec<_>>());
    }
}

/// What the window costs, to compare before and after a change.
#[test]
#[ignore = "only alone"]
fn what_the_window_costs() {
    use umbercast_win::clock::used;
    let mut project = quiet_project();
    let whole = project.whole();
    for n in 0..12 {
        project.add_input(Source::Text(Text { text: format!("Text {n}"), ..Text::default() }), whole);
    }
    let mut s = Stand::new(project, folder());
    s.size = (2560, 1440);
    s.wait(30);
    let measure = |s: &mut Stand, what: &str| {
        let (from, before) = (Instant::now(), used().0);
        s.wait(240);
        println!("{what:<24} {:5.1} % of a processor, {:3.0} times a second", (used().0 - before).as_secs_f64() / from.elapsed().as_secs_f64() * 100.0, 240.0 / from.elapsed().as_secs_f64());
    };
    measure(&mut s, "the window");
    s.ctx.disable_accesskit();
    measure(&mut s, "without a screen reader");
    s.desk.open_settings();
    measure(&mut s, "with the settings");
    s.desk.dialogs.sheet = None;
    let (from, before) = (Instant::now(), used().0);
    std::thread::sleep(Duration::from_secs(4));
    println!("{:<24} {:5.1} % of a processor", "nobody draws it", (used().0 - before).as_secs_f64() / from.elapsed().as_secs_f64() * 100.0);
}
