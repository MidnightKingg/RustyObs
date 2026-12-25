//! The window without a window: what a user does to it, and pictures of it.

use egui::accesskit::NodeId;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use rusty_core::geometry::Rect as Room;
use rusty_core::project::{Project, Source, Text};
use rusty_win::gpu::Gpu;
use rusty_win::show::Brush;

use super::*;
use crate::reel::Phase;
use crate::settings::{Destination, Platform};
use crate::window::Textures;

impl Drop for Stand {
    fn drop(&mut self) {
        self.desk.finish();
        self.desk.saver = Saver::new(PathBuf::new());
        _ = std::fs::remove_dir_all(&self.home);
    }
}

struct Stand {
    gpu: Gpu,
    ctx: egui::Context,
    desk: Desk,
    textures: Textures,
    brush: Brush,
    home: PathBuf,
    size: (u32, u32),
    scale: f32,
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
        let gpu = Gpu::new().unwrap();
        let studio = Studio::start(&gpu, &project, 60, || {}).unwrap();
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("rustyobs-ui-{}-{n}", std::process::id()));
        let ctx = egui::Context::default();
        look::dress(&ctx);
        ctx.enable_accesskit();
        let mut this = Self {
            home: home.clone(),
            desk: Desk::new(studio, project, settings, home, 0, Vec::new()),
            brush: Brush::new(&gpu).unwrap(),
            gpu,
            ctx,
            textures: Textures::default(),
            size: (1280, 800),
            scale: 1.0,
            there: HashMap::new(),
            takes_keys: Vec::new(),
            events: Vec::new(),
            modifiers: Modifiers::NONE,
            begun: Instant::now(),
        };
        this.wait(4);
        this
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
        let mut out = self.ctx.run_ui(input, |ui| self.desk.show(ui));
        if let Some(update) = std::mem::take(&mut out.platform_output).accesskit_update {
            self.there.clear();
            self.takes_keys = update.nodes.iter().filter(|(_, node)| node.supports_action(egui::accesskit::Action::Focus)).map(|(id, _)| *id).collect();
            for (id, node) in update.nodes {
                if let (Some(name), Some(b)) = (node.label().or(node.value()), node.bounds()) {
                    let rect = Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                    self.there.insert(id, (name.to_owned(), rect * (1.0 / self.scale)));
                }
            }
        }
        let canvas = self.gpu.canvas(self.size).unwrap();
        let (brush, background) = (&mut self.brush, egui::Rgba::from(look::ENAMEL).to_array());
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

    fn at(&self, name: &str) -> Pos2 {
        self.find(name).unwrap_or_else(|| panic!("no {name:?} among {:?}", self.there.values().map(|t| &t.0).collect::<Vec<_>>()))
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

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.button(from, PointerButton::Primary, true);
        for step in 1..=5 {
            self.events.push(Event::PointerMoved(from + (to - from) * (step as f32 / 5.0)));
            self.wait(1);
        }
        self.button(to, PointerButton::Primary, false);
        self.wait(2);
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

    fn until(&mut self, what: &str, done: impl Fn(&Desk) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !done(&self.desk) {
            assert!(Instant::now() < until, "{what}: {:?}", self.desk.notices);
            self.wait(1);
        }
    }

    fn records(&mut self) {
        self.click("Record");
        self.until("it records", |d| d.recording.as_ref().is_some_and(|r| r.status.lock().unwrap().phase == Phase::On));
    }

    /// Ends the recording and takes its file away.
    fn over(&mut self) {
        let file = self.desk.recording.as_ref().unwrap().file.clone();
        self.desk.finish();
        std::fs::remove_file(&file).unwrap();
        _ = std::fs::remove_dir(file.parent().unwrap());
    }

    /// Where a point of the canvas is in the window.
    fn on_canvas(&self, x: f32, y: f32) -> Pos2 {
        let (_, room) = self.there.values().find(|(n, _)| n == "Canvas").unwrap();
        let (w, h) = (self.desk.project.canvas.0 as f32, self.desk.project.canvas.1 as f32);
        let inner = room.shrink(6.0);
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
    Settings { folder: std::env::temp_dir().join(format!("rustyobs-ui-films-{}", std::process::id())), ..Settings::default() }
}

#[test]
fn a_text_is_added_moved_and_taken_back() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Add a source");
    s.click("Text");
    let id = s.desk.chosen.expect("the new one is chosen");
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
    let id = project.add_input(Source::Color { rgb: [90, 90, 90] }, Room::new(100.0, 100.0, 400.0, 300.0)).unwrap();
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, Some(id));
    s.key(Key::ArrowRight, Modifiers::SHIFT);
    s.key(Key::ArrowUp, Modifiers::NONE);
    let place = s.desk.project.layer(id).unwrap().place;
    assert_eq!((place.x, place.y), (110.0, 99.0));
    s.desk.rename(Named::Input(s.desk.project.inputs[0].id), "Color");
    s.wait(3);
    s.key(Key::Delete, Modifiers::NONE);
    s.key(Key::ArrowRight, Modifiers::NONE);
    s.write(" wall");
    s.key(Key::Enter, Modifiers::NONE);
    assert!(s.desk.project.inputs[0].name.contains("wall") && s.desk.project.layer(id).unwrap().place == place);
    s.press(s.on_canvas(300.0, 200.0));
    s.key(Key::Delete, Modifiers::NONE);
    assert!(s.desk.project.inputs.is_empty());
}

#[test]
fn a_locked_or_hidden_one_is_not_taken_on_the_canvas() {
    let mut project = quiet_project();
    let low = project.add_input(Source::Color { rgb: [90, 90, 90] }, project.whole()).unwrap();
    let high = project.add_input(Source::Color { rgb: [200, 90, 90] }, Room::new(100.0, 100.0, 400.0, 300.0)).unwrap();
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, Some(high));
    s.click("Lock Color 2");
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, Some(low));
    s.click("Hide Color");
    s.press(s.on_canvas(300.0, 200.0));
    assert_eq!(s.desk.chosen, None);
}

#[test]
fn going_live_with_nothing_set_up_leads_to_the_settings() {
    let mut s = Stand::new(quiet_project(), folder());
    s.click("Go live");
    assert!(s.desk.broadcast.is_none() && s.desk.page == Page::Settings && s.desk.notices.len() == 1);
    s.click("Add a platform");
    s.click("Kick");
    let field = s.at("Stream key");
    // The name is a label; its field is to the right of it.
    s.press(field + vec2(200.0, 0.0));
    s.write("sk_not_a_real_key");
    s.press(s.at("Name") + vec2(200.0, 0.0));
    let destination: &Destination = &s.desk.settings.destinations[0];
    assert!(destination.platform == Platform::Kick && destination.on);
    assert_eq!(destination.goal().unwrap().key, "sk_not_a_real_key");
    assert!(!serde_json::to_string(&s.desk.settings).unwrap().contains("not_a_real"));
    // It is forgotten here: nothing brings it back, and passing through the field changes nothing.
    s.press(field + vec2(200.0, 0.0));
    s.key(Key::Z, Modifiers::CTRL);
    s.write("x");
    s.key(Key::Backspace, Modifiers::NONE);
    assert!(s.desk.keys.values().all(String::is_empty));
    // The studio is entered with something in the field: that is kept.
    s.write("sk_another");
    s.click("Back to the studio");
    assert!(s.desk.keys.is_empty() && s.desk.page == Page::Studio);
    assert_eq!(s.desk.settings.destinations[0].goal().unwrap().key, "sk_another");
    s.click("Settings");
    s.click("Forget it");
    assert!(s.desk.settings.destinations[0].sealed.is_empty());
}

#[test]
fn closing_asks_while_something_is_recorded() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [60, 120, 90] }, project.whole());
    let settings = folder();
    let films = settings.folder.clone();
    let mut s = Stand::new(project, settings);
    s.records();
    assert!(!s.desk.close());
    s.wait(2);
    s.click("Keep going");
    assert!(!s.desk.closed() && s.desk.busy());
    assert!(!s.desk.close());
    s.wait(2);
    s.click("Stop and close");
    assert!(s.desk.closed());
    let file = s.desk.recording.as_ref().unwrap().file.clone();
    s.desk.project.add_scene();
    s.desk.finish();
    s.desk.saver = Saver::new(PathBuf::new());
    assert!(std::fs::metadata(&file).unwrap().len() > 1000);
    assert_eq!(Project::parse(&std::fs::read(s.home.join("project.json")).unwrap()).unwrap().scenes.len(), 2);
    std::fs::remove_file(file).unwrap();
    _ = std::fs::remove_dir(films);
}

#[test]
fn a_double_click_does_not_undo_what_the_first_click_did() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = folder();
    settings.add_destination(Platform::Other);
    settings.destinations[0].server = format!("rtmp://{}/live", nobody.local_addr().unwrap());
    settings.destinations[0].sealed = rusty_win::secret::seal("test").unwrap();
    let mut s = Stand::new(quiet_project(), settings);
    s.click("Go live");
    assert!(s.desk.broadcast.is_some(), "{:?}", s.desk.notices);
    s.click("End stream");
    assert!(s.desk.broadcast.is_some());
    s.wait(50);
    s.click("End stream");
    s.click("Go live");
    assert!(s.desk.broadcast.is_none());
    s.records();
    s.wait(50);
    s.click("Stop recording");
    s.until("it has ended", |d| d.recording.is_none());
    s.click("Record");
    assert!(s.desk.recording.is_none(), "{:?}", s.desk.notices);
    let file = s.desk.last_recording.clone().unwrap();
    std::fs::remove_file(file).unwrap();
}

#[test]
fn undo_leaves_the_size_of_the_canvas_alone_while_something_runs() {
    let mut project = quiet_project();
    project.add_input(Source::Color { rgb: [60, 120, 90] }, project.whole());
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
    s.click("Add a scene");
    assert_ne!(s.desk.project.current, three);
    s.key(Key::Z, Modifiers::CTRL);
    assert_eq!((s.desk.project.current, s.desk.project.scenes.len()), (three, 3));
    s.click("Add a source");
    s.click("Text");
    s.press(s.at("What it says") + vec2(20.0, 30.0));
    s.write("more");
    s.click("Undo (Ctrl+Z)");
    let Source::Text(text) = &s.desk.project.inputs[0].source else { panic!() };
    assert_eq!(text.text, Text::default().text, "only what was typed is gone");
    // The mouse is still down on what is taken away.
    let id = s.desk.project.scene().layers[0].id;
    let middle = s.on_canvas(960.0, 540.0);
    s.button(middle, PointerButton::Primary, true);
    s.events.push(Event::PointerMoved(middle + vec2(30.0, 0.0)));
    s.wait(2);
    s.key(Key::Delete, Modifiers::NONE);
    assert!(s.desk.project.layer(id).is_none());
    s.key(Key::Z, Modifiers::CTRL);
    s.button(middle, PointerButton::Primary, false);
    assert!(s.desk.project.layer(id).is_some());
}

#[test]
fn a_key_that_is_held_is_one_step() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90] }, Room::new(100.0, 100.0, 400.0, 300.0)).unwrap();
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
    let one = project.add_input(text("one"), Room::new(0.0, 0.0, 400.0, 100.0)).unwrap();
    let two = project.add_input(text("two"), Room::new(0.0, 500.0, 400.0, 100.0)).unwrap();
    let mut s = Stand::new(project, folder());
    for id in [one, two] {
        s.desk.chosen = Some(id);
        s.wait(3);
        s.press(s.at("What it says") + vec2(20.0, 30.0));
        if id == one {
            s.write("x");
            s.wait(80);
            s.write("y");
        }
    }
    s.key(Key::Z, Modifiers::CTRL);
    let texts: Vec<&str> = s.desk.project.inputs.iter().filter_map(|i| if let Source::Text(t) = &i.source { Some(t.text.as_str()) } else { None }).collect();
    assert!(texts[0].contains('x') && texts[1] == "two", "{texts:?}");
}

#[test]
fn a_crop_outlasts_a_smaller_picture() {
    let file = std::env::temp_dir().join(format!("rustyobs-crop-{}.bmp", std::process::id()));
    std::fs::write(&file, sunset(64, 36)).unwrap();
    let mut project = quiet_project();
    let id = project.add_input(Source::Picture { file: file.clone() }, project.whole()).unwrap();
    project.layer_mut(id).unwrap().crop.left = 500;
    let mut s = Stand::new(project, folder());
    s.desk.chosen = Some(id);
    s.until("the picture is there", |d| !d.view.sizes.is_empty());
    s.wait(5);
    assert_eq!(s.desk.project.layer(id).unwrap().crop.left, 500);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn escape_leaves_only_what_is_in_front() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90] }, project.whole()).unwrap();
    let mut s = Stand::new(project, folder());
    s.press(s.on_canvas(300.0, 200.0));
    s.click("Add a source");
    s.key(Key::Escape, Modifiers::NONE);
    s.wait(10);
    assert!(s.find("Webcam").is_none() && s.desk.chosen == Some(id), "the menu is gone and nothing else");
    s.desk.rename(Named::Input(s.desk.project.inputs[0].id), "Color");
    s.wait(3);
    s.write("less");
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.desk.naming.is_none() && s.desk.project.inputs[0].name == "Color" && s.desk.chosen == Some(id));
    s.key(Key::Escape, Modifiers::NONE);
    assert_eq!(s.desk.chosen, None);
}

#[test]
fn the_keyboard_is_enough() {
    let mut project = quiet_project();
    let id = project.add_input(Source::Color { rgb: [90, 90, 90] }, Room::new(100.0, 100.0, 400.0, 300.0)).unwrap();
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
    s.focus("Move up");
    s.key(Key::Enter, Modifiers::NONE);
    assert_eq!(s.desk.project.scenes[0].name, "Game");
    s.wait(10);
    s.focus("Color");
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
    s.focus("Color");
    s.key(Key::Delete, Modifiers::NONE);
    assert!(s.desk.project.layer(id).is_none());
}

/// A platform that refuses every key.
fn refuses() -> std::net::SocketAddr {
    use rusty_core::amf::{Value, write_all};
    use std::io::{Read, Write};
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
        (new.name, new.server, new.sealed) = (name.into(), format!("rtmp://{server}/live"), rusty_win::secret::seal("test").unwrap());
    }
    let mut s = Stand::new(quiet_project(), settings);
    s.click("Go live");
    s.until("it is told", |d| !d.notices.is_empty());
    assert_eq!(s.desk.notices, ["Strict: no such key"]);
    s.wait(5);
    assert!(s.desk.broadcast.is_some() && s.desk.notices.len() == 1);
    // The question stays while there is something to read, though all has ended.
    assert!(!s.desk.close());
    s.desk.end_stream();
    s.wait(3);
    assert!(!s.desk.closed() && s.desk.closing == Closing::No);
}

/// A scene that shows something without showing anybody's screen.
fn demo() -> Project {
    let mut p = quiet_project();
    let file = std::env::temp_dir().join(format!("rustyobs-demo-{}.bmp", std::process::id()));
    std::fs::write(&file, sunset(960, 540)).unwrap();
    let text = |text: &str, size: f32, bold: bool| Source::Text(Text { text: text.into(), size, bold, rgb: [0xEC, 0xE6, 0xD6], ..Text::default() });
    p.add_input(Source::Picture { file: file.clone() }, p.whole());
    p.add_input(Source::Color { rgb: [0x1F, 0x2E, 0x2C] }, Room::new(0.0, 860.0, 1920.0, 220.0));
    p.add_input(text("Starting soon", 140.0, true), Room::new(90.0, 870.0, 900.0, 186.0));
    p.rename_scene(1, "Starting soon");
    p.add_scene();
    p.rename_scene(p.current, "Game");
    p.add_input(Source::Color { rgb: [0x24, 0x3B, 0x53] }, p.whole());
    p.add_input(Source::Color { rgb: [0x6F, 0xB8, 0xA2] }, Room::new(1330.0, 700.0, 540.0, 320.0));
    p.add_input(text("Round 3", 90.0, true), Room::new(60.0, 40.0, 330.0, 120.0));
    p.add_scene();
    p.rename_scene(p.current, "Back in a minute");
    p.add_input(Source::Color { rgb: [0xC9, 0x56, 0x2B] }, p.whole());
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

/// Draws the window into the folder RUSTYOBS_SHOTS names.
#[test]
#[ignore = "makes pictures to look at"]
fn pictures_of_the_window() {
    let Some(to) = std::env::var_os("RUSTYOBS_SHOTS").map(PathBuf::from) else {
        return println!("no pictures: RUSTYOBS_SHOTS names no folder");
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
    s.click("Add a source");
    s.frame(Some(&to.join("add.ppm")));
    s.wait(20);
    s.frame(Some(&to.join("add.ppm")));
    s.key(Key::Escape, Modifiers::NONE);
    s.desk.notice("Twitch: the stream key is missing.");
    s.click("Settings");
    s.wait(10);
    s.frame(Some(&to.join("settings.ppm")));
    s.click("Back to the studio");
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
    s.desk.record();
    s.wait(150);
    s.press(s.on_canvas(400.0, 960.0));
    for (id, level) in sounds.iter().zip([0.35, 0.09]) {
        s.desk.meters.entry(*id).or_default().show_for_test(level);
    }
    s.frame(Some(&to.join("window.ppm")));
    let file = s.desk.recording.as_ref().unwrap().file.clone();
    s.desk.finish();
    std::fs::remove_file(file).unwrap();
}
