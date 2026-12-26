//! Cameras as the kernel has them, those that give pictures and those that take them:
//! <https://docs.kernel.org/userspace-api/media/v4l/v4l2.html>

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// What can be asked. How long the question is, is a part of its number.
pub const ABOUT: u32 = 0x8068_5600;
pub const KINDS: u32 = 0xC040_5602;
pub const SET: u32 = 0xC0D0_5605;
pub const TRY: u32 = 0xC0D0_5640;
pub const PACE: u32 = 0xC0CC_5616;
pub const ON: u32 = 0x4004_5612;
pub const SIZES: u32 = 0xC02C_564A;
pub const RATES: u32 = 0xC034_564B;

/// What a camera is there for.
pub const GIVES: u32 = 1;
pub const TAKES: u32 = 2;

/// Asks a camera something. Question and answer are the numbers of the structure that belongs to it.
pub fn ask<const N: usize>(camera: &File, what: u32, about: &mut [u32; N]) -> io::Result<()> {
    assert_eq!((what >> 16 & 0x3FFF) as usize, N * 4, "the kernel writes as much as this says");
    if unsafe { libc::ioctl(camera.as_raw_fd(), what as _, about.as_mut_ptr()) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn text(words: &[u32]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).take_while(|b| *b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Four letters as the number that a kind of picture has.
pub const fn code(letters: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*letters)
}

pub fn open(file: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(file)
}

/// One of the files that a camera has.
pub struct Node {
    pub file: PathBuf,
    pub name: String,
    pub driver: String,
    /// `GIVES`, `TAKES`, or something else.
    pub can: u32,
}

/// All there are, in their order.
pub fn nodes() -> Vec<Node> {
    let number = |e: fs::DirEntry| e.file_name().to_str()?.strip_prefix("video")?.parse::<u32>().ok();
    let mut all: Vec<u32> = fs::read_dir("/dev").into_iter().flatten().flatten().filter_map(number).collect();
    all.sort_unstable();
    all.into_iter().filter_map(node).collect()
}

fn node(number: u32) -> Option<Node> {
    let file = PathBuf::from(format!("/dev/video{number}"));
    match open(&file) {
        Ok(camera) => {
            let mut about = [0; 26];
            ask(&camera, ABOUT, &mut about).ok()?;
            // What all files of the camera can do together, and what this one can.
            let can = if about[21] >> 31 == 1 { about[22] } else { about[21] };
            Some(Node { file, driver: text(&about[..4]), name: text(&about[4..12]), can })
        }
        // It is there all the same, and whoever chooses it is told why it shows nothing.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let about = |what: &str| fs::read_to_string(format!("/sys/class/video4linux/video{number}/{what}")).map(|t| t.trim().to_owned()).ok();
            Some(Node { file, driver: String::new(), name: about("name")?, can: if about("index")? == "0" { GIVES } else { 0 } })
        }
        Err(_) => None,
    }
}
