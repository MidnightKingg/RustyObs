//! Draws the scene that is on, or the way to it from the one before, once per frame, and gives the picture
//! to the encoders and the window.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use umbercast_core::filter::{Filter, Kind};
use umbercast_core::geometry::{Point, Rect, Turned};
use umbercast_core::group::{Inner, Lens, Within};
use umbercast_core::project::{Id, Layer, Project, Scene, Size, Source};
use umbercast_core::transition::{Program, Shot, Way};
use umbercast_win::camera::{self, Camera};
use umbercast_win::clock::{SECOND, now, rest};
use umbercast_win::compose::{Composer, Fill, Nv12};
use umbercast_win::encode::Encoder;
use umbercast_win::filter::Slot;
use umbercast_win::page::Pages;
use umbercast_win::gpu::{Canvas, Gpu, Picture};
use umbercast_win::player::{Order, Tools};
use umbercast_win::{Result, say};
use serde::{Deserialize, Serialize};

use crate::mixer::Mixer;
use crate::reel::Reel;
use crate::sources::{Look, Open, Sources, which};

/// How wide the small pictures of the scenes are.
const THUMB: u32 = 384;
/// The same where they are seen in a projector.
const LARGE_THUMB: u32 = 640;
/// How often they are drawn.
const THUMBS: i64 = SECOND / 5;
/// All of a picture.
const WHOLE: Turned = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
/// Pictures per size that may be with the encoders at once, beside those that wait for them.
const PICTURES: usize = 14;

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

/// What a projector or the virtual camera shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shows {
    #[default]
    Program,
    Preview,
    Scene(Id),
    Source(Id),
    /// The program, the preview and all scenes. Only for a projector.
    Multiview,
}

impl Shows {
    /// Whether it is there.
    pub fn is_in(self, project: &Project) -> bool {
        match self {
            Self::Scene(id) => project.scenes.iter().any(|s| s.id == id),
            Self::Source(id) => project.input(id).is_some_and(|i| !i.source.is_sound()),
            _ => true,
        }
    }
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
    /// The scenes and sources that somebody wants, as large as they are.
    pub full: HashMap<Shows, Picture>,
    /// Why the stage stands still, if so.
    pub trouble: Option<String>,
}

impl View {
    pub fn of(&self, shows: Shows) -> Option<&Picture> {
        match shows {
            // Outside of the Studio Mode both are the same.
            Shows::Preview => self.preview.as_ref().or(self.program.as_ref()),
            Shows::Program | Shows::Multiview => self.program.as_ref(),
            Shows::Scene(_) | Shows::Source(_) => self.full.get(&shows),
        }
    }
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
    /// What projectors and the virtual camera show.
    pub wanted: Mutex<Vec<Shows>>,
    /// The virtual camera, while it is on, and what it shows.
    pub camera: Mutex<Option<(Shows, Camera)>>,
    view: Mutex<View>,
    /// Others get a black picture and silence.
    pub hidden: AtomicBool,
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
    pub pages: Pages,
    worker: Option<thread::JoinHandle<()>>,
}

impl Studio {
    /// Web pages keep what they save in `folder`. `drawn` is called after each frame.
    pub fn start(gpu: &Gpu, project: &Project, fps: u32, folder: PathBuf, drawn: impl Fn() + Send + 'static) -> Result<Self> {
        let shared = Arc::new(Shared {
            shown: Mutex::new(Arc::new(Shown { project: project.clone(), program: whole(project), studio: false })),
            fps: fps.into(),
            outputs: Mutex::default(),
            reels: Mutex::default(),
            wanted: Mutex::default(),
            camera: Mutex::default(),
            view: Mutex::default(),
            hidden: false.into(),
            watched: true.into(),
            frames: 0.into(),
            missed: 0.into(),
            cost: 0.into(),
            stop: false.into(),
        });
        let (tools, mixer, pages) = (Tools::new(gpu)?, Mixer::start(), Pages::start(folder));
        let sources = Sources::start(&tools, pages.clone(), mixer.lines());
        let stage = Stage { gpu: gpu.clone(), composer: tools.composer, shared: shared.clone(), open: sources.shared(), canvases: HashMap::new(), slots: HashMap::new(), looks: HashMap::new(), inner: HashMap::new(), pools: HashMap::new(), camera: Default::default(), film: None };
        let worker = thread::spawn(move || stage.run(&drawn));
        let this = Self { gpu: gpu.clone(), shared, mixer, sources, pages, worker: Some(worker) };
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

    /// Streams, recordings and the virtual camera get a black picture and silence, until it is taken back. The window
    /// shows what there is.
    pub fn hide(&self, hide: bool) {
        self.shared.hidden.store(hide, Ordering::Relaxed);
        self.mixer.hide(hide);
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
    /// By itself, as large as it is.
    Full(Id),
    /// Black, in place of what is hidden.
    Cover,
}

/// Something in it that has layers of its own; 0 for all of it.
type What = (For, Id);

/// A layer, ready to be painted.
struct Laid {
    look: Look,
    part: Rect,
    corners: [Point; 4],
    seen: f32,
}

struct Stage {
    gpu: Gpu,
    composer: Arc<Composer>,
    shared: Arc<Shared>,
    open: Arc<Mutex<Arc<Open>>>,
    /// Drawn on this time or the last, for the scene itself or an input in it. The last is what a scene is
    /// before its filters.
    canvases: HashMap<(What, bool), (i64, Option<Canvas>)>,
    /// What filters keep, by their numbers.
    slots: HashMap<(What, Id), (i64, Slot)>,
    /// Inputs after their filters.
    looks: HashMap<Id, Look>,
    /// Those that have layers of their own, and when they were drawn.
    inner: HashMap<What, (i64, Picture)>,
    pools: HashMap<Size, Pool>,
    /// Those for the virtual camera.
    camera: (Size, Pool),
    /// The film that is played over a transition, and when that began.
    film: Option<(PathBuf, i64)>,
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

/// Whether a filter is on that changes a picture: what is played can have some for its sound too.
fn for_pictures(filter: &Filter) -> bool {
    filter.on && !filter.kind.is_sound()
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
            frame += if working || watched || shared.camera.lock().unwrap().is_some() { 1 } else { i64::from(fps / 5).max(1) };
            let time = |frame: i64| start + frame * SECOND / i64::from(fps);
            let wait = time(frame) - now();
            if wait > 0 {
                rest(Duration::from_nanos(wait as u64 * 100));
            }
            // A busy computer can wake it after that. What is a little late is made up for, and nobody sees it. But what is
            // seen now must not get a time that is long gone, or the picture comes before its sound.
            let late = now() - time(frame);
            if late > long.max(SECOND / 30) {
                // Too late for this one: goes on with the one that is due.
                let missed = late / long;
                frame += missed;
                shared.missed.fetch_add(missed as u64, Ordering::Relaxed);
                shared.outputs.lock().unwrap().iter().for_each(|o| _ = o.lost.fetch_add((missed / o.every) as u64, Ordering::Relaxed));
            }
            let at = time(frame);
            let multiview = shared.wanted.lock().unwrap().contains(&Shows::Multiview);
            let small = watched && (multiview || at >= thumbs_due);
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
        let mut seen: Vec<(&Scene, Within)> = vec![(&program.on.scene, program.on.within())];
        seen.extend(passing.iter().map(|(p, _)| (&p.from.scene, p.from.within())));
        seen.extend(studio.then(|| (project.scene(), project.within())));
        let wanted = self.shared.wanted.lock().unwrap().clone();
        let multiview = wanted.contains(&Shows::Multiview);
        seen.extend(project.scenes.iter().filter(|s| multiview || wanted.contains(&Shows::Scene(s.id))).map(|s| (s, project.within())));
        let alone: Vec<Id> = wanted.iter().filter_map(|w| if let Shows::Source(id) = w { Some(*id) } else { None }).collect();
        let within = project.within();
        let is_seen = |id: Id| seen.iter().any(|(s, within)| within.shows(&s.layers, id)) || alone.iter().any(|one| *one == id || within.inner(*one).is_some_and(|inner| within.shows(inner.layers(), id)));
        let looked = self.shared.watched.load(Ordering::Relaxed) || !self.shared.outputs.lock().unwrap().is_empty() || self.shared.camera.lock().unwrap().is_some();
        for (id, live) in &open.inputs {
            let on = |(scene, within): &(&Scene, Within)| within.shows(&scene.layers, *id);
            live.seen(is_seen(*id), seen.iter().take(1 + usize::from(passing.is_some())).any(on), looked);
        }
        let trouble = self.dress(&now, &|id| small || is_seen(id))?;
        self.roll(&open, passing.and_then(|(p, _)| if let Way::Stinger { file, .. } = &p.way { Some((file.clone(), p.pace.begun)) } else { None }));

        // The window may still show the canvas of the program. When a transition begins, it becomes the one for
        // the transition: otherwise the window would show the new scene for a moment.
        let [on, between] = [For::Program, For::Between].map(|what| ((what, 0), false));
        if passing.is_none() {
            self.canvases.remove(&between);
        } else if !self.canvases.contains_key(&between)
            && let Some(canvas) = self.canvases.remove(&on)
        {
            self.canvases.insert(between, canvas);
        }
        let mut picture = self.scene(&now, For::Program, seen[0], project.canvas)?;
        if let Some((passing, along)) = passing {
            let before = self.scene(&now, For::Before, seen[1], project.canvas)?;
            let between = self.canvas(between, time, project.canvas, true)?;
            if let Way::Stinger { file, point, .. } = &passing.way {
                let below = if time - passing.pace.begun < i64::from(*point) * (SECOND / 1000) { before } else { picture };
                let film = open.films.get(file).and_then(|film| film.picture(time));
                let all = std::iter::once(&below.picture).chain(&film).map(|p| (Fill::Picture(p, WHOLE.rect), WHOLE, 1.0));
                self.composer.paint(&between, (1, 1), all)?;
            } else {
                self.composer.cross(&passing.way, along, &before.picture, &picture.picture, &between)?;
            }
            picture = between;
        }
        let preview = if *studio { Some(self.scene(&now, For::Preview, (project.scene(), project.within()), project.canvas)?.picture) } else { None };
        let mut thumbs = HashMap::new();
        if small {
            let wide = if multiview { LARGE_THUMB } else { THUMB };
            let size = (wide, (wide * project.canvas.1 / project.canvas.0).max(1));
            for scene in &project.scenes {
                thumbs.insert(scene.id, self.scene(&now, For::Thumb(scene.id), (scene, project.within()), size)?.picture);
            }
            // shortcut: the pictures of groups and nested scenes in dialogs move five times a second, draw them
            // each time when that is too few
            self.looks.retain(|id, _| open.inputs.contains_key(id));
            for input in project.inputs.iter().filter(|i| i.source.has_layers()) {
                let picture = self.inside(&now, (For::Input(input.id), input.id), project.within(), 0)?;
                self.looks.extend(picture.map(|p| (input.id, Look::Picture(p))));
            }
        }
        let mut full = HashMap::new();
        for shows in wanted.iter().filter(|w| w.is_in(project)) {
            let picture = match *shows {
                Shows::Scene(id) => project.scenes.iter().find(|s| s.id == id).map(|scene| self.scene(&now, For::Full(id), (scene, within), project.canvas)).transpose()?.map(|c| c.picture),
                Shows::Source(id) if within.inner(id).is_some() => self.inside(&now, (For::Input(id), id), within, 0)?,
                Shows::Source(id) => match self.looks.get(&id) {
                    Some(Look::Picture(picture) | Look::Plain(picture)) => Some(picture.clone()),
                    Some(Look::Color(rgb, seen)) => {
                        let (rgb, seen) = (*rgb, *seen);
                        let canvas = self.canvas(((For::Full(id), 0), false), time, project.canvas, false)?;
                        self.composer.paint(&canvas, (1, 1), std::iter::once((Fill::Color(rgb), WHOLE, seen)))?;
                        Some(canvas.picture)
                    }
                    _ => None,
                },
                _ => None,
            };
            full.extend(picture.map(|p| (*shows, p)));
        }
        // What was not used for a while is not needed any more.
        self.canvases.retain(|_, (used, _)| time - *used < SECOND);
        self.slots.retain(|_, (used, _)| time - *used < SECOND);
        self.inner.retain(|_, (made, _)| *made == time);
        let hidden = self.shared.hidden.load(Ordering::Relaxed);
        let given = if hidden { self.cover(0, time, picture.picture.size)? } else { picture.clone() };
        self.give(&given, time, frame)?;
        let mut view = self.shared.view.lock().unwrap();
        view.trouble = trouble;
        (view.program, view.preview, view.full) = (Some(picture.picture), preview, full);
        view.inputs = self.looks.iter().filter_map(|(id, look)| if let Look::Picture(p) | Look::Plain(p) = look { Some((*id, p.clone())) } else { None }).collect();
        view.sizes = self.looks.iter().filter_map(|(id, look)| if let Look::Picture(p) = look { Some((*id, p.size)) } else { None }).collect();
        if small {
            view.thumbs = thumbs;
        }
        let shared = self.shared.clone();
        let (on, fps) = (shared.camera.lock().unwrap(), shared.fps());
        // Other programs take no more than 60 a second.
        let Some((shows, on)) = on.as_ref().filter(|_| frame % i64::from(fps.div_ceil(60)) == 0) else { return Ok(()) };
        let Some(mut from) = view.of(*shows).cloned() else { return Ok(()) };
        drop(view);
        if hidden {
            from = self.cover(1, time, from.size)?.picture;
        }
        let size = camera::fitted(from.size);
        if self.camera.0 != size {
            self.camera = (size, Pool::default());
        }
        if let Some(picture) = self.camera.1.make(&self.gpu, &self.composer, &from, size, PICTURES)? {
            on.give(picture, size, fps.min(60));
        }
        Ok(())
    }

    /// Plays this film from its beginning. One that was played before waits there again.
    fn roll(&mut self, open: &Open, film: Option<(PathBuf, i64)>) {
        if film == self.film {
            return;
        }
        let order = |film: &Option<(PathBuf, i64)>, order| film.iter().filter_map(|(file, _)| open.films.get(file)).for_each(|p| p.order(order));
        if self.film.as_ref().map(|f| &f.0) != film.as_ref().map(|f| &f.0) {
            order(&self.film, Order::Rewind);
        }
        order(&film, Order::Restart);
        self.film = film;
    }

    /// Finds out what each input looks like after its filters. Those that are not `wanted` stay as they were. One
    /// that cannot be drawn is left out, and it says why.
    fn dress(&mut self, now: &Moment, wanted: &dyn Fn(Id) -> bool) -> Result<Option<String>> {
        let (mut old, mut trouble) = (std::mem::take(&mut self.looks), None);
        for (id, live) in &now.open.inputs {
            let filters = now.project.filters(*id);
            let look = if !filters.iter().any(for_pictures) {
                live.look(now.time)
            } else if let Some(old) = old.remove(id).filter(|_| !wanted(*id)) {
                old
            } else {
                match self.dressed(now, *id, filters, live.look(now.time)) {
                    Ok(look) => look,
                    Err(e) if self.gpu.lost().is_none() => {
                        trouble = now.project.input(*id).map(|i| format!("{} cannot be drawn with its filters: {}", i.name, say(&e)));
                        Look::Nothing
                    }
                    Err(e) => return Err(e),
                }
            };
            self.looks.insert(*id, look);
        }
        // They are not open: they stay until they are drawn anew.
        self.looks.extend(old.into_iter().filter(|(id, _)| now.project.input(*id).is_some_and(|i| i.source.has_layers())));
        Ok(trouble)
    }

    fn dressed(&mut self, now: &Moment, id: Id, filters: &[Filter], look: Look) -> Result<Look> {
        Ok(match look {
            Look::Picture(picture) => Look::Picture(self.filter(now, (For::Input(id), 0), filters, picture)?),
            Look::Color(rgb, seen) => {
                let canvas = self.canvas(((For::Input(id), 0), false), now.time, (64, 64), false)?;
                self.composer.paint(&canvas, (1, 1), std::iter::once((Fill::Color(rgb), WHOLE, seen)))?;
                Look::Plain(self.filter(now, (For::Input(id), 0), filters, canvas.picture)?)
            }
            other => other,
        })
    }

    /// What these layers show, each where it is on the canvas, or through `lens`.
    fn lay(&mut self, now: &Moment, what: For, layers: &[Layer], within: Within, lens: Option<&Lens>, deep: usize) -> Result<Vec<Laid>> {
        let mut out = Vec::new();
        for layer in layers.iter().filter(|l| l.visible) {
            let input = within.inputs.iter().find(|i| i.id == layer.input).map(|i| &i.source);
            let look = match (within.inner(layer.input), self.looks.get(&layer.input)) {
                // As if its layers were in the scene. They are not cut off where the group ends, until its
                // size is made to fit.
                (Some(Inner::Group(group)), _) if lens.is_none() && layer.opacity == 1.0 && layer.crop == Default::default() && !now.project.filters(layer.input).iter().any(for_pictures) => {
                    out.extend(self.lay(now, what, &group.layers, within, Some(&Lens::of(group, layer)), deep)?);
                    continue;
                }
                (Some(_), _) => match self.inside(now, (what, layer.input), within, deep)? {
                    Some(picture) => Look::Picture(picture),
                    None => continue,
                },
                (None, Some(look)) => look.clone(),
                (None, None) => continue,
            };
            let (part, drawn, seen) = match &look {
                Look::Picture(picture) => {
                    // What is in the file of a text can be longer than when it got its place.
                    let grown = match input {
                        Some(Source::Text(text)) => text.sized.map(|before| layer.grown(before, picture.size, (text.across, text.down))),
                        _ => None,
                    };
                    let layer = grown.as_ref().unwrap_or(layer);
                    (layer.window(picture.size), layer.drawn(Some(picture.size)), layer.opacity)
                }
                Look::Plain(_) => (WHOLE.rect, layer.drawn(None), layer.opacity),
                Look::Color(_, seen) => (WHOLE.rect, layer.drawn(None), layer.opacity * seen),
                Look::Nothing => continue,
            };
            let corners = drawn.corners().map(|c| lens.map_or(c, |lens| lens.out(c)));
            out.push(Laid { look, part, corners, seen });
        }
        Ok(out)
    }

    /// The picture of an input that has layers of its own, after its filters.
    fn inside(&mut self, now: &Moment, what: What, within: Within, deep: usize) -> Result<Option<Picture>> {
        if let Some((_, picture)) = self.inner.get(&what).filter(|(made, _)| *made == now.time) {
            return Ok(Some(picture.clone()));
        }
        // They never lead to themselves; this is for a mistake in what makes sure of it.
        let Some(inner) = within.inner(what.1).filter(|_| deep < 16) else { return Ok(None) };
        let size = if let Inner::Group(group) = inner { group.size } else { now.project.canvas };
        let laid = self.lay(now, what.0, inner.layers(), within, None, deep + 1)?;
        let sheet = self.canvas((what, false), now.time, size, false)?;
        self.composer.paint(&sheet, size, laid.iter().filter_map(Laid::fill))?;
        let mut picture = sheet.picture;
        if let Inner::Scene(scene) = inner {
            picture = self.filter(now, what, &scene.filters, picture)?;
        }
        picture = self.filter(now, what, now.project.filters(what.1), picture)?;
        self.inner.insert(what, (now.time, picture.clone()));
        Ok(Some(picture))
    }

    fn filter(&mut self, now: &Moment, what: What, filters: &[Filter], mut picture: Picture) -> Result<Picture> {
        for filter in filters.iter().filter(|f| for_pictures(f)) {
            let file = which(&filter.kind).and_then(|w| now.open.files.get(&w));
            let slot = self.slots.entry((what, filter.id)).or_default();
            slot.0 = now.time;
            picture = self.composer.filter(&picture, &filter.kind, file.and_then(|f| f.extra.as_ref().ok()), now.time, &mut slot.1)?;
        }
        Ok(picture)
    }

    fn scene(&mut self, now: &Moment, what: For, (scene, within): (&Scene, Within), size: Size) -> Result<Canvas> {
        let laid = self.lay(now, what, &scene.layers, within, None, 0)?;
        let canvas = self.canvas(((what, 0), false), now.time, size, true)?;
        if !scene.filters.iter().any(|f| f.on) {
            self.composer.paint(&canvas, now.project.canvas, laid.iter().filter_map(Laid::fill))?;
            return Ok(canvas);
        }
        // As large as it is, also for a small picture: filters count in pixels.
        let full = self.canvas(((what, 0), true), now.time, now.project.canvas, true)?;
        self.composer.paint(&full, now.project.canvas, laid.iter().filter_map(Laid::fill))?;
        let done = self.filter(now, (what, 0), &scene.filters, full.picture)?;
        let rect = now.project.whole().fitting(done.size.0 as f32, done.size.1 as f32);
        self.composer.paint(&canvas, now.project.canvas, std::iter::once((Fill::Picture(&done, WHOLE.rect), Turned { rect, degrees: 0.0 }, 1.0)))?;
        Ok(canvas)
    }

    fn canvas(&mut self, what: (What, bool), time: i64, size: Size, opaque: bool) -> Result<Canvas> {
        let (used, slot) = self.canvases.entry(what).or_default();
        *used = time;
        fitted(&self.gpu, slot, size, opaque)
    }

    /// The sizes of those with another number can differ.
    fn cover(&mut self, number: Id, time: i64, size: Size) -> Result<Canvas> {
        let canvas = self.canvas(((For::Cover, number), false), time, size, true)?;
        self.composer.paint(&canvas, size, std::iter::empty::<(Fill, [Point; 4], f32)>())?;
        Ok(canvas)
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
                    let waiting = outputs.iter().filter(|o| o.size == output.size).map(|o| o.encoder.room()).max().unwrap_or_default();
                    let picture = self.pools.entry(output.size).or_default().make(&self.gpu, &self.composer, &program.picture, output.size, PICTURES + waiting)?;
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
    /// Nothing if `most` are still with the encoders.
    fn make(&mut self, gpu: &Gpu, composer: &Composer, from: &Picture, size: Size, most: usize) -> Result<Option<Arc<Nv12>>> {
        if self.pictures.len() > most {
            // Those that were needed at the start.
            self.pictures.retain(|p| Arc::strong_count(p) > 1);
        }
        let free = self.pictures.iter().find(|p| Arc::strong_count(p) == 1).cloned();
        let picture = match free {
            Some(picture) => picture,
            None if self.pictures.len() >= most => return Ok(None),
            None => {
                let new = Arc::new(Nv12::new(gpu, size)?);
                self.pictures.push(new.clone());
                new
            }
        };
        if from.size == size && from.opaque {
            composer.convert(from, &picture)?;
        } else {
            let scaled = fitted(gpu, &mut self.scaled, size, true)?;
            composer.scale(from, &scaled)?;
            composer.convert(&scaled.picture, &picture)?;
        }
        Ok(Some(picture))
    }
}

/// The canvas in `slot`, a new one if there is none of this size.
fn fitted(gpu: &Gpu, slot: &mut Option<Canvas>, size: Size, opaque: bool) -> Result<Canvas> {
    if let Some(canvas) = slot.as_ref().filter(|c| c.picture.size == size && c.picture.opaque == opaque) {
        return Ok(canvas.clone());
    }
    let canvas = if opaque { gpu.canvas(size)? } else { gpu.sheet(size)? };
    *slot = Some(canvas.clone());
    Ok(canvas)
}

impl Laid {
    fn fill(&self) -> Option<(Fill<'_>, [Point; 4], f32)> {
        let fill = match &self.look {
            Look::Picture(picture) | Look::Plain(picture) => Fill::Picture(picture, self.part),
            Look::Color(rgb, _) => Fill::Color(*rgb),
            Look::Nothing => return None,
        };
        Some((fill, self.corners, self.seen))
    }
}
