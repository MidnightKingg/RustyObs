//! Opens what the project shows, keeps it open, and tries again what cannot be had. On a thread of its
//! own: a picture can take long to read and a display long to open, and the stage does not wait.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use umbercast_core::filter::Kind as Work;
use umbercast_core::project::{Game, Id, Mode, Page, Pick, Project, Source, Text};
use umbercast_core::transition::Way;
use umbercast_win::capture::{Capture, Target};
use umbercast_win::filter::Extra;
use umbercast_win::gpu::{Gpu, Picture};
use umbercast_win::page::{self, At, Pages, Seen, Site};
use umbercast_win::player::{List, Player, Tools};
use umbercast_win::webcam::Webcam;
use umbercast_win::{desk, draw, say, secret};

use crate::mixer::{By, Lines};

/// How long until something that was not there is looked for again.
const AGAIN: Duration = Duration::from_secs(1);

enum Kind {
    Color([u8; 3], f32),
    Still(Picture),
    Screen(Mutex<Capture>),
    Camera(Webcam),
    Played(Player),
    Web(page::Page),
    Missing(String),
}

/// The windows that were in front when the hotkeys of Game Captures were pressed.
type Grabbed = Arc<Mutex<HashMap<Id, isize>>>;

/// An input that is open.
pub struct Live {
    source: Source,
    kind: Kind,
    /// The window of a game.
    game: Option<isize>,
    opened: Instant,
    /// When the file of a picture or a text was last written.
    written: Option<SystemTime>,
}

#[derive(Clone)]
pub enum Look {
    Picture(Picture),
    /// And how much of it is seen.
    Color([u8; 3], f32),
    /// A colour that something was done to. It has no shape of its own either.
    Plain(Picture),
    Nothing,
}

/// A file that a filter needs.
pub struct Loaded {
    pub extra: Result<Extra, String>,
    written: Option<SystemTime>,
    opened: Instant,
}

/// Which file, and what as: the same picture can be a mask and a table.
pub type Which = (&'static str, PathBuf);

/// What `work` needs, if it needs a file and one is chosen.
pub fn which(work: &Work) -> Option<Which> {
    work.file().filter(|f| !f.as_os_str().is_empty()).map(|f| (work.label(), f.clone()))
}

fn written(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

impl Loaded {
    fn new(gpu: &Gpu, work: &Work, file: &Path) -> Option<Self> {
        let written = written(file);
        Some(Self { extra: Extra::read(gpu, work)?.map_err(|e| say(&e)), written, opened: Instant::now() })
    }

    fn stale(&self, file: &Path) -> bool {
        self.opened.elapsed() > AGAIN && (self.extra.is_err() || written(file).is_some_and(|now| Some(now) != self.written))
    }
}

/// The text as it is drawn: what is in its file, if it has one.
pub fn read(text: &Text) -> Text {
    let Some(file) = &text.file else { return text.clone() };
    let mut bytes = Vec::new();
    // What is longer is not shown anyway.
    let read = std::fs::File::open(file).and_then(|f| f.take(Text::LONGEST as u64 * 4).read_to_end(&mut bytes));
    let wide = |two: fn([u8; 2]) -> u16| String::from_utf16_lossy(&bytes[2..].as_chunks().0.iter().map(|b| two(*b)).collect::<Vec<_>>());
    let all = match (&read, bytes.as_slice()) {
        (Err(_), _) => String::new(),
        (_, [0xFF, 0xFE, ..]) => wide(u16::from_le_bytes),
        (_, [0xFE, 0xFF, ..]) => wide(u16::from_be_bytes),
        (_, [0xEF, 0xBB, 0xBF, rest @ ..]) => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    };
    Text { text: all.trim_end_matches(['\r', '\n']).chars().take(Text::LONGEST).collect(), ..text.clone() }
}

/// The page as the engine is told of it, or what it still needs.
fn site(page: &Page) -> Result<Site, String> {
    let at = match &page.file {
        Some(file) if file.as_os_str().is_empty() => return Err("No file is chosen yet.".into()),
        Some(file) => At::File(file.clone()),
        None if page.sealed.is_empty() => return Err("No address is entered yet.".into()),
        None => At::Web(secret::open(&page.sealed).ok_or("The address was saved by another user or on another computer. Enter it again.")?),
    };
    Ok(Site { at, size: page.size, fps: page.fps, css: page.css.clone(), mute: page.mute, close: page.close, refresh: page.refresh })
}

/// The window of a game that is wanted now. What was shown `before` stays while the user looks at something else.
fn aim(game: &Game, grabbed: Option<isize>, before: Option<&Live>) -> Option<isize> {
    let kept = || before?.game.filter(|w| desk::window_is_there(*w));
    match game.pick {
        Pick::Fullscreen => desk::game_in_front().or_else(kept),
        // To go through all windows takes a while.
        Pick::Window if before.is_some_and(|b| b.game.is_none() && b.opened.elapsed() < AGAIN) => None,
        Pick::Window => kept().or_else(|| desk::find_window(&desk::windows(), &game.program, &game.title)),
        Pick::Front => grabbed,
    }
}

impl Live {
    fn open(tools: &Tools, pages: &Pages, lines: &Lines, id: Id, source: &Source, game: Option<isize>) -> Self {
        let (gpu, mut at) = (&tools.gpu, None);
        let screen = |target, cursor| Capture::start(gpu, target, cursor).map(|c| Kind::Screen(Mutex::new(c))).unwrap_or_else(|e| Kind::Missing(say(&e)));
        let kind = match source {
            Source::Color { rgb, seen } => Kind::Color(*rgb, *seen),
            Source::Text(text) => {
                at = text.file.as_deref().and_then(written);
                match &text.file {
                    Some(file) if at.is_none() => Kind::Missing(format!("{} is not there.", file.display())),
                    _ => draw::text(gpu, &read(text)).map_or_else(|e| Kind::Missing(say(&e)), Kind::Still),
                }
            }
            Source::Picture { file } if file.as_os_str().is_empty() => Kind::Missing("No image is chosen yet.".into()),
            Source::Picture { file } => {
                at = written(file);
                draw::picture(gpu, file).map_or_else(|e| Kind::Missing(say(&e)), Kind::Still)
            }
            Source::Display { device, cursor } => match desk::displays().iter().find(|d| d.device == *device) {
                Some(display) => screen(Target::Display(display.handle), *cursor),
                None => Kind::Missing("This display is not connected.".into()),
            },
            Source::Window { program, title, cursor } => match desk::find_window(&desk::windows(), program, title) {
                Some(window) => screen(Target::Window(window), *cursor),
                None => Kind::Missing(format!("{program} is not running.")),
            },
            Source::Game(Game { pick, program, cursor, .. }) => match (game, pick) {
                (Some(window), _) => screen(Target::Window(window), *cursor),
                (None, Pick::Fullscreen) => Kind::Missing("It waits for a game that fills a display.".into()),
                (None, Pick::Window) if program.is_empty() => Kind::Missing("No window is chosen yet.".into()),
                (None, Pick::Window) => Kind::Missing(format!("{program} is not running.")),
                (None, Pick::Front) => Kind::Missing("It waits for its hotkey.".into()),
            },
            Source::Webcam { off: true, .. } => Kind::Missing("The camera is switched off.".into()),
            Source::Webcam { device, mode, .. } => Kind::Camera(Webcam::start(gpu, device.clone(), *mode)),
            Source::Browser(page) => site(page).map_or_else(Kind::Missing, |site| Kind::Web(pages.open(gpu, site))),
            source if source.is_played() => match List::of(source).filter(|list| !list.files.is_empty()) {
                Some(list) => Kind::Played(Player::start(tools, list, lines.line(By::Input(id)))),
                None => Kind::Missing(String::new()),
            },
            // Not opened here: what has layers is drawn from them, and sounds are for the mixer.
            _ => Kind::Missing(String::new()),
        };
        Self { source: source.clone(), kind, game, opened: Instant::now(), written: at }
    }

    /// Whether it should be opened anew, although the project says the same as before.
    fn stale(&self) -> bool {
        match (&self.kind, &self.source) {
            (Kind::Screen(capture), _) => capture.lock().unwrap().ended(),
            // A picture that another program writes, such as a score or an album cover.
            (Kind::Still(_), Source::Picture { file } | Source::Text(Text { file: Some(file), .. })) => written(file).is_some_and(|now| Some(now) != self.written),
            (Kind::Missing(_), source) => !source.is_sound() && self.opened.elapsed() > AGAIN,
            _ => false,
        }
    }

    /// Whether it is this game, whether or not with the cursor.
    fn is_of(&self, game: &Game) -> bool {
        matches!(&self.source, Source::Game(mine) if (mine.pick, &mine.program, &mine.title) == (game.pick, &game.program, &game.title))
    }

    /// What it looks like at this time.
    pub fn look(&self, time: i64) -> Look {
        let picture = match &self.kind {
            Kind::Color(rgb, seen) => return Look::Color(*rgb, *seen),
            Kind::Still(picture) => Some(picture.clone()),
            Kind::Screen(capture) => capture.lock().unwrap().picture(),
            Kind::Camera(webcam) => webcam.picture(),
            Kind::Played(player) => player.picture(time),
            Kind::Web(page) => page.picture(),
            Kind::Missing(_) => None,
        };
        picture.map_or(Look::Nothing, Look::Picture)
    }

    /// Why it shows nothing, if so.
    pub fn trouble(&self) -> Option<String> {
        match &self.kind {
            Kind::Missing(why) => Some(why.clone()),
            Kind::Camera(webcam) => webcam.trouble(),
            Kind::Played(player) => player.trouble(),
            Kind::Web(page) => page.trouble(),
            Kind::Screen(capture) => capture.lock().unwrap().trouble(),
            _ => None,
        }
    }

    pub fn player(&self) -> Option<&Player> {
        if let Kind::Played(player) = &self.kind { Some(player) } else { None }
    }

    /// What its camera can give, as far as it is known yet.
    pub fn modes(&self) -> Vec<Mode> {
        if let Kind::Camera(webcam) = &self.kind { webcam.modes() } else { Vec::new() }
    }

    pub fn screen(&self) -> Option<&Mutex<Capture>> {
        if let Kind::Screen(capture) = &self.kind { Some(capture) } else { None }
    }

    pub fn page(&self) -> Option<&page::Page> {
        if let Kind::Web(page) = &self.kind { Some(page) } else { None }
    }

    /// `looked`: there is anybody to see what is shown.
    pub fn seen(&self, shown: bool, on_air: bool, looked: bool) {
        match &self.kind {
            Kind::Played(player) => player.seen(shown, on_air),
            Kind::Web(page) => page.seen(Seen { shown, on_air, looked }),
            _ => {}
        }
    }
}

#[derive(Default, Clone)]
pub struct Open {
    pub inputs: HashMap<Id, Arc<Live>>,
    pub files: HashMap<Which, Arc<Loaded>>,
    /// The films of stingers. They wait at their beginnings.
    pub films: HashMap<PathBuf, Arc<Player>>,
}

/// Keeps the inputs of the project open until it is dropped.
pub struct Sources {
    projects: Sender<Arc<Project>>,
    open: Arc<Mutex<Arc<Open>>>,
    grabbed: Grabbed,
}

impl Sources {
    pub fn start(tools: &Tools, pages: Pages, lines: Lines) -> Self {
        let (projects, told) = channel();
        let open: Arc<Mutex<Arc<Open>>> = Arc::default();
        let grabbed = Grabbed::default();
        let (tools, out, games) = (tools.clone(), open.clone(), grabbed.clone());
        thread::spawn(move || keep(&tools, &pages, &lines, &told, &out, &games));
        Self { projects, open, grabbed }
    }

    /// The window in front is the game of `input` from now on.
    pub fn grab(&self, input: Id) {
        if let Some(window) = desk::front_window() {
            self.grabbed.lock().unwrap().insert(input, window);
        }
    }

    pub fn let_go(&self, input: Id) {
        self.grabbed.lock().unwrap().remove(&input);
    }

    pub fn has_grabbed(&self, input: Id) -> bool {
        self.grabbed.lock().unwrap().get(&input).is_some_and(|w| desk::window_is_there(*w))
    }

    pub fn follow(&self, project: Arc<Project>) {
        _ = self.projects.send(project);
    }

    pub fn open(&self) -> Arc<Open> {
        self.open.lock().unwrap().clone()
    }

    pub fn shared(&self) -> Arc<Mutex<Arc<Open>>> {
        self.open.clone()
    }
}

fn keep(tools: &Tools, pages: &Pages, lines: &Lines, projects: &Receiver<Arc<Project>>, out: &Mutex<Arc<Open>>, grabbed: &Mutex<HashMap<Id, isize>>) {
    let Ok(mut project) = projects.recv() else { return };
    loop {
        // Only the latest counts.
        while let Ok(newer) = projects.try_recv() {
            project = newer;
        }
        // Some day Windows gives the number of a window that is gone to another one.
        grabbed.lock().unwrap().retain(|_, w| desk::window_is_there(*w));
        let old = out.lock().unwrap().clone();
        let mut open = Open::default();
        let mut changed = false;
        for input in project.inputs.iter().filter(|i| !i.source.is_sound() && !i.source.has_layers()) {
            let had = old.inputs.get(&input.id).filter(|live| live.source == input.source);
            let game = match &input.source {
                Source::Game(game) => {
                    let grabbed = grabbed.lock().unwrap().get(&input.id).copied();
                    aim(game, grabbed, old.inputs.get(&input.id).filter(|live| live.is_of(game)).map(|live| &**live))
                }
                _ => None,
            };
            let live = had.filter(|live| live.game == game && !live.stale()).cloned().unwrap_or_else(|| {
                // It is another one with the same line from now on.
                old.inputs.get(&input.id).and_then(|live| live.player()).into_iter().for_each(Player::hush);
                let new = Arc::new(Live::open(tools, pages, lines, input.id, &input.source, game));
                match had {
                    // Another program writes the picture just now. The old one is shown until it is done.
                    Some(had) if matches!((&had.kind, &new.kind), (Kind::Still(_), Kind::Missing(_))) => had.clone(),
                    _ => {
                        changed = true;
                        new
                    }
                }
            });
            open.inputs.insert(input.id, live);
        }
        for work in project.inputs.iter().flat_map(|i| &i.filters).chain(project.scenes.iter().flat_map(|s| &s.filters)).map(|f| &f.kind) {
            let Some(which) = which(work).filter(|w| !open.files.contains_key(w)) else { continue };
            let had = old.files.get(&which).filter(|had| !had.stale(&which.1)).cloned();
            let loaded = had.or_else(|| {
                changed = true;
                Loaded::new(&tools.gpu, work, &which.1).map(Arc::new)
            });
            open.files.extend(loaded.map(|loaded| (which, loaded)));
        }
        for way in project.transitions.iter().map(|t| &t.way) {
            let Way::Stinger { file, .. } = way else { continue };
            if file.as_os_str().is_empty() || open.films.contains_key(file) {
                continue;
            }
            let film = old.films.get(file).cloned().unwrap_or_else(|| {
                changed = true;
                let list = List { files: vec![file.clone()], looped: false, shuffled: false, restart: true, vanish: true, speed: 100, slides: None };
                Arc::new(Player::start(tools, list, lines.line(By::Film(file.clone()))))
            });
            open.films.insert(file.clone(), film);
        }
        if changed || (open.inputs.len(), open.files.len(), open.films.len()) != (old.inputs.len(), old.files.len(), old.films.len()) {
            *out.lock().unwrap() = Arc::new(open);
        }
        match projects.recv_timeout(Duration::from_millis(250)) {
            Ok(newer) => project = newer,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                *out.lock().unwrap() = Arc::default();
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_what_is_in_its_file() {
        let file = std::env::temp_dir().join(format!("umbercast-score-{}.txt", std::process::id()));
        let of = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            read(&Text { file: Some(file.clone()), ..Text::default() }).text
        };
        assert_eq!((of(b"12 : 3\r\n"), of("\u{FEFF}Größe".as_bytes()), of(b"\xFF\xFEa\0\n\0b\0")), ("12 : 3".into(), "Größe".into(), "a\nb".into()));
        assert_eq!((of(b"\xFF\xFE"), of(b"")), (String::new(), String::new()));
        assert_eq!(of(&[b'x'; 200_000]).len(), Text::LONGEST);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(read(&Text { file: Some(file), ..Text::default() }).text, "");
    }

    #[test]
    fn a_picture_that_is_being_written_stays_as_it_was() {
        let bmp = |wide: u8| [&b"BM\x3e\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0"[..], &[wide, 0, 0, 0, 1, 0, 0, 0, 1, 0, 32, 0], &[0; 24], &[255; 64][..usize::from(wide) * 4]].concat();
        let file = std::env::temp_dir().join(format!("umbercast-cover-{}.bmp", std::process::id()));
        std::fs::write(&file, bmp(2)).unwrap();
        let mut project = Project::new((64, 36));
        project.add_input(Source::Picture { file: file.clone() }, project.whole());
        let sources = Sources::start(&Tools::new(&Gpu::new().unwrap()).unwrap(), Pages::start(PathBuf::new()), Lines::default());
        sources.follow(Arc::new(project));
        let wide = || sources.open().inputs.values().next().and_then(|live| if let Look::Picture(p) = live.look(0) { Some(p.size.0) } else { None });
        let becomes = |what: u32| {
            let until = Instant::now() + Duration::from_secs(3);
            while wide() != Some(what) {
                assert!(Instant::now() < until, "it is {:?} and not {what}", wide());
                thread::sleep(Duration::from_millis(5));
            }
        };
        becomes(2);
        std::fs::write(&file, b"BM").unwrap();
        for _ in 0..60 {
            thread::sleep(Duration::from_millis(10));
            assert_eq!(wide(), Some(2));
        }
        std::fs::write(&file, bmp(3)).unwrap();
        becomes(3);
        std::fs::remove_file(file).unwrap();
    }
}
