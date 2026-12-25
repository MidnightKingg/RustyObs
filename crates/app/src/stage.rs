//! Draws the scene that is on, once per frame, and gives the picture to the encoders and the window.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use rusty_core::geometry::Turned;
use rusty_core::project::{Id, Project, Scene, Size};
use rusty_win::clock::{SECOND, now};
use rusty_win::compose::{Composer, Fill, Nv12};
use rusty_win::gpu::{Canvas, Gpu, Picture};
use rusty_win::encode::Encoder;
use rusty_win::{Result, say};

use crate::mixer::Mixer;
use crate::reel::Reel;
use crate::sources::{Look, Open, Sources};

/// How wide the small pictures of the scenes are.
const THUMB: u32 = 384;
/// How often they are drawn.
const THUMBS: i64 = SECOND / 5;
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
    pub thumbs: HashMap<Id, Picture>,
    /// How large the picture of each input is.
    pub sizes: HashMap<Id, Size>,
    pub inputs: HashMap<Id, Picture>,
    /// Why the stage stands still, if so.
    pub trouble: Option<String>,
}

pub struct Shared {
    project: Mutex<Arc<Project>>,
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
            project: Mutex::new(Arc::new(project.clone())),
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
        let stage = Stage { gpu: gpu.clone(), composer: Composer::new(gpu)?, shared: shared.clone(), open: sources.shared(), program: None, thumbs: HashMap::new(), pools: HashMap::new() };
        let worker = thread::spawn(move || stage.run(&drawn));
        let this = Self { gpu: gpu.clone(), shared, mixer, sources, worker: Some(worker) };
        this.follow(project);
        Ok(this)
    }

    /// Shows `project` from the next frame on.
    pub fn follow(&self, project: &Project) {
        self.mixer.follow(project);
        self.show(project);
    }

    /// Only what is seen of it.
    pub fn show(&self, project: &Project) {
        let project = Arc::new(project.clone());
        self.sources.follow(project.clone());
        *self.shared.project.lock().unwrap() = project;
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
        all.extend(self.sources.open().iter().filter_map(|(id, live)| Some((*id, live.trouble()?))));
        all
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

struct Stage {
    gpu: Gpu,
    composer: Composer,
    shared: Arc<Shared>,
    open: Arc<Mutex<Open>>,
    program: Option<Canvas>,
    thumbs: HashMap<Id, Canvas>,
    pools: HashMap<Size, Pool>,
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
        let project = self.shared.project.lock().unwrap().clone();
        let open = self.open.lock().unwrap().clone();
        let looks: HashMap<Id, Look> = open.iter().map(|(id, live)| (*id, live.look())).collect();
        let program = fitted(&self.gpu, &mut self.program, project.canvas)?;
        self.composer.paint(&program, project.canvas, layers(project.scene(), &looks))?;
        if small {
            self.thumbs.retain(|id, _| project.scenes.iter().any(|s| s.id == *id));
            let size = (THUMB, (THUMB * project.canvas.1 / project.canvas.0).max(1));
            for scene in &project.scenes {
                let mut canvas = self.thumbs.remove(&scene.id);
                let small = fitted(&self.gpu, &mut canvas, size)?;
                self.composer.paint(&small, project.canvas, layers(scene, &looks))?;
                self.thumbs.insert(scene.id, small);
            }
        }
        self.give(&program, time, frame)?;
        let mut view = self.shared.view.lock().unwrap();
        view.trouble = None;
        view.program = Some(program.picture);
        view.inputs = looks.into_iter().filter_map(|(id, look)| if let Look::Picture(p) = look { Some((id, p)) } else { None }).collect();
        view.sizes = view.inputs.iter().map(|(id, p)| (*id, p.size)).collect();
        if small {
            view.thumbs = self.thumbs.iter().map(|(id, canvas)| (*id, canvas.picture.clone())).collect();
        }
        Ok(())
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
        Look::Color(rgb) => Some((Fill::Color(*rgb), layer.drawn(None), layer.opacity)),
        Look::Nothing => None,
    })
}
