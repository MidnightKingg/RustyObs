//! Draws the scene that is on, or the way to it from the one before, once per frame, and gives the picture
//! to the encoders and the window.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use rusty_core::filter::{Filter, Kind};
use rusty_core::geometry::{Rect, Turned};
use rusty_core::project::{Id, Project, Scene, Size};
use rusty_core::transition::{Program, Shot};
use rusty_win::clock::{SECOND, now};
use rusty_win::compose::{Composer, Fill, Nv12};
use rusty_win::encode::Encoder;
use rusty_win::filter::Slot;
use rusty_win::gpu::{Canvas, Gpu, Picture};
use rusty_win::{Result, say};

use crate::mixer::Mixer;
use crate::reel::Reel;
use crate::sources::{Look, Open, Sources, which};

/// How wide the small pictures of the scenes are.
const THUMB: u32 = 384;
/// How often they are drawn.
const THUMBS: i64 = SECOND / 5;
/// All of a picture.
const WHOLE: Turned = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
/// Pictures per size that may be with the encoders at once.
const PICTURES: usize = 20;

/// Who gets the pictures: an encoder, and how large it wants them.
pub struct Output {
    pub id: u64,
    pub encoder: Encoder,
    pub size: Size,
    /// It gets one of so many: it has fewer a second than the stage draws.
    pub every: i64,
    /// How many are missing: it or the stage was too slow for them.
    pub lost: Arc<AtomicU64>,
}

/// What the window shows of the stage.
#[derive(Default, Clone)]
pub struct View {
    pub program: Option<Picture>,
    /// The scene that is edited, in Studio Mode.
    pub preview: Option<Picture>,
    pub thumbs: HashMap<Id, Picture>,
    /// How large the picture of each input is.
    pub sizes: HashMap<Id, Size>,
    pub inputs: HashMap<Id, Picture>,
    /// Why the stage stands still, if so.
    pub trouble: Option<String>,
}

/// What is to be drawn.
struct Shown {
    /// With everything that is still seen of what is no longer in it.
    project: Project,
    program: Program,
    studio: bool,
}

pub struct Shared {
    shown: Mutex<Arc<Shown>>,
    fps: AtomicU32,
    pub outputs: Mutex<Vec<Output>>,
    /// The encoders at work, for others that want the same.
    pub reels: Mutex<Vec<Weak<Reel>>>,
    view: Mutex<View>,
    /// Somebody looks: the window is not minimized.
    pub watched: AtomicBool,
    /// Frames that were drawn, and those that were due and were not.
    pub frames: AtomicU64,
    pub missed: AtomicU64,
    /// How long one takes to draw, in thousandths of a millisecond.
    pub cost: AtomicU32,
    stop: AtomicBool,
}

impl Shared {
    pub fn fps(&self) -> u32 {
        self.fps.load(Ordering::Relaxed)
    }
}

pub struct Studio {
    pub gpu: Gpu,
    pub shared: Arc<Shared>,
    pub mixer: Mixer,
    pub sources: Sources,
    worker: Option<thread::JoinHandle<()>>,
}

impl Studio {
    /// `drawn` is called after each frame.
    pub fn start(gpu: &Gpu, project: &Project, fps: u32, drawn: impl Fn() + Send + 'static) -> Result<Self> {
        let shared = Arc::new(Shared {
            shown: Mutex::new(Arc::new(Shown { project: project.clone(), program: whole(project), studio: false })),
            fps: fps.into(),
            outputs: Mutex::default(),
            reels: Mutex::default(),
            view: Mutex::default(),
            watched: true.into(),
            frames: 0.into(),
            missed: 0.into(),
            cost: 0.into(),
            stop: false.into(),
        });
        let (mixer, sources) = (Mixer::start(), Sources::start(gpu));
        let stage = Stage { gpu: gpu.clone(), composer: Composer::new(gpu)?, shared: shared.clone(), open: sources.shared(), canvases: HashMap::new(), slots: HashMap::new(), looks: HashMap::new(), pools: HashMap::new() };
        let worker = thread::spawn(move || stage.run(&drawn));
        let this = Self { gpu: gpu.clone(), shared, mixer, sources, worker: Some(worker) };
        this.follow(project, &whole(project), false);
        Ok(this)
    }

    /// Shows `program` from the next frame on, and in Studio Mode also the scene of `project` that is edited.
    pub fn follow(&self, project: &Project, program: &Program, studio: bool) {
        self.mixer.follow(&program.with(project), program);
        self.show(project, program, studio);
    }

    /// Only what is seen of it.
    pub fn show(&self, project: &Project, program: &Program, studio: bool) {
        let project = program.with(project);
        self.sources.follow(Arc::new(project.clone()));
        *self.shared.shown.lock().unwrap() = Arc::new(Shown { project, program: program.clone(), studio });
    }

    /// Not while something is recorded or streamed: that has the old rate.
    pub fn set_fps(&self, fps: u32) {
        self.shared.fps.store(fps, Ordering::Relaxed);
    }

    pub fn view(&self) -> View {
        self.shared.view.lock().unwrap().clone()
    }

    /// Why inputs show or give nothing.
    pub fn troubles(&self) -> HashMap<Id, String> {
        let mut all = self.mixer.troubles();
        let open = self.sources.open();
        all.extend(open.inputs.iter().filter_map(|(id, live)| Some((*id, live.trouble()?))));
        all
    }

    /// Why a filter does nothing, if so.
    pub fn filter_trouble(&self, kind: &Kind) -> Option<String> {
        self.sources.open().files.get(&which(kind)?)?.extra.as_ref().err().cloned()
    }
}

/// The scene that is on in `project`, without a transition.
pub fn whole(project: &Project) -> Program {
    Program::new(Shot::of(project, project.current))
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

/// What something is drawn for. The same scene can be drawn for several at once, as it was and as it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum For {
    Program,
    /// The scene that a transition comes from, and all of the transition.
    Before,
    Between,
    Preview,
    Thumb(Id),
    Input(Id),
}

struct Stage {
    gpu: Gpu,
    composer: Composer,
    shared: Arc<Shared>,
    open: Arc<Mutex<Arc<Open>>>,
    /// Drawn on this time or the last. The second is what a scene is before its filters.
    canvases: HashMap<(For, bool), (i64, Option<Canvas>)>,
    /// What filters keep, by their numbers.
    slots: HashMap<(For, Id), (i64, Slot)>,
    /// Inputs after their filters.
    looks: HashMap<Id, Look>,
    pools: HashMap<Size, Pool>,
}

/// One time the stage is drawn.
struct Moment<'a> {
    time: i64,
    project: &'a Project,
    open: &'a Open,
}

/// Pictures for the encoders, used again when they are done with them, and what they are made from.
#[derive(Default)]
struct Pool {
    pictures: Vec<Arc<Nv12>>,
    scaled: Option<Canvas>,
}

impl Stage {
    fn run(mut self, drawn: &dyn Fn()) {
        let shared = self.shared.clone();
        let (mut fps, mut start, mut frame) = (shared.fps.load(Ordering::Relaxed), now(), 0i64);
        let mut thumbs_due = 0;
        while !shared.stop.load(Ordering::Relaxed) {
            let working = !shared.outputs.lock().unwrap().is_empty();
            if !working && fps != shared.fps.load(Ordering::Relaxed) {
                (fps, start, frame) = (shared.fps.load(Ordering::Relaxed), now(), 0);
            }
            let long = SECOND / i64::from(fps);
            // Nobody sees it: just often enough to be there at once.
            let watched = shared.watched.load(Ordering::Relaxed);
            frame += if working || watched { 1 } else { i64::from(fps / 5).max(1) };
            let time = |frame: i64| start + frame * SECOND / i64::from(fps);
            let wait = time(frame) - now();
            if wait > 0 {
                thread::sleep(Duration::from_nanos(wait as u64 * 100));
            } else if -wait > long {
                // Too late for this one: goes on with the one that is due.
                let missed = -wait / long;
                frame += missed;
                shared.missed.fetch_add(missed as u64, Ordering::Relaxed);
                shared.outputs.lock().unwrap().iter().for_each(|o| _ = o.lost.fetch_add((missed / o.every) as u64, Ordering::Relaxed));
            }
            let at = time(frame);
            let small = watched && at >= thumbs_due;
            if small {
                thumbs_due = at + THUMBS;
            }
            let begun = now();
            let done = self.draw(at, frame, small);
            let (cost, usual) = (((now() - begun) / 10) as u32, shared.cost.load(Ordering::Relaxed));
            shared.cost.store((usual * 31 + cost) / 32, Ordering::Relaxed);
            match done {
                Ok(()) => {
                    shared.frames.fetch_add(1, Ordering::Relaxed);
                    drawn();
                }
                Err(e) => {
                    let why = self.gpu.lost().unwrap_or(e);
                    shared.view.lock().unwrap().trouble = Some(format!("The graphics card has a problem: {}", say(&why)));
                    drawn();
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    fn draw(&mut self, time: i64, frame: i64, small: bool) -> Result<()> {
        let shown = self.shared.shown.lock().unwrap().clone();
        let open = self.open.lock().unwrap().clone();
        let Shown { project, program, studio } = &*shown;
        let now = Moment { time, project, open: &open };
        let passing = program.passing.as_ref().map(|p| (p, p.pace.along(time))).filter(|(_, along)| *along < 1.0);
        let mut seen: Vec<&Scene> = vec![&program.on.scene];
        seen.extend(passing.iter().map(|(p, _)| &p.from.scene));
        seen.extend(studio.then(|| project.scene()));
        self.dress(&now, &seen, small)?;

        let mut picture = self.scene(&now, For::Program, &program.on.scene, project.canvas)?;
        if let Some((passing, along)) = passing {
            let before = self.scene(&now, For::Before, &passing.from.scene, project.canvas)?;
            let between = self.canvas((For::Between, false), time, project.canvas)?;
            self.composer.cross(&passing.way, along, &before.picture, &picture.picture, &between)?;
            picture = between;
        }
        let preview = if *studio { Some(self.scene(&now, For::Preview, project.scene(), project.canvas)?.picture) } else { None };
        let mut thumbs = HashMap::new();
        if small {
            let size = (THUMB, (THUMB * project.canvas.1 / project.canvas.0).max(1));
            for scene in &project.scenes {
                thumbs.insert(scene.id, self.scene(&now, For::Thumb(scene.id), scene, size)?.picture);
            }
        }
        // What was not used for a while is not needed any more.
        self.canvases.retain(|_, (used, _)| time - *used < SECOND);
        self.slots.retain(|_, (used, _)| time - *used < SECOND);
        self.give(&picture, time, frame)?;
        let mut view = self.shared.view.lock().unwrap();
        view.trouble = None;
        (view.program, view.preview) = (Some(picture.picture), preview);
        view.inputs = self.looks.iter().filter_map(|(id, look)| if let Look::Picture(p) | Look::Plain(p) = look { Some((*id, p.clone())) } else { None }).collect();
        view.sizes = self.looks.iter().filter_map(|(id, look)| if let Look::Picture(p) = look { Some((*id, p.size)) } else { None }).collect();
        if small {
            view.thumbs = thumbs;
        }
        Ok(())
    }

    /// Finds out what each input looks like after its filters. Unless `all` are wanted, those that are not in
    /// the scenes that are `seen` stay as they were.
    fn dress(&mut self, now: &Moment, seen: &[&Scene], all: bool) -> Result<()> {
        let mut old = std::mem::take(&mut self.looks);
        for (id, live) in &now.open.inputs {
            let filters = now.project.filters(*id);
            let look = if !filters.iter().any(|f| f.on) {
                live.look()
            } else if let Some(old) = old.remove(id).filter(|_| !all && !seen.iter().flat_map(|s| &s.layers).any(|l| l.visible && l.input == *id)) {
                old
            } else {
                match live.look() {
                    Look::Picture(picture) => Look::Picture(self.filter(now, For::Input(*id), filters, picture)?),
                    Look::Color(rgb) => {
                        let canvas = self.canvas((For::Input(*id), false), now.time, (64, 64))?;
                        self.composer.paint(&canvas, (1, 1), std::iter::once((Fill::Color(rgb), WHOLE, 1.0)))?;
                        Look::Plain(self.filter(now, For::Input(*id), filters, canvas.picture)?)
                    }
                    other => other,
                }
            };
            self.looks.insert(*id, look);
        }
        Ok(())
    }

    fn filter(&mut self, now: &Moment, what: For, filters: &[Filter], mut picture: Picture) -> Result<Picture> {
        for filter in filters.iter().filter(|f| f.on) {
            let file = which(&filter.kind).and_then(|w| now.open.files.get(&w));
            let slot = self.slots.entry((what, filter.id)).or_default();
            slot.0 = now.time;
            picture = self.composer.filter(&picture, &filter.kind, file.and_then(|f| f.extra.as_ref().ok()), now.time, &mut slot.1)?;
        }
        Ok(picture)
    }

    fn scene(&mut self, now: &Moment, what: For, scene: &Scene, size: Size) -> Result<Canvas> {
        let canvas = self.canvas((what, false), now.time, size)?;
        if !scene.filters.iter().any(|f| f.on) {
            self.composer.paint(&canvas, now.project.canvas, layers(scene, &self.looks))?;
            return Ok(canvas);
        }
        // As large as it is, also for a small picture: filters count in pixels.
        let full = self.canvas((what, true), now.time, now.project.canvas)?;
        self.composer.paint(&full, now.project.canvas, layers(scene, &self.looks))?;
        let done = self.filter(now, what, &scene.filters, full.picture)?;
        let rect = now.project.whole().fitting(done.size.0 as f32, done.size.1 as f32);
        self.composer.paint(&canvas, now.project.canvas, std::iter::once((Fill::Picture(&done, WHOLE.rect), Turned { rect, degrees: 0.0 }, 1.0)))?;
        Ok(canvas)
    }

    fn canvas(&mut self, what: (For, bool), time: i64, size: Size) -> Result<Canvas> {
        let (used, slot) = self.canvases.entry(what).or_default();
        *used = time;
        fitted(&self.gpu, slot, size)
    }

    /// Gives the picture to the encoders, each in its size; those of the same size share one.
    fn give(&mut self, program: &Canvas, time: i64, frame: i64) -> Result<()> {
        let outputs = self.shared.outputs.lock().unwrap();
        self.pools.retain(|size, _| outputs.iter().any(|o| o.size == *size));
        let mut made: HashMap<Size, Option<Arc<Nv12>>> = HashMap::new();
        for output in outputs.iter().filter(|o| frame % o.every == 0) {
            let picture = match made.get(&output.size) {
                Some(picture) => picture.clone(),
                None => {
                    let picture = self.pools.entry(output.size).or_default().make(&self.gpu, &self.composer, program, output.size)?;
                    made.insert(output.size, picture.clone());
                    picture
                }
            };
            if !picture.is_some_and(|p| output.encoder.give(p, time)) {
                output.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }
}

impl Pool {
    /// Nothing if all are still with the encoders.
    fn make(&mut self, gpu: &Gpu, composer: &Composer, program: &Canvas, size: Size) -> Result<Option<Arc<Nv12>>> {
        let free = self.pictures.iter().find(|p| Arc::strong_count(p) == 1).cloned();
        let picture = match free {
            Some(picture) => picture,
            None if self.pictures.len() >= PICTURES => return Ok(None),
            None => {
                let new = Arc::new(Nv12::new(gpu, size)?);
                self.pictures.push(new.clone());
                new
            }
        };
        if program.picture.size == size {
            composer.convert(&program.picture, &picture)?;
        } else {
            let scaled = fitted(gpu, &mut self.scaled, size)?;
            composer.scale(&program.picture, &scaled)?;
            composer.convert(&scaled.picture, &picture)?;
        }
        Ok(Some(picture))
    }
}

/// The canvas in `slot`, a new one if there is none of this size.
fn fitted(gpu: &Gpu, slot: &mut Option<Canvas>, size: Size) -> Result<Canvas> {
    if let Some(canvas) = slot.as_ref().filter(|c| c.picture.size == size) {
        return Ok(canvas.clone());
    }
    let canvas = gpu.canvas(size)?;
    *slot = Some(canvas.clone());
    Ok(canvas)
}

fn layers<'a>(scene: &'a Scene, looks: &'a HashMap<Id, Look>) -> impl Iterator<Item = (Fill<'a>, Turned, f32)> {
    scene.layers.iter().filter(|l| l.visible).filter_map(|layer| match looks.get(&layer.input)? {
        Look::Picture(picture) => Some((Fill::Picture(picture, layer.window(picture.size)), layer.drawn(Some(picture.size)), layer.opacity)),
        Look::Plain(picture) => Some((Fill::Picture(picture, WHOLE.rect), layer.drawn(None), layer.opacity)),
        Look::Color(rgb) => Some((Fill::Color(*rgb), layer.drawn(None), layer.opacity)),
        Look::Nothing => None,
    })
}
