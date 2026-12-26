//! The setup of Umbercast. With the program behind it, it installs that; without, it removes it.
//! `--quiet` does so without a window, and `--update` for an Umbercast that is about to end.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod job;
mod parts;
mod window;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_winit::accesskit_winit::{Event as Access, WindowEvent as AccessEvent};
use egui_winit::winit;
use umbercast_look::window::{Pane, no_card};
use umbercast_win::gpu::Gpu;
use umbercast_win::show::Brush;
use umbercast_win::{ask, install};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowButtons, WindowId};

use crate::job::Places;
use crate::window::{Job, SIZE, Setup};

enum Event {
    Repaint(Duration),
    Access(Access),
}

impl From<Access> for Event {
    fn from(event: Access) -> Self {
        Self::Access(event)
    }
}

struct App {
    proxy: EventLoopProxy<Event>,
    setup: Setup,
    open: Option<(Pane, Gpu, Brush)>,
    wrong: Option<String>,
}

impl App {
    fn open(&self, events: &ActiveEventLoop) -> Result<(Pane, Gpu, Brush), String> {
        let gpu = Gpu::new().map_err(|e| no_card(&e))?;
        let look = Window::default_attributes().with_title("Umbercast Setup").with_inner_size(LogicalSize::new(SIZE.0, SIZE.1)).with_resizable(false).with_enabled_buttons(WindowButtons::CLOSE | WindowButtons::MINIMIZE);
        let pane = Pane::new(events, &self.proxy, &gpu, look, (&umbercast_look::Theme::default(), if umbercast_win::desk::animations() { 0.16 } else { 0.0 }))?;
        let brush = Brush::new(&gpu).map_err(|e| no_card(&e))?;
        let later = self.proxy.clone();
        pane.ctx.set_request_repaint_callback(move |info| _ = later.send_event(Event::Repaint(info.delay)));
        let tone = umbercast_look::tone();
        let rgb = |color: egui::Color32| [color.r(), color.g(), color.b()];
        umbercast_win::desk::dress(pane.handle, rgb(tone.window), rgb(tone.text), true);
        pane.window.set_visible(true);
        Ok((pane, gpu, brush))
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        match self.open(events) {
            Ok(open) => {
                self.setup.handle = open.0.handle;
                self.open = Some(open);
            }
            Err(why) => {
                self.wrong = Some(why);
                events.exit();
            }
        }
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some((pane, ..))) = (cause, &self.open) {
            events.set_control_flow(ControlFlow::Wait);
            pane.window.request_redraw();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        let Some((pane, ..)) = &mut self.open else { return };
        match event {
            Event::Repaint(delay) => {
                if let Some(at) = Instant::now().checked_add(delay) {
                    let sooner = !matches!(events.control_flow(), ControlFlow::WaitUntil(then) if then < at);
                    events.set_control_flow(if sooner { ControlFlow::WaitUntil(at) } else { events.control_flow() });
                }
            }
            Event::Access(event) => {
                match event.window_event {
                    AccessEvent::InitialTreeRequested => pane.ctx.enable_accesskit(),
                    AccessEvent::ActionRequested(request) => pane.state.on_accesskit_action_request(request),
                    AccessEvent::AccessibilityDeactivated => pane.ctx.disable_accesskit(),
                }
                pane.window.request_redraw();
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some((pane, gpu, brush)) = &mut self.open else { return };
        match event {
            WindowEvent::RedrawRequested => {
                // It shows no pictures.
                let mut all = (&mut self.setup, HashMap::new());
                if pane.seen() && let Err(e) = pane.draw(gpu, brush, &mut all, |(setup, _), ui| setup.show(ui), |(_, none)| none) {
                    self.wrong = Some(no_card(&e));
                    events.exit();
                }
            }
            WindowEvent::CloseRequested => self.setup.close(),
            event => pane.happened(&event),
        }
        if self.setup.ended {
            events.exit();
        }
    }
}

/// Windows keeps the file of a program that runs, so a copy does it.
/// shortcut: the copy stays among the temporary files, where the next one takes its place and Windows cleans up.
fn elsewhere(me: &Path, quiet: bool) -> Result<(), String> {
    let cannot = |e: std::io::Error| format!("Umbercast cannot be removed: {e}");
    let temporary = std::env::temp_dir();
    let copy = temporary.join("umbercast-uninstall.exe");
    std::fs::copy(me, &copy).map_err(cannot)?;
    let folder = me.parent().unwrap_or(me);
    Command::new(&copy).arg("--from").arg(folder).args(quiet.then_some("--quiet")).current_dir(temporary).spawn().map(drop).map_err(cannot)
}

fn run(quiet: bool, update: bool, from: Option<PathBuf>) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("The setup cannot start: {e}"))?;
    let bytes = std::fs::read(&me).map_err(|e| format!("The setup cannot be read: {e}"))?;
    let carried: Vec<Vec<u8>> = parts::split(&bytes).unwrap_or_default().into_iter().map(Into::into).collect();
    drop(bytes);
    let mut places = Places::new()?;
    let job = match (carried.len(), from) {
        (3, _) => Job::Install(Arc::new(carried.try_into().expect("there are three"))),
        (1, None) => return elsewhere(&me, quiet),
        (1, Some(folder)) => {
            places.folder = folder;
            Job::Remove
        }
        _ => return Err("This setup is not complete. Please download it again.".into()),
    };
    let mut setup = Setup::new(places, job);
    if quiet {
        return setup.quietly().map(drop);
    }
    if update {
        setup.alone();
    }
    let cannot = |e| format!("The setup cannot start: {e}");
    let events = EventLoop::<Event>::with_user_event().build().map_err(cannot)?;
    let mut app = App { proxy: events.create_proxy(), setup, open: None, wrong: None };
    events.run_app(&mut app).map_err(cannot)?;
    app.wrong.map_or(Ok(()), Err)
}

fn main() -> ExitCode {
    install::only_windows_parts();
    let given: Vec<_> = std::env::args_os().skip(1).collect();
    let (quiet, update) = (given.iter().any(|a| a == "--quiet"), given.iter().any(|a| a == "--update"));
    let from = given.iter().skip_while(|a| *a != "--from").nth(1).map(PathBuf::from);
    let Err(why) = run(quiet, update, from) else { return ExitCode::SUCCESS };
    if quiet { eprintln!("{why}") } else { ask::tell(&why) }
    ExitCode::FAILURE
}
