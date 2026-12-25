//! Opens what the project shows, keeps it open, and tries again what cannot be had. On a thread of its
//! own: a picture can take long to read and a display long to open, and the stage does not wait.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use rusty_core::filter::Kind as Work;
use rusty_core::project::{Id, Project, Source};
use rusty_win::capture::{Capture, Target};
use rusty_win::filter::Extra;
use rusty_win::gpu::{Gpu, Picture};
use rusty_win::webcam::Webcam;
use rusty_win::{desk, draw, say};

/// How long until something that was not there is looked for again.
const AGAIN: Duration = Duration::from_secs(1);

enum Kind {
    Color([u8; 3]),
    Still(Picture),
    Screen(Mutex<Capture>),
    Camera(Webcam),
    Missing(String),
}

/// An input that is open.
pub struct Live {
    source: Source,
    kind: Kind,
    opened: Instant,
    /// When the file of a picture was last written.
    written: Option<SystemTime>,
}

#[derive(Clone)]
pub enum Look {
    Picture(Picture),
    Color([u8; 3]),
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

impl Live {
    fn open(gpu: &Gpu, source: &Source) -> Self {
        let mut at = None;
        let screen = |target, cursor| Capture::start(gpu, target, cursor).map(|c| Kind::Screen(Mutex::new(c))).unwrap_or_else(|e| Kind::Missing(say(&e)));
        let kind = match source {
            Source::Color { rgb } => Kind::Color(*rgb),
            Source::Text(text) => draw::text(gpu, text).map_or_else(|e| Kind::Missing(say(&e)), Kind::Still),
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
            Source::Webcam { device } => Kind::Camera(Webcam::start(gpu, device.clone())),
            Source::Desktop { .. } | Source::Microphone { .. } | Source::Program { .. } => Kind::Missing(String::new()),
        };
        Self { source: source.clone(), kind, opened: Instant::now(), written: at }
    }

    /// Whether it should be opened anew, although the project says the same as before.
    fn stale(&self) -> bool {
        match (&self.kind, &self.source) {
            (Kind::Screen(capture), _) => capture.lock().unwrap().ended(),
            // A picture that another program writes, such as a score or an album cover.
            (Kind::Still(_), Source::Picture { file }) => written(file).is_some_and(|now| Some(now) != self.written),
            (Kind::Missing(_), source) => !source.is_sound() && self.opened.elapsed() > AGAIN,
            _ => false,
        }
    }

    pub fn look(&self) -> Look {
        let picture = match &self.kind {
            Kind::Color(rgb) => return Look::Color(*rgb),
            Kind::Still(picture) => Some(picture.clone()),
            Kind::Screen(capture) => capture.lock().unwrap().picture(),
            Kind::Camera(webcam) => webcam.picture(),
            Kind::Missing(_) => None,
        };
        picture.map_or(Look::Nothing, Look::Picture)
    }

    /// Why it shows nothing, if so.
    pub fn trouble(&self) -> Option<String> {
        match &self.kind {
            Kind::Missing(why) => Some(why.clone()),
            Kind::Camera(webcam) => webcam.trouble(),
            _ => None,
        }
    }
}

#[derive(Default, Clone)]
pub struct Open {
    pub inputs: HashMap<Id, Arc<Live>>,
    pub files: HashMap<Which, Arc<Loaded>>,
}

/// Keeps the inputs of the project open until it is dropped.
pub struct Sources {
    projects: Sender<Arc<Project>>,
    open: Arc<Mutex<Arc<Open>>>,
}

impl Sources {
    pub fn start(gpu: &Gpu) -> Self {
        let (projects, told) = channel();
        let open: Arc<Mutex<Arc<Open>>> = Arc::default();
        let (gpu, out) = (gpu.clone(), open.clone());
        thread::spawn(move || keep(&gpu, &told, &out));
        Self { projects, open }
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

fn keep(gpu: &Gpu, projects: &Receiver<Arc<Project>>, out: &Mutex<Arc<Open>>) {
    let Ok(mut project) = projects.recv() else { return };
    loop {
        // Only the latest counts.
        while let Ok(newer) = projects.try_recv() {
            project = newer;
        }
        let old = out.lock().unwrap().clone();
        let mut open = Open::default();
        let mut changed = false;
        for input in project.inputs.iter().filter(|i| !i.source.is_sound()) {
            let had = old.inputs.get(&input.id).filter(|live| live.source == input.source);
            let live = had.filter(|live| !live.stale()).cloned().unwrap_or_else(|| {
                let new = Arc::new(Live::open(gpu, &input.source));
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
                Loaded::new(gpu, work, &which.1).map(Arc::new)
            });
            open.files.extend(loaded.map(|loaded| (which, loaded)));
        }
        if changed || (open.inputs.len(), open.files.len()) != (old.inputs.len(), old.files.len()) {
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
    fn a_picture_that_is_being_written_stays_as_it_was() {
        let bmp = |wide: u8| [&b"BM\x3e\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0"[..], &[wide, 0, 0, 0, 1, 0, 0, 0, 1, 0, 32, 0], &[0; 24], &[255; 64][..usize::from(wide) * 4]].concat();
        let file = std::env::temp_dir().join(format!("rustyobs-cover-{}.bmp", std::process::id()));
        std::fs::write(&file, bmp(2)).unwrap();
        let mut project = Project::new((64, 36));
        project.add_input(Source::Picture { file: file.clone() }, project.whole());
        let sources = Sources::start(&Gpu::new().unwrap());
        sources.follow(Arc::new(project));
        let wide = || sources.open().inputs.values().next().and_then(|live| if let Look::Picture(p) = live.look() { Some(p.size.0) } else { None });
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
