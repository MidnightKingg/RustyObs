//! Displays and windows, captured through the X server. On Wayland, where that sees only the windows of older programs,
//! the desktop does it: `cast`.

use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{ptr, slice, thread};

use umbercast_core::project::Size;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask, ImageFormat};
use x11rb::rust_connection::RustConnection;

use super::cast::Cast;
use super::desk;
use crate::gpu::{Gpu, Picture};
use crate::{Result, wrong};

/// The handle of what is captured.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Display(isize),
    Window(isize),
}

#[derive(Default)]
pub(super) struct Shared {
    latest: Mutex<Option<Picture>>,
    /// Why there is no picture.
    why: Mutex<String>,
    ended: AtomicBool,
    pub stop: AtomicBool,
}

impl Shared {
    /// Puts pixels where the latest picture was, blue first and without gaps between the rows.
    pub fn keep(&self, gpu: &Gpu, size: Size, pixels: &[u8]) -> Result<()> {
        let mut latest = self.latest.lock().unwrap();
        match &*latest {
            Some(picture) if picture.size == size => picture.patch(gpu, (0, 0), size, pixels),
            // What a program leaves in the fourth byte means nothing.
            _ => *latest = Some(Picture::from_pixels(gpu, size, pixels, true)?),
        }
        Ok(())
    }

    /// From now on there is no picture, and `why`.
    pub fn without(&self, why: &str) {
        *self.why.lock().unwrap() = why.into();
        *self.latest.lock().unwrap() = None;
    }
}

/// Captures until it is dropped.
pub struct Capture {
    shared: Arc<Shared>,
    cast: Option<Cast>,
}

/// shortcut: so often, whatever is recorded, and also when nothing moves. Ask the X server what has changed (Damage) once
/// that is too much for somebody's computer.
const EVERY: Duration = Duration::from_micros(16_667);

impl Capture {
    /// The first picture is there when it returns, so that nothing blinks where another capture was. Only the desktop
    /// of Wayland takes longer, which may have to ask the user.
    pub fn start(gpu: &Gpu, target: Target, cursor: bool) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        if desk::on_wayland() && !matches!(target, Target::Window(window) if window != desk::ASKED) {
            let display = if let Target::Display(handle) = target { desk::displays().into_iter().find(|d| d.handle == handle).map(|d| d.device) } else { None };
            return Ok(Self { cast: Some(Cast::start(gpu, display, cursor, false, shared.clone())), shared });
        }
        let mut grab = Grab::open(target, cursor)?;
        grab.look(gpu, &shared)?;
        let (gpu, mine) = (gpu.clone(), shared.clone());
        thread::spawn(move || {
            let mut next = Instant::now() + EVERY;
            while !mine.stop.load(Ordering::Relaxed) {
                thread::sleep(next.saturating_duration_since(Instant::now()));
                next = (next + EVERY).max(Instant::now());
                if grab.look(&gpu, &mine).is_err() {
                    mine.ended.store(true, Ordering::Relaxed);
                    return;
                }
            }
        });
        Ok(Self { shared, cast: None })
    }

    /// The latest picture, once there is one.
    pub fn picture(&self) -> Option<Picture> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// Why there is no picture, if so.
    pub fn trouble(&self) -> Option<String> {
        self.shared.latest.lock().unwrap().is_none().then(|| self.shared.why.lock().unwrap().clone())
    }

    /// Whether the desktop asks the user what is captured.
    pub fn asks(&self) -> bool {
        self.cast.is_some()
    }

    /// Has it ask them again.
    pub fn ask_again(&mut self) {
        if let Some(cast) = &mut self.cast {
            self.shared.stop.store(true, Ordering::Relaxed);
            self.shared = Arc::default();
            *cast = cast.again(self.shared.clone());
        }
    }

    /// The window was closed, or the display is gone.
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Memory that the X server writes pictures into.
struct Memory {
    segment: u32,
    at: *mut u8,
    long: usize,
}

unsafe impl Send for Memory {}

impl Memory {
    fn new(to: &RustConnection, long: usize) -> Result<Self> {
        let segment = to.generate_id().map_err(wrong)?;
        let made = to.shm_create_segment(segment, long as u32, false).map_err(wrong)?.reply().map_err(wrong)?;
        let at = unsafe { libc::mmap(ptr::null_mut(), long, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, made.shm_fd.as_raw_fd(), 0) };
        if at == libc::MAP_FAILED { Err(std::io::Error::last_os_error().into()) } else { Ok(Self { segment, at: at.cast(), long }) }
    }

    /// While nobody asks the X server for another picture, only this has it.
    fn bytes(&mut self) -> &mut [u8] {
        unsafe { slice::from_raw_parts_mut(self.at, self.long) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.at.cast(), self.long) };
    }
}

/// Takes one picture after another. What the X server keeps for it goes with the connection.
struct Grab {
    to: RustConnection,
    root: u32,
    target: Target,
    cursor: bool,
    /// What is copied, and which part of it.
    from: u32,
    corner: [i32; 2],
    size: Size,
    memory: Option<Memory>,
    checked: Instant,
}

impl Grab {
    fn open(target: Target, cursor: bool) -> Result<Self> {
        let (to, screen) = x11rb::connect(None).map_err(wrong)?;
        let root = to.setup().roots[screen].root;
        to.xfixes_query_version(5, 0).map_err(wrong)?.reply().map_err(wrong)?;
        if let Target::Window(window) = target {
            let window = window as u32;
            to.composite_query_version(0, 4).map_err(wrong)?.reply().map_err(wrong)?;
            // Told of what happens to it, from before it is looked at.
            to.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY)).map_err(wrong)?.check().map_err(|_| wrong("the window is closed"))?;
            // It gets a picture of its own, which is whole also where other windows are above it.
            to.composite_redirect_window(window, Redirect::AUTOMATIC).map_err(wrong)?.check().map_err(wrong)?;
        }
        let mut this = Self { to, root, target, cursor, from: 0, corner: [0; 2], size: (0, 0), memory: None, checked: Instant::now() };
        this.aim()?;
        Ok(this)
    }

    /// Finds out where the picture is now, and how large.
    fn aim(&mut self) -> Result<()> {
        let size = self.size;
        match self.target {
            Target::Display(handle) => (self.from, (self.corner, self.size)) = (self.root, desk::display_place(handle).ok_or_else(|| wrong("this display is not connected"))?),
            Target::Window(window) => {
                let picture = self.to.generate_id().map_err(wrong)?;
                self.to.composite_name_window_pixmap(window as u32, picture).map_err(wrong)?.check().map_err(|_| wrong("the window is minimized"))?;
                let before = std::mem::replace(&mut self.from, picture);
                if before != 0 {
                    _ = self.to.free_pixmap(before);
                }
                let shape = self.to.get_geometry(picture).map_err(wrong)?.reply().map_err(wrong)?;
                self.size = (shape.width.into(), shape.height.into());
            }
        }
        if self.size != size || self.memory.is_none() {
            if let Some(old) = self.memory.take() {
                _ = self.to.shm_detach(old.segment);
            }
            self.memory = Some(Memory::new(&self.to, self.size.0 as usize * self.size.1 as usize * 4)?);
        }
        Ok(())
    }

    /// Shows what is there now. An error if it is gone.
    fn look(&mut self, gpu: &Gpu, out: &Shared) -> Result<()> {
        let mut changed = false;
        while let Some(event) = self.to.poll_for_event().map_err(wrong)? {
            match event {
                Event::ConfigureNotify(now) => changed |= (u32::from(now.width), u32::from(now.height)) != self.size,
                Event::MapNotify(_) => changed = true,
                Event::DestroyNotify(_) => return Err(wrong("the window is closed")),
                _ => {}
            }
        }
        if let Target::Display(handle) = self.target && self.checked.elapsed() > Duration::from_secs(1) {
            self.checked = Instant::now();
            changed = desk::display_place(handle) != Some((self.corner, self.size));
        }
        // One that is minimized keeps its last picture, and gets another once it is back.
        if changed && let Err(e) = self.aim() && !matches!(self.target, Target::Window(window) if desk::window_is_there(window)) {
            return Err(e);
        }
        let (size, [x, y]) = (self.size, self.corner);
        let Some(memory) = &mut self.memory else { return Ok(()) };
        let got = self.to.shm_get_image(self.from, x as i16, y as i16, size.0 as u16, size.1 as u16, !0, ImageFormat::Z_PIXMAP.into(), memory.segment, 0).map_err(wrong)?.reply().map_err(wrong)?;
        if !matches!(got.depth, 24 | 32) {
            return Err(wrong(format!("its colors have {} bits, which Umbercast cannot capture", got.depth)));
        }
        if self.cursor && let Ok(cursor) = self.to.xfixes_get_cursor_image().map_err(wrong)?.reply() {
            let corner = match self.target {
                Target::Display(_) => Some(self.corner),
                Target::Window(window) => self.to.translate_coordinates(window as u32, self.root, 0, 0).map_err(wrong)?.reply().ok().map(|at| [at.dst_x.into(), at.dst_y.into()]),
            };
            if let Some([x, y]) = corner {
                let at = [i32::from(cursor.x) - i32::from(cursor.xhot) - x, i32::from(cursor.y) - i32::from(cursor.yhot) - y];
                lay(memory.bytes(), size, at, (cursor.width.into(), cursor.height.into()), &cursor.cursor_image);
            }
        }
        out.keep(gpu, size, memory.bytes())
    }
}

/// Lays a small picture on a large one, `at` this place. Its colours are darkened by how much shows through already.
fn lay(on: &mut [u8], size: Size, at: [i32; 2], small: Size, pixels: &[u32]) {
    for (row, y) in pixels.chunks_exact(small.0.max(1) as usize).zip(at[1]..) {
        for (pixel, x) in row.iter().zip(at[0]..) {
            if x >= 0 && y >= 0 && (x as u32) < size.0 && (y as u32) < size.1 {
                let place = (y as usize * size.0 as usize + x as usize) * 4;
                let [b, g, r, a] = pixel.to_le_bytes();
                for (to, from) in on[place..].iter_mut().zip([b, g, r]) {
                    *to = (u32::from(from) + u32::from(*to) * (255 - u32::from(a)) / 255).min(255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use x11rb::protocol::xproto::{ConfigureWindowAux, CreateGCAux, CreateWindowAux, Rectangle, WindowClass};

    use super::*;

    #[test]
    fn a_cursor_at_the_edge_is_laid_on_as_far_as_it_is_seen() {
        let mut picture = [100u8; 3 * 2 * 4];
        // Whole, half, and not at all: only the first two columns are there.
        lay(&mut picture, (3, 2), [1, 1], (3, 2), &[0xFF00_00FF, 0x8000_8000, 0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF]);
        assert_eq!(picture[..16], [100; 16]);
        assert_eq!(picture[16..19], [255, 0, 0]);
        assert_eq!(picture[20..23], [49, 177, 49]);
        lay(&mut picture, (3, 2), [-5, -5], (2, 2), &[!0; 4]);
        assert_eq!(picture[..16], [100; 16]);
    }

    fn until(what: impl Fn() -> bool, why: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(Instant::now() < end, "{why}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Of a display that only the tests have.
    #[test]
    #[ignore = "opens windows: run it on a display of its own"]
    fn a_display_and_a_window_that_changes_are_captured() {
        let (gpu, display) = (Gpu::new().unwrap(), desk::displays().remove(0));
        let screen = Capture::start(&gpu, Target::Display(display.handle), true).unwrap();
        assert_eq!(screen.picture().unwrap().size, display.size);
        let (to, number) = x11rb::connect(None).unwrap();
        let root = to.setup().roots[number].root;
        // Two in the same place: the one below is captured whole all the same.
        let window = |color: u32| {
            let id = to.generate_id().unwrap();
            let look = CreateWindowAux::new().background_pixel(color).override_redirect(1);
            to.create_window(x11rb::COPY_DEPTH_FROM_PARENT, id, root, 20, 30, 64, 48, 0, WindowClass::INPUT_OUTPUT, 0, &look).unwrap();
            to.map_window(id).unwrap().check().unwrap();
            id
        };
        let (below, above) = (window(0xFF0000), window(0x0000FF));
        let pixel = |of: &Capture, x: usize, y: usize| {
            let picture = of.picture().unwrap();
            let all = gpu.pixels(&picture).unwrap();
            <[u8; 3]>::try_from(&all[(y * picture.size.0 as usize + x) * 4..][..3]).unwrap()
        };
        until(|| pixel(&screen, 25, 35) == [255, 0, 0], "the upper window is seen on the display");
        let red = Capture::start(&gpu, Target::Window(below as isize), false).unwrap();
        assert_eq!(red.picture().unwrap().size, (64, 48));
        until(|| pixel(&red, 5, 5) == [0, 0, 255], "the lower one by itself");
        // What is drawn on it, and how large it is, is followed.
        let pen = to.generate_id().unwrap();
        to.create_gc(pen, below, &CreateGCAux::new().foreground(0x00FF00)).unwrap();
        to.poly_fill_rectangle(below, pen, &[Rectangle { x: 0, y: 0, width: 10, height: 10 }]).unwrap().check().unwrap();
        until(|| pixel(&red, 5, 5) == [0, 255, 0], "what was drawn");
        to.configure_window(below, &ConfigureWindowAux::new().width(150).height(90)).unwrap().check().unwrap();
        until(|| red.picture().unwrap().size == (150, 90) && pixel(&red, 140, 80) == [0, 0, 255], "the larger one");
        // Minimized it stays as it was, and it comes back.
        to.unmap_window(below).unwrap().check().unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(!red.ended() && Capture::start(&gpu, Target::Window(below as isize), false).is_err());
        to.map_window(below).unwrap().check().unwrap();
        to.poly_fill_rectangle(below, pen, &[Rectangle { x: 100, y: 0, width: 10, height: 10 }]).unwrap().check().unwrap();
        until(|| pixel(&red, 105, 5) == [0, 255, 0], "it is back");
        to.destroy_window(below).unwrap().check().unwrap();
        until(|| red.ended(), "it is closed");
        to.destroy_window(above).unwrap().check().unwrap();
        assert!(!screen.ended() && Capture::start(&gpu, Target::Window(below as isize), false).is_err());
    }
}
