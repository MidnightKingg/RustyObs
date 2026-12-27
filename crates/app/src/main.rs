//! Umbercast records and streams what is on a canvas: displays, windows, webcams, pictures and texts, with
//! the sound of the computer and of microphones.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod chat;
mod feed;
mod film;
mod library;
mod log;
mod look;
mod mixer;
mod obs;
mod record;
mod reel;
mod remote;
mod settings;
mod sources;
mod stage;
mod stream;
#[cfg(test)]
mod tests;
mod ui;
mod update;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui_winit::accesskit_winit::{Event as Access, WindowEvent as AccessEvent};
use egui_winit::winit;
#[cfg(windows)]
use umbercast_core::keys::Act;
use umbercast_core::keys::Held;
use umbercast_win::desk::Begin;
use umbercast_win::gpu::Gpu;
use umbercast_win::show::Brush;
use umbercast_win::{ask, desk, keys, power, say};
#[cfg(windows)]
use umbercast_win::tray::{self, Tray};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
#[cfg(not(windows))]
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, KeyEvent, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowId, WindowLevel};

use crate::log::Log;
use crate::stage::Studio;
use crate::ui::Desk;
use crate::look::window::{Pane, no_card};

const TITLE: &str = "Umbercast";

/// Everything is finished: the program can be ended.
static OVER: AtomicBool = AtomicBool::new(false);

/// Something is recorded or streamed, so that the user is asked before Umbercast ends.
#[cfg(target_os = "macos")]
static BUSY: AtomicBool = AtomicBool::new(false);

/// Set for the one that takes over after the graphics card was lost: to what the user has to know.
const AGAIN: &str = "UMBERCAST_AGAIN";

enum Event {
    /// The stage has a new picture.
    Drawn,
    Repaint(Duration),
    Access(Access),
    /// A key that is looked after went down or up, with what is held.
    Key(u16, bool, Held),
    /// A program asks for something.
    Asked,
    /// The user quits it in the menu that every program has on a Mac, or in the Dock.
    #[cfg(target_os = "macos")]
    Quit,
    /// Something was chosen at the icon beside the clock.
    #[cfg(windows)]
    Tray(u16),
    /// The computer shuts down, or the user logs off.
    End,
}

impl From<Access> for Event {
    fn from(event: Access) -> Self {
        Self::Access(event)
    }
}

struct App {
    log: Log,
    proxy: EventLoopProxy<Event>,
    open: Option<Open>,
}

/// The window, those of the projectors, and all that is in them.
struct Open {
    main: Pane,
    /// With the numbers and the displays of their projectors.
    projectors: Vec<(u64, Option<String>, Pane)>,
    gpu: Gpu,
    brush: Brush,
    desk: Desk,
    /// A picture of the stage waits to be shown.
    waiting: Arc<AtomicBool>,
    ctrl: bool,
    /// Whether it is on top of the others, and fills the display.
    shown_as: (bool, bool),
    since: Instant,
    /// The icon beside the clock, if the window goes there when it is minimized.
    #[cfg(windows)]
    tray: Option<Tray>,
}

/// What is in the menu of the icon beside the clock, besides the acts, which have the numbers after these.
#[cfg(windows)]
const SHOW: u16 = 1;
#[cfg(windows)]
const EXIT: u16 = 2;
#[cfg(windows)]
const ACTS: [Act; 6] = [Act::StartStream, Act::StopStream, Act::StartRecording, Act::StopRecording, Act::HideAll, Act::ShowAll];

impl Open {
    fn new(events: &ActiveEventLoop, proxy: &EventLoopProxy<Event>, log: Log) -> Result<Self, String> {
        let home = settings::home();
        let mut notices = Vec::new();
        let saved = settings::load(&home, &mut notices)?;
        notices.extend(std::env::var(AGAIN).ok());
        let (begin, (w, h, maximized)) = (desk::begin(), saved.0.window);
        let gpu = Gpu::new().map_err(|e| no_card(&e))?;
        log.say(&gpu.name());
        let look = Window::default_attributes().with_title(TITLE).with_inner_size(LogicalSize::new(w, h)).with_min_inner_size(LogicalSize::<u32>::from(settings::SMALLEST)).with_active(begin == Begin::InFront);
        let main = Pane::new(events, proxy, &gpu, look, (&saved.0.look(), saved.0.motion().seconds()))?;
        let brush = Brush::new(&gpu).map_err(|e| no_card(&e))?;
        let later = proxy.clone();
        main.ctx.set_request_repaint_callback(move |info| _ = later.send_event(Event::Repaint(info.delay)));

        let waiting = Arc::new(AtomicBool::new(false));
        let (new, waits) = (proxy.clone(), waiting.clone());
        let drawn = move || {
            if !waits.swap(true, Ordering::Relaxed) {
                _ = new.send_event(Event::Drawn);
            }
        };
        let studio = Studio::start(&gpu, &saved.1, saved.2.fps, home.join("Browser"), drawn).map_err(|e| no_card(&e))?;
        let mut desk = Desk::new(studio, saved, log, home, main.handle, notices, Arc::new(accounts::Internet));
        update::tidy();
        if desk.prefs.updates {
            desk.look_for_update(false);
        }
        let pressed = proxy.clone();
        desk.watch = Some(keys::Watch::start(move |key, down, held| _ = pressed.send_event(Event::Key(key, down, held))));
        let asked = proxy.clone();
        desk.listen(Arc::new(move || _ = asked.send_event(Event::Asked)));
        let end = proxy.clone();
        power::at_the_end(main.handle, move || {
            _ = end.send_event(Event::End);
            power::go_on(Duration::from_secs(20), || OVER.load(Ordering::Relaxed));
        });
        // On the display where it was, or on another one if that is gone.
        #[cfg(windows)]
        desk::settle(main.handle, desk.prefs.place);
        #[cfg(not(windows))]
        settle(&main.window, desk.prefs.place);
        if maximized {
            main.window.set_maximized(true);
        }
        main.window.set_visible(true);
        if begin == Begin::Minimized {
            main.window.set_minimized(true);
        }
        Ok(Self { main, projectors: Vec::new(), gpu, brush, desk, waiting, since: Instant::now(), ctrl: false, shown_as: (false, false), #[cfg(windows)] tray: None })
    }

    fn draw(&mut self, events: &ActiveEventLoop, proxy: &EventLoopProxy<Event>) {
        self.waiting.store(false, Ordering::Relaxed);
        let drawn = self.main.draw(&self.gpu, &mut self.brush, &mut self.desk, |desk, ui| desk.show(ui), |desk| &desk.pictures);
        let wanted = (self.desk.prefs.on_top, self.desk.full_screen);
        if wanted != self.shown_as {
            self.shown_as = wanted;
            self.main.window.set_window_level(level(wanted.0));
            self.main.window.set_fullscreen(wanted.1.then_some(Fullscreen::Borderless(None)));
        }
        self.follow_projectors(events, proxy);
        if self.desk.closed() {
            self.end(events);
        } else if drawn.is_err() {
            self.check_card(events);
        }
    }

    /// Opens and closes the windows of the projectors, and moves them to their displays.
    fn follow_projectors(&mut self, events: &ActiveEventLoop, proxy: &EventLoopProxy<Event>) {
        let wanted = self.desk.projectors.clone();
        self.projectors.retain(|(id, ..)| wanted.iter().any(|p| p.id == *id));
        // A display that is not there any more, or not yet.
        let fullscreen = |display: &str| events.available_monitors().find(|m| is_called(m, display)).map(|m| Fullscreen::Borderless(Some(m)));
        for projector in &wanted {
            let full = projector.display.as_deref().and_then(fullscreen);
            match self.projectors.iter_mut().find(|(id, ..)| *id == projector.id) {
                Some((_, display, pane)) if *display != projector.display => {
                    display.clone_from(&projector.display);
                    pane.window.set_fullscreen(full);
                }
                Some(_) => {}
                None => {
                    let look = Window::default_attributes().with_title(self.desk.projector_title(projector)).with_inner_size(LogicalSize::new(960, 540)).with_min_inner_size(LogicalSize::new(160, 90)).with_fullscreen(full);
                    match Pane::new(events, proxy, &self.gpu, look, (&self.desk.prefs.look(), self.desk.prefs.motion().seconds())) {
                        Ok(pane) => {
                            desk::hide_from_capture(pane.handle, self.desk.prefs.hidden);
                            desk::dress(pane.handle, [0; 3], [255; 3], true);
                            pane.window.set_window_level(level(self.desk.prefs.projectors.on_top));
                            pane.window.set_visible(true);
                            self.projectors.push((projector.id, projector.display.clone(), pane));
                        }
                        Err(why) => {
                            self.desk.projectors.retain(|p| p.id != projector.id);
                            self.desk.notice(why);
                        }
                    }
                }
            }
        }
        self.look();
    }

    /// The stage has to know whether somebody sees what it draws.
    fn look(&self) {
        self.desk.studio.shared.watched.store(self.main.seen() || !self.projectors.is_empty(), Ordering::Relaxed);
    }

    /// The user wants it to end. If something would be cut off, they are asked.
    fn leave(&mut self, events: &ActiveEventLoop) {
        if self.desk.close() {
            self.end(events);
        } else {
            // The question has to be seen.
            self.show();
        }
    }

    /// Brings the window to the front, wherever it is.
    fn show(&self) {
        #[cfg(windows)]
        desk::raise(self.main.handle);
        #[cfg(not(windows))]
        self.main.window.set_minimized(false);
        self.main.window.request_redraw();
    }

    /// The icon beside the clock is there for as long as it is wanted, and says what is going on.
    #[cfg(windows)]
    fn follow_tray(&mut self, proxy: &EventLoopProxy<Event>) {
        if self.desk.prefs.tray != self.tray.is_some() {
            let chosen = proxy.clone();
            self.tray = self.desk.prefs.tray.then(|| Tray::new(move |id| _ = chosen.send_event(Event::Tray(id))).ok()).flatten();
        }
        let Some(icon) = &self.tray else { return };
        let (tip, acts) = self.desk.tray();
        let line = |id, text: &str, can| tray::Line { id, text: text.into(), can };
        let mut lines = vec![line(SHOW, "Show Umbercast", true), tray::Line::default()];
        lines.extend(acts.iter().filter_map(|(act, can)| Some(line(EXIT + 1 + ACTS.iter().position(|a| a == act)? as u16, act.name(), *can))));
        lines.extend([tray::Line::default(), line(EXIT, "Exit", true)]);
        icon.say(&tip, lines);
    }

    /// Minimized, the window leaves the taskbar if there is an icon to get it back with.
    #[cfg(windows)]
    fn resized(&mut self, proxy: &EventLoopProxy<Event>) {
        self.follow_tray(proxy);
        if self.main.window.is_minimized() == Some(true) && self.tray.as_ref().is_some_and(Tray::there) {
            desk::hide(self.main.handle);
        }
    }

    #[cfg(windows)]
    fn chosen(&mut self, events: &ActiveEventLoop, id: u16) {
        match id {
            tray::ICON | SHOW => self.show(),
            EXIT => self.leave(events),
            _ => {
                if ACTS.get(usize::from(id - EXIT - 1)).is_some_and(|act| self.desk.chosen_in_tray(*act)) {
                    self.show();
                }
            }
        }
    }

    fn end(&mut self, events: &ActiveEventLoop) {
        self.keep_size();
        self.desk.finish();
        OVER.store(true, Ordering::Relaxed);
        events.exit();
    }

    /// If the graphics card was lost, as when its driver is updated, everything on it is gone. A new
    /// Umbercast begins where this one was.
    fn check_card(&mut self, events: &ActiveEventLoop) {
        let Some(why) = self.gpu.lost() else { return };
        let ended = if self.desk.busy() { " What was recorded up to then is saved, and streams have ended." } else { "" };
        let told = format!("The graphics card was restarted, and Umbercast with it: {}.{ended}", say(&why).trim_end_matches('.'));
        self.desk.notice(told.as_str());
        self.end(events);
        if std::env::var_os(AGAIN).is_some() && self.since.elapsed() < Duration::from_secs(30) {
            ask::tell(&told);
        } else if let Ok(me) = std::env::current_exe() {
            _ = std::process::Command::new(me).env(AGAIN, told).spawn();
        }
    }

    fn keep_size(&mut self) {
        let main = &self.main.window;
        let size: LogicalSize<u32> = main.inner_size().to_logical(main.scale_factor());
        let (maximized, seen) = (main.is_maximized(), self.main.seen());
        if let Some(at) = main.outer_position().ok().filter(|_| seen && !self.desk.full_screen) {
            self.desk.prefs.place = Some((at.x, at.y));
        }
        let window = &mut self.desk.prefs.window;
        window.2 = maximized;
        if !maximized && seen && !self.desk.full_screen {
            (window.0, window.1) = (size.width, size.height);
        }
    }

    /// Something happened to the window of a projector. What is chosen in it is done with the next picture.
    fn projected(&mut self, window: WindowId, event: &WindowEvent) {
        let Some((id, _, pane)) = self.projectors.iter_mut().find(|(.., pane)| pane.window.id() == window) else { return };
        let id = *id;
        if matches!(event, WindowEvent::RedrawRequested) {
            if pane.seen() {
                _ = pane.draw(&self.gpu, &mut self.brush, &mut self.desk, |desk, ui| desk.projector(ui, id), |desk| &desk.pictures);
                pane.window.set_window_level(level(self.desk.prefs.projectors.on_top));
            }
        } else if matches!(event, WindowEvent::CloseRequested) {
            self.desk.projectors.retain(|p| p.id != id);
        } else {
            pane.happened(event);
        }
    }
}

/// Puts the window where it was the last time, `at` its corner, if there still is a display. It is no larger than that one.
#[cfg(not(windows))]
fn settle(window: &Window, at: Option<(i32, i32)>) {
    let has = |m: &MonitorHandle, (x, y): (i32, i32)| {
        let (from, size) = (m.position(), m.size());
        (from.x..from.x + size.width as i32).contains(&x) && (from.y..from.y + size.height as i32).contains(&y)
    };
    let there = at.and_then(|at| Some((at, window.available_monitors().find(|m| has(m, at))?)));
    if let Some(((x, y), _monitor)) = &there {
        let to = PhysicalPosition::new(*x, *y);
        // Each display there counts in its own pixels, and the window may be on another one now.
        #[cfg(target_os = "macos")]
        let to = to.to_logical::<f64>(_monitor.scale_factor());
        window.set_outer_position(to);
    }
    if let Some(monitor) = there.map(|(_, monitor)| monitor).or_else(|| window.current_monitor()) {
        let most = monitor.size().to_logical::<f64>(monitor.scale_factor());
        let now = window.inner_size().to_logical::<f64>(window.scale_factor());
        if now.width > most.width || now.height > most.height {
            _ = window.request_inner_size(LogicalSize::new(now.width.min(most.width), now.height.min(most.height)));
        }
    }
}

/// Whether this is the display that is called so.
#[cfg(not(target_os = "macos"))]
fn is_called(monitor: &MonitorHandle, display: &str) -> bool {
    monitor.name().as_deref() == Some(display)
}

/// winit knows no name there that stays the same, only the number.
#[cfg(target_os = "macos")]
fn is_called(monitor: &MonitorHandle, display: &str) -> bool {
    use winit::platform::macos::MonitorHandleExtMacOS;
    desk::displays().iter().any(|d| d.device == display && d.handle == monitor.native_id() as isize)
}

fn level(on_top: bool) -> WindowLevel {
    if on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.open.is_none() {
            match Open::new(events, &self.proxy, self.log.clone()) {
                Ok(open) => self.open = Some(open),
                Err(why) => {
                    self.log.say(&why);
                    ask::tell(&why);
                    events.exit();
                }
            }
        }
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(open)) = (cause, &self.open) {
            events.set_control_flow(ControlFlow::Wait);
            open.main.window.request_redraw();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        let Some(open) = &mut self.open else { return };
        match event {
            Event::Drawn => {
                #[cfg(target_os = "macos")]
                BUSY.store(open.desk.busy(), Ordering::Relaxed);
                #[cfg(windows)]
                open.follow_tray(&self.proxy);
                if open.main.seen() {
                    open.main.window.request_redraw();
                } else {
                    open.waiting.store(false, Ordering::Relaxed);
                    open.desk.unseen();
                    open.follow_projectors(events, &self.proxy);
                    open.check_card(events);
                }
                open.projectors.iter().for_each(|(.., pane)| pane.window.request_redraw());
            }
            Event::Repaint(Duration::ZERO) => open.main.window.request_redraw(),
            Event::Repaint(delay) => {
                if let Some(at) = Instant::now().checked_add(delay) {
                    let sooner = !matches!(events.control_flow(), ControlFlow::WaitUntil(then) if then < at);
                    events.set_control_flow(if sooner { ControlFlow::WaitUntil(at) } else { events.control_flow() });
                }
            }
            Event::Key(key, down, held) => {
                open.desk.key(key, down, held);
                open.main.window.request_redraw();
            }
            Event::Asked => {
                open.desk.serve();
                open.main.window.request_redraw();
            }
            #[cfg(target_os = "macos")]
            Event::Quit => open.leave(events),
            #[cfg(windows)]
            Event::Tray(id) => open.chosen(events, id),
            Event::End => open.end(events),
            Event::Access(Access { window_id, window_event }) => {
                let pane = std::iter::once(&mut open.main).chain(open.projectors.iter_mut().map(|(.., pane)| pane)).find(|pane| pane.window.id() == window_id);
                let Some(pane) = pane else { return };
                match window_event {
                    AccessEvent::InitialTreeRequested => pane.ctx.enable_accesskit(),
                    AccessEvent::ActionRequested(request) => pane.state.on_accesskit_action_request(request),
                    AccessEvent::AccessibilityDeactivated => pane.ctx.disable_accesskit(),
                }
                pane.window.request_redraw();
            }
        }
    }

    /// macOS ends the program right after this if it was quit in its menu or in the Dock.
    #[cfg(target_os = "macos")]
    fn exiting(&mut self, events: &ActiveEventLoop) {
        if let Some(mut open) = self.open.take()
            && !OVER.load(Ordering::Relaxed)
        {
            open.end(events);
            self.log.say("Umbercast ended");
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        let Some(open) = &mut self.open else { return };
        if window != open.main.window.id() {
            return open.projected(window, &event);
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            if open.main.seen() {
                open.draw(events, &self.proxy);
            }
            return;
        }
        open.main.happened(&event);
        match event {
            WindowEvent::CloseRequested => open.leave(events),
            WindowEvent::Resized(_) => {
                open.look();
                #[cfg(windows)]
                open.resized(&self.proxy);
            }
            WindowEvent::Focused(focused) => open.desk.in_front = focused,
            // A page in a dock had it: neither system gives it back to a window that is in front already.
            WindowEvent::MouseInput { state: ElementState::Pressed, .. } if !open.desk.in_front => desk::take_keyboard(open.desk.window),
            WindowEvent::DroppedFile(file) => open.desk.dropped(file),
            WindowEvent::ModifiersChanged(held) => open.ctrl = if cfg!(target_os = "macos") { held.state().super_key() } else { held.state().control_key() },
            WindowEvent::KeyboardInput { event: KeyEvent { state: ElementState::Pressed, physical_key: PhysicalKey::Code(KeyCode::KeyV), repeat: false, .. }, .. } => open.desk.pasting |= open.ctrl,
            _ => {}
        }
    }
}

fn main() {
    // The engine of web pages is this program once more.
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == "--pages") {
        return umbercast_win::page::help();
    }
    let mut home = DefaultHasher::new();
    settings::home().hash(&mut home);
    let name = format!("Umbercast-{:x}", home.finish());
    let until = Instant::now() + Duration::from_secs(if std::env::var_os(AGAIN).is_some() { 10 } else { 0 });
    while !desk::only_one(&name) {
        if Instant::now() >= until {
            return desk::bring_up(TITLE);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    #[cfg(unix)]
    settings::make_home();
    let log = Log::begin(&settings::home());
    log.watch();
    log.say(&format!("Umbercast {} on {}", env!("CARGO_PKG_VERSION"), desk::system()));
    let mut events = EventLoop::<Event>::with_user_event();
    // The way of X11 also on Wayland, which nearly always has it too: there, a window can say where it is and that it stays on
    // top, and is told of shortcuts while another program of that kind is in front.
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) {
        winit::platform::x11::EventLoopBuilderExtX11::with_x11(&mut events);
    }
    let begun = events.build().and_then(|events| {
        let mut app = App { log: log.clone(), proxy: events.create_proxy(), open: None };
        #[cfg(target_os = "macos")]
        desk::on_quit({
            let asked = std::sync::Mutex::new(events.create_proxy());
            move || !BUSY.load(Ordering::Relaxed) || asked.lock().unwrap().send_event(Event::Quit).is_err()
        });
        events.run_app(&mut app)
    });
    if let Err(why) = begun {
        log.say(&why.to_string());
        ask::tell(&format!("Umbercast cannot start: {why}"));
    }
    log.say("Umbercast ended");
}
