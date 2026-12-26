//! The windows, and the way from what the interface library wants drawn to triangles on the graphics card.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::Primitive;
use egui::{FullOutput, ImageData, TextureId};
use umbercast_core::project::Size;
use umbercast_win::Result;
use umbercast_win::gpu::{Gpu, Picture};
use umbercast_win::say;
use umbercast_win::show::{Brush, Piece, Surface};
use egui_winit::winit;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Theme, Window, WindowAttributes};


/// The letters and shapes that are used again and again.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, Picture>);

impl Textures {
    /// Hands the triangles of `out` to `draw`, with how many pixels a unit is. `pictures` are those that the
    /// window shows by their numbers.
    pub fn draw(&mut self, gpu: &Gpu, ctx: &egui::Context, mut out: FullOutput, size: Size, pictures: &HashMap<u64, Picture>, draw: impl FnOnce(f32, &[Piece<'_>]) -> Result<()>) -> Result<()> {
        for (id, deltas) in std::mem::take(&mut out.textures_delta.set) {
            for delta in deltas {
                let ImageData::Color(image) = &delta.image;
                let (size, pixels) = ((image.width() as u32, image.height() as u32), bytemuck::cast_slice(image.pixels()));
                match (delta.pos, self.0.get(&id)) {
                    (Some([x, y]), Some(picture)) => picture.patch(gpu, (x as u32, y as u32), size, pixels),
                    _ => _ = self.0.insert(id, Picture::from_rgba(gpu, size, pixels)?),
                }
            }
        }
        let scale = out.pixels_per_point;
        let meshes = ctx.tessellate(out.shapes, scale);
        let pieces: Vec<Piece<'_>> = meshes
            .iter()
            .filter_map(|clipped| {
                let Primitive::Mesh(mesh) = &clipped.primitive else { return None };
                let picture = match mesh.texture_id {
                    TextureId::User(id) => pictures.get(&id)?,
                    id => self.0.get(&id)?,
                };
                let r = clipped.clip_rect;
                let pixel = |at: f32, most: u32| (at * scale).round().clamp(0.0, most as f32) as u32;
                let clip = [pixel(r.min.x, size.0), pixel(r.min.y, size.1), pixel(r.max.x, size.0), pixel(r.max.y, size.1)];
                Some(Piece { corners: bytemuck::cast_slice(&mesh.vertices), indices: &mesh.indices, picture, clip })
            })
            .collect();
        let drawn = draw(scale, &pieces);
        for id in std::mem::take(&mut out.textures_delta.free) {
            self.0.remove(&id);
        }
        drawn
    }
}

/// A window of the system's own, and what draws the interface in it.
pub struct Pane {
    pub window: Arc<Window>,
    pub handle: isize,
    pub ctx: egui::Context,
    pub state: egui_winit::State,
    surface: Surface,
    textures: Textures,
    /// Where the mouse was last.
    pointer: PhysicalPosition<f64>,
}

impl Pane {
    pub fn new<E: From<egui_winit::accesskit_winit::Event> + Send>(events: &ActiveEventLoop, proxy: &EventLoopProxy<E>, gpu: &Gpu, look: WindowAttributes, (theme, motion): (&crate::Theme, f32)) -> std::result::Result<Self, String> {
        let window = Arc::new(events.create_window(known(look.with_visible(false).with_window_icon(icon()))).map_err(|e| format!("The window cannot be opened: {e}"))?);
        let handle = match window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
            Ok(RawWindowHandle::Xlib(handle)) => handle.window as isize,
            // The view that fills it.
            Ok(RawWindowHandle::AppKit(handle)) => handle.ns_view.as_ptr() as isize,
            // There, windows have no numbers that others know.
            Ok(RawWindowHandle::Wayland(_)) => 0,
            _ => return Err("The window cannot be opened.".into()),
        };
        let size = window.inner_size();
        #[cfg(windows)]
        let shown = handle;
        #[cfg(not(windows))]
        let shown = window.clone();
        let surface = Surface::new(gpu, shown, (size.width, size.height)).map_err(|e| no_card(&e))?;
        let ctx = egui::Context::default();
        crate::dress(&ctx, theme, motion);
        // The size is a setting, and Ctrl with plus and minus is not one.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let scale = window.scale_factor() as f32;
        let mut state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &window, Some(scale), Some(Theme::Dark), Some(8192));
        state.init_accesskit(events, &window, proxy.clone());
        Ok(Self { window, handle, ctx, state, surface, textures: Textures::default(), pointer: Default::default() })
    }

    pub fn seen(&self) -> bool {
        self.window.is_minimized() != Some(true) && self.surface.size().0 > 0
    }

    /// Draws what `show` puts in the window of `all`, which has the `pictures` that it shows by their numbers.
    pub fn draw<T>(&mut self, gpu: &Gpu, brush: &mut Brush, all: &mut T, mut show: impl FnMut(&mut T, &mut egui::Ui), pictures: impl Fn(&T) -> &HashMap<u64, Picture>) -> Result<()> {
        let input = self.state.take_egui_input(&self.window);
        let mut out = self.ctx.run_ui(input, |ui| show(all, ui));
        self.state.handle_platform_output(&self.window, std::mem::take(&mut out.platform_output));
        let size = self.surface.size();
        let surface = &mut self.surface;
        let background = egui::Rgba::from(crate::tone().window).to_array();
        self.textures.draw(gpu, &self.ctx, out, size, pictures(all), |scale, pieces| surface.draw(brush, background, scale, pieces))
    }

    /// Takes what happened to the window, and has it drawn anew if that changes it.
    pub fn happened(&mut self, event: &WindowEvent) {
        let answer = self.state.on_window_event(&self.window, event);
        match *event {
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                _ = self.surface.resize((width, height));
                if width > 0 {
                    self.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.pointer = position,
            // If the mouse is back where it left, as after another window was in front, winit does not say
            // where that is, and egui would ignore clicks until it moves.
            WindowEvent::CursorEntered { device_id } => {
                _ = self.state.on_window_event(&self.window, &WindowEvent::CursorMoved { device_id, position: self.pointer });
            }
            _ => {}
        }
        if answer.repaint {
            self.window.request_redraw();
        }
    }
}

/// The mark, beside the title and in the list of open windows.
#[cfg(windows)]
fn icon() -> Option<Icon> {
    winit::platform::windows::IconExtWindows::from_resource(1, None).ok()
}

#[cfg(not(windows))]
fn icon() -> Option<Icon> {
    let ((wide, high), pixels) = umbercast_win::draw::unpack(include_bytes!("../../../assets/logo.png"), 128)?;
    Icon::from_rgba(pixels, wide, high).ok()
}

#[cfg(not(target_os = "linux"))]
fn known(look: WindowAttributes) -> WindowAttributes {
    look
}

/// Tells the desktop which program the window is of: that is how it finds its name and its icon.
#[cfg(target_os = "linux")]
fn known(look: WindowAttributes) -> WindowAttributes {
    use winit::platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11};
    let look = WindowAttributesExtX11::with_name(look, "umbercast", "umbercast");
    WindowAttributesExtWayland::with_name(look, "umbercast", "umbercast")
}

/// What is said where nothing can be drawn.
pub fn no_card(e: &umbercast_win::Error) -> String {
    format!("Umbercast needs a graphics card with {}: {}", if cfg!(windows) { "Direct3D 11" } else if cfg!(target_os = "macos") { "Metal" } else { "Vulkan, and its driver" }, say(e))
}
