//! The process that has WebKitGTK, from the side of Umbercast. `webkit` is the other side.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;

use umbercast_core::project::Size;
use serde::Serialize;

use crate::Result;
use crate::gpu::{Gpu, Picture};
use crate::page::{Ask, Begin, Tell};
use crate::pool::Pool;

/// What this program is begun with to be the engine: it then calls `help`. Tests are other programs.
pub static HELPER: Mutex<&[&str]> = Mutex::new(if cfg!(test) { &["page::tests::pages_helper", "--exact", "--ignored", "--nocapture"] } else { &["--pages"] });

/// Where a picture is: a file of that process, by its number.
pub(crate) type Shown = i32;

pub(crate) struct Helper {
    process: Child,
    socket: UnixStream,
}

impl Drop for Helper {
    fn drop(&mut self) {
        // Those it has begun itself end with it.
        _ = self.process.kill();
        _ = self.process.wait();
    }
}

impl Helper {
    /// `heard` is told nothing once it has ended.
    pub fn start(begin: Begin, heard: impl Fn(Option<Tell>) + Send + 'static) -> Result<Self> {
        let (socket, other) = UnixStream::pair()?;
        let mut order = Command::new("/proc/self/exe");
        order.args(*HELPER.lock().unwrap()).stdin(Stdio::from(OwnedFd::from(other)));
        if !cfg!(test) {
            // The engine could say an address there.
            order.stdout(Stdio::null()).stderr(Stdio::null());
        }
        // The main window is one of X11 too. A pixel of a page is one of the picture, whatever the displays are set to.
        // The last one gives the pictures as they are, without a way through the graphics card.
        order.envs([("GDK_BACKEND", "x11"), ("GDK_SCALE", "1"), ("GDK_DPI_SCALE", "1"), ("NO_AT_BRIDGE", "1"), ("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1")]);
        let (process, answers) = (order.spawn()?, BufReader::new(socket.try_clone()?));
        thread::spawn(move || {
            for told in answers.lines().map_while(|line| line.ok()).filter_map(|line| serde_json::from_str(&line).ok()) {
                heard(Some(told));
            }
            heard(None);
        });
        let mut this = Self { process, socket };
        this.write(&begin);
        Ok(this)
    }

    pub fn tell(&mut self, what: Ask) {
        self.write(&what);
    }

    /// If it is not there any more, its thread says so.
    fn write(&mut self, what: &impl Serialize) {
        let mut line = serde_json::to_vec(what).unwrap_or_default();
        line.push(b'\n');
        _ = self.socket.write_all(&line);
    }

    #[cfg(test)]
    pub fn crash(&mut self) {
        _ = self.process.kill();
    }

    /// What has the cookies in memory ends.
    #[cfg(test)]
    pub fn forget(&mut self) {
        assert!(Command::new("pkill").args(["-KILL", "-P", &self.process.id().to_string(), "WebKitNetwork"]).status().unwrap().success());
    }
}

/// The pictures of a page.
#[derive(Default)]
pub(crate) struct Room {
    file: Option<File>,
    bytes: Vec<u8>,
    pool: Pool,
}

impl Room {
    /// The picture that is ready.
    pub fn take(&mut self, helper: &Helper, shown: Shown, gpu: &Gpu, size: Size) -> Option<Picture> {
        if self.file.is_none() {
            self.file = Some(File::open(format!("/proc/{}/fd/{shown}", helper.process.id())).ok()?);
        }
        self.bytes.resize(size.0 as usize * size.1 as usize * 4, 0);
        self.file.as_ref()?.read_exact_at(&mut self.bytes, 0).ok()?;
        let canvas = self.pool.canvas(gpu, size, false).ok()?;
        gpu.fill(&canvas.picture.view, &self.bytes, size.0 * 4);
        // Otherwise they pile up in memory until somebody else has something to draw.
        gpu.queue().submit([]);
        Some(canvas.picture)
    }
}
