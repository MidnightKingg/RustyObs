//! RustyObs records and streams what is on a canvas: displays, windows, webcams, pictures and texts, with
//! the sound of the computer and of microphones.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod chat;
mod feed;
mod film;
mod library;
mod look;
mod mixer;
mod obs;
mod record;
mod reel;
mod settings;
mod sources;
mod stage;
mod stream;
#[cfg(test)]
mod tests;
mod ui;
mod window;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui_winit::accesskit_winit::{Event as Access, WindowEvent as AccessEvent};
use egui_winit::winit;
use rusty_core::keys::Held;
use rusty_win::desk::Begin;
use rusty_win::gpu::Gpu;
use rusty_win::show::{Brush, Surface};
use rusty_win::{ask, desk, keys, say};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::windows::IconExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Fullscreen, Icon, Window, WindowId, WindowLevel};

use crate::stage::Studio;
use crate::ui::Desk;

const TITLE: &str = "RustyObs";

/// Set for the one that takes over after the graphics card was lost: to what the user has to know.
const AGAIN: &str = "RUSTYOBS_AGAIN";

enum Event {
    /// The stage has a new picture.
    Drawn,
    Repaint(Duration),
    Access(Access),
    /// A key that is looked after went down or up, with what is held.
    Key(u16, bool, Held),
}

impl From<Access> for Event {
    fn from(event: Access) -> Self {
        Self::Access(event)
    }
}

struct App {
    proxy: EventLoopProxy<Event>,
    open: Option<Open>,
}

/// The window and all that is in it.
struct Open {
    window: Window,
    gpu: Gpu,
    surface: Surface,
    brush: Brush,
    textures: window::Textures,
    ctx: egui::Context,
    state: egui_winit::State,
    desk: Desk,
    /// A picture of the stage waits to be shown.
    waiting: Arc<AtomicBool>,
    /// Where the mouse was last.
    pointer: PhysicalPosition<f64>,
    ctrl: bool,
    /// Whether it is on top of the others, and fills the display.
    shown_as: (bool, bool),
    since: Instant,
}

impl Open {
    fn new(events: &ActiveEventLoop, proxy: &EventLoopProxy<Event>) -> Result<Self, String> {
        let cannot = |what: &str, why: &dyn std::fmt::Display| format!("{what}: {why}");
        let home = settings::home();
        let mut notices = Vec::new();
        let saved = settings::load(&home, &mut notices)?;
        notices.extend(std::env::var(AGAIN).ok());
        let (begin, (w, h, maximized)) = (desk::begin(), saved.0.window);
        let icon = Icon::from_resource(1, None).ok();
        let look = Window::default_attributes().with_title(TITLE).with_visible(false).with_window_icon(icon);
        let look = look.with_inner_size(LogicalSize::new(w, h)).with_min_inner_size(LogicalSize::new(900, 600)).with_maximized(maximized).with_active(begin == Begin::InFront);
        let window = events.create_window(look).map_err(|e| cannot("The window cannot be opened", &e))?;
        let handle = match window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
            _ => return Err("The window cannot be opened.".into()),
        };

        let graphics = |e| cannot("RustyObs needs a graphics card with Direct3D 11", &say(&e));
        let gpu = Gpu::new().map_err(graphics)?;
        let size = window.inner_size();
        let surface = Surface::new(&gpu, handle, (size.width, size.height)).map_err(graphics)?;
        let brush = Brush::new(&gpu).map_err(graphics)?;

        let ctx = egui::Context::default();
        look::letters(&ctx);
        look::dress(&ctx, &saved.0.theme);
        // The size is a setting, and Ctrl with plus and minus is not one.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let later = proxy.clone();
        ctx.set_request_repaint_callback(move |info| _ = later.send_event(Event::Repaint(info.delay)));
        let scale = window.scale_factor() as f32;
        let mut state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &window, Some(scale), Some(winit::window::Theme::Dark), Some(8192));
        state.init_accesskit(events, &window, proxy.clone());

        let waiting = Arc::new(AtomicBool::new(false));
        let (new, waits) = (proxy.clone(), waiting.clone());
        let drawn = move || {
            if !waits.swap(true, Ordering::Relaxed) {
                _ = new.send_event(Event::Drawn);
            }
        };
        let studio = Studio::start(&gpu, &saved.1, saved.2.fps, home.join("Browser"), drawn).map_err(graphics)?;
        let mut desk = Desk::new(studio, saved, home, handle, notices, Arc::new(accounts::Internet));
        let pressed = proxy.clone();
        desk.watch = Some(keys::Watch::start(move |key, down, held| _ = pressed.send_event(Event::Key(key, down, held))));
        window.set_visible(true);
        if begin == Begin::Minimized {
            window.set_minimized(true);
        }
        Ok(Self { window, gpu, surface, brush, textures: Default::default(), ctx, state, desk, waiting, pointer: Default::default(), since: Instant::now(), ctrl: false, shown_as: (false, false) })
    }

    fn seen(&self) -> bool {
        self.window.is_minimized() != Some(true) && self.surface.size().0 > 0
    }

    fn draw(&mut self, events: &ActiveEventLoop) {
        self.waiting.store(false, Ordering::Relaxed);
        let input = self.state.take_egui_input(&self.window);
        let mut out = self.ctx.run_ui(input, |ui| self.desk.show(ui));
        self.state.handle_platform_output(&self.window, std::mem::take(&mut out.platform_output));
        let (surface, brush) = (&mut self.surface, &mut self.brush);
        let size = surface.size();
        let background = egui::Rgba::from(look::tone().window).to_array();
        let drawn = self.textures.draw(&self.gpu, &self.ctx, out, size, &self.desk.pictures, |scale, pieces| surface.draw(brush, background, scale, pieces));
        let wanted = (self.desk.prefs.on_top, self.desk.full_screen);
        if wanted != self.shown_as {
            self.shown_as = wanted;
            self.window.set_window_level(if wanted.0 { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
            self.window.set_fullscreen(wanted.1.then_some(Fullscreen::Borderless(None)));
        }
        if self.desk.closed() {
            self.end(events);
        } else if drawn.is_err() {
            self.check_card(events);
        }
    }

    fn end(&mut self, events: &ActiveEventLoop) {
        self.keep_size();
        self.desk.finish();
        events.exit();
    }

    /// If the graphics card was lost, as when its driver is updated, everything on it is gone. A new
    /// RustyObs begins where this one was.
    fn check_card(&mut self, events: &ActiveEventLoop) {
        let Some(why) = self.gpu.lost() else { return };
        let ended = if self.desk.busy() { " What was recorded up to then is saved, and streams have ended." } else { "" };
        let told = format!("The graphics card was restarted, and RustyObs with it: {}.{ended}", say(&why).trim_end_matches('.'));
        self.end(events);
        if std::env::var_os(AGAIN).is_some() && self.since.elapsed() < Duration::from_secs(30) {
            ask::tell(&told);
        } else if let Ok(me) = std::env::current_exe() {
            _ = std::process::Command::new(me).env(AGAIN, told).spawn();
        }
    }

    fn keep_size(&mut self) {
        let size: LogicalSize<u32> = self.window.inner_size().to_logical(self.window.scale_factor());
        let (maximized, seen) = (self.window.is_maximized(), self.seen());
        let window = &mut self.desk.prefs.window;
        window.2 = maximized;
        if !maximized && seen && !self.desk.full_screen {
            (window.0, window.1) = (size.width, size.height);
        }
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.open.is_none() {
            match Open::new(events, &self.proxy) {
                Ok(open) => self.open = Some(open),
                Err(why) => {
                    ask::tell(&why);
                    events.exit();
                }
            }
        }
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(open)) = (cause, &self.open) {
            events.set_control_flow(ControlFlow::Wait);
            open.window.request_redraw();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        let Some(open) = &mut self.open else { return };
        match event {
            Event::Drawn if open.seen() => open.window.request_redraw(),
            Event::Drawn => {
                open.waiting.store(false, Ordering::Relaxed);
                open.desk.unseen();
                open.check_card(events);
            }
            Event::Repaint(Duration::ZERO) => open.window.request_redraw(),
            Event::Repaint(delay) => {
                if let Some(at) = Instant::now().checked_add(delay) {
                    let sooner = !matches!(events.control_flow(), ControlFlow::WaitUntil(then) if then < at);
                    events.set_control_flow(if sooner { ControlFlow::WaitUntil(at) } else { events.control_flow() });
                }
            }
            Event::Key(key, down, held) => {
                open.desk.key(key, down, held);
                open.window.request_redraw();
            }
            Event::Access(Access { window_event, .. }) => {
                match window_event {
                    AccessEvent::InitialTreeRequested => open.ctx.enable_accesskit(),
                    AccessEvent::ActionRequested(request) => open.state.on_accesskit_action_request(request),
                    AccessEvent::AccessibilityDeactivated => open.ctx.disable_accesskit(),
                }
                open.window.request_redraw();
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(open) = &mut self.open else { return };
        let answer = open.state.on_window_event(&open.window, &event);
        match event {
            WindowEvent::RedrawRequested => {
                if open.seen() {
                    open.draw(events);
                }
                return;
            }
            WindowEvent::CloseRequested => {
                if open.desk.close() {
                    open.end(events);
                } else {
                    // The question has to be seen.
                    open.window.set_minimized(false);
                    open.window.request_redraw();
                }
            }
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                open.desk.studio.shared.watched.store(width > 0, Ordering::Relaxed);
                _ = open.surface.resize((width, height));
                if width > 0 {
                    open.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => open.pointer = position,
            // If the mouse is back where it left, as after another window was in front, winit does not say
            // where that is, and egui would ignore clicks until it moves.
            WindowEvent::CursorEntered { device_id } => {
                _ = open.state.on_window_event(&open.window, &WindowEvent::CursorMoved { device_id, position: open.pointer });
            }
            WindowEvent::Focused(focused) => open.desk.in_front = focused,
            WindowEvent::DroppedFile(file) => open.desk.dropped(file),
            WindowEvent::ModifiersChanged(held) => open.ctrl = held.state().control_key(),
            WindowEvent::KeyboardInput { event: KeyEvent { state: ElementState::Pressed, physical_key: PhysicalKey::Code(KeyCode::KeyV), repeat: false, .. }, .. } => open.desk.pasting |= open.ctrl,
            _ => {}
        }
        if answer.repaint {
            open.window.request_redraw();
        }
    }
}

fn main() {
    let mut home = DefaultHasher::new();
    settings::home().hash(&mut home);
    let name = format!("RustyObs-{:x}", home.finish());
    let until = Instant::now() + Duration::from_secs(if std::env::var_os(AGAIN).is_some() { 10 } else { 0 });
    while !desk::only_one(&name) {
        if Instant::now() >= until {
            return desk::bring_up(TITLE);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let begun = EventLoop::<Event>::with_user_event().build().and_then(|events| {
        let mut app = App { proxy: events.create_proxy(), open: None };
        events.run_app(&mut app)
    });
    if let Err(why) = begun {
        ask::tell(&format!("RustyObs cannot start: {why}"));
    }
}
