//! The memory that Umbercast and the programs that show its camera share. Three pictures are in it by turns: while
//! one is written, the one before it can be read.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::{Error, HSTRING, Result};

pub type Size = (u32, u32);

/// It is there for the programs of this user in this session.
pub const PLACE: &str = if cfg!(test) { "Local\\Umbercast-Camera-Test" } else { "Local\\Umbercast-Camera" };
const PICTURES: u32 = 3;
/// As many bytes as a picture has at most: that of Full HD, as NV12.
const MOST: usize = 1920 * 1080 * 3 / 2;
/// Where the pictures begin.
const FIRST: usize = 4096;
const ALL: usize = FIRST + PICTURES as usize * MOST;
/// After so many thousandths of a second without a picture, nobody is there any more.
const GONE: u64 = 2000;
const VERSION: u32 = 1;

#[repr(C)]
struct Head {
    version: AtomicU32,
    /// The program that writes, by its number.
    owner: AtomicU32,
    /// When it last did, in thousandths of a second since Windows started.
    time: AtomicU64,
    /// Pictures a second.
    fps: AtomicU32,
    /// The number of the last picture; 0 for none.
    newest: AtomicU32,
    pictures: [Entry; PICTURES as usize],
}

#[repr(C)]
struct Entry {
    /// Which picture this is; 0 while it is written.
    number: AtomicU32,
    width: AtomicU32,
    height: AtomicU32,
}

/// Whether a picture can have this size: even, and not more than there is room for.
pub fn fits((w, h): Size) -> bool {
    let side = |n: u32| (16..=1920).contains(&n) && n.is_multiple_of(2);
    side(w) && side(h) && bytes((w, h)) <= MOST
}

fn bytes((w, h): Size) -> usize {
    w as usize * h as usize * 3 / 2
}

/// The largest size of this shape that a picture can have.
pub fn fitted((w, h): Size) -> Size {
    let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let scale = (1920.0 / w.max(h)).min((1920.0 * 1080.0 / (w * h)).sqrt()).min(1.0);
    // A hair more: 1080 rows could be 1079.99.
    let even = |side: f64| ((side * scale + 0.01) as u32 / 2 * 2).clamp(16, 1920);
    (even(w), even(h))
}

struct Memory {
    handle: HANDLE,
    at: MEMORY_MAPPED_VIEW_ADDRESS,
}

// It is only reached through what is shared between programs anyway.
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe {
            _ = UnmapViewOfFile(self.at);
            _ = CloseHandle(self.handle);
        }
    }
}

impl Memory {
    /// Another program can have taken the name for something smaller: then this fails, and nothing is read.
    fn map(handle: HANDLE, write: bool) -> Result<Self> {
        let at = unsafe { MapViewOfFile(handle, if write { FILE_MAP_WRITE } else { FILE_MAP_READ }, 0, 0, ALL) };
        if at.Value.is_null() {
            let why = Error::from_thread();
            _ = unsafe { CloseHandle(handle) };
            return Err(why);
        }
        Ok(Self { handle, at })
    }

    fn head(&self) -> &Head {
        // As large as `ALL`, or it would not be there; and each number in it can be read at any time.
        unsafe { &*self.at.Value.cast::<Head>() }
    }

    fn picture(&self, number: u32) -> (&Entry, *mut u8) {
        let slot = (number % PICTURES) as usize;
        (&self.head().pictures[slot], unsafe { self.at.Value.cast::<u8>().add(FIRST + slot * MOST) })
    }
}

/// Umbercast's side.
pub struct Writer(Memory);

impl Writer {
    /// `place` is `PLACE`, except in tests.
    pub fn start(place: &str) -> Result<Self> {
        let handle = unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, ALL as u32, &HSTRING::from(place))? };
        let this = Self(Memory::map(handle, true)?);
        let (head, me) = (this.0.head(), std::process::id());
        let taken = head.owner.load(Ordering::Acquire) != me && head.owner.load(Ordering::Acquire) != 0 && is_fresh(head);
        if taken {
            return Err(Error::new(E_ACCESSDENIED, "Another Umbercast has the virtual camera."));
        }
        head.owner.store(me, Ordering::Release);
        head.version.store(VERSION, Ordering::Release);
        Ok(this)
    }

    /// Hands on a picture as NV12, if it has as many bytes as one of this size.
    pub fn give(&self, size: Size, fps: u32, picture: &[u8]) {
        if !fits(size) || picture.len() != bytes(size) {
            return;
        }
        let head = self.0.head();
        let number = head.newest.load(Ordering::Relaxed).wrapping_add(1).max(1);
        let (entry, to) = self.0.picture(number);
        entry.number.store(0, Ordering::Relaxed);
        fence(Ordering::SeqCst);
        unsafe { picture.as_ptr().copy_to_nonoverlapping(to, picture.len()) };
        entry.width.store(size.0, Ordering::Relaxed);
        entry.height.store(size.1, Ordering::Relaxed);
        entry.number.store(number, Ordering::Release);
        head.fps.store(fps, Ordering::Relaxed);
        head.time.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
        head.newest.store(number, Ordering::Release);
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let head = self.0.head();
        head.newest.store(0, Ordering::Release);
        head.time.store(0, Ordering::Release);
        head.owner.store(0, Ordering::Release);
    }
}

fn is_fresh(head: &Head) -> bool {
    unsafe { GetTickCount64() }.wrapping_sub(head.time.load(Ordering::Acquire)) < GONE
}

/// The side of a program that shows the camera.
pub struct Reader {
    place: HSTRING,
    memory: Option<Memory>,
}

impl Reader {
    pub fn new(place: &str) -> Self {
        Self { place: place.into(), memory: None }
    }

    /// The memory, if Umbercast is there. It is let go of when Umbercast is not.
    fn memory(&mut self) -> Option<&Memory> {
        if self.memory.is_none() {
            let handle = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, &self.place) }.ok()?;
            self.memory = Memory::map(handle, false).ok();
        }
        if !self.memory.as_ref().is_some_and(|m| m.head().version.load(Ordering::Acquire) == VERSION && m.head().newest.load(Ordering::Acquire) != 0 && is_fresh(m.head())) {
            self.memory = None;
        }
        self.memory.as_ref()
    }

    /// How large the pictures are, and how many there are a second.
    pub fn like(&mut self) -> Option<(Size, u32)> {
        let memory = self.memory()?;
        let entry = memory.picture(memory.head().newest.load(Ordering::Acquire)).0;
        let size = (entry.width.load(Ordering::Relaxed), entry.height.load(Ordering::Relaxed));
        fits(size).then(|| (size, memory.head().fps.load(Ordering::Relaxed).clamp(1, 60)))
    }

    /// Puts the last picture in `out` and says how large it is.
    pub fn read(&mut self, out: &mut Vec<u8>) -> Option<Size> {
        let memory = self.memory()?;
        // It is only written over while it is read if that takes as long as two more pictures.
        for _ in 0..PICTURES {
            let number = memory.head().newest.load(Ordering::Acquire);
            let (entry, from) = memory.picture(number);
            let size = (entry.width.load(Ordering::Relaxed), entry.height.load(Ordering::Relaxed));
            if number == 0 || !fits(size) || entry.number.load(Ordering::Acquire) != number {
                continue;
            }
            out.resize(bytes(size), 0);
            unsafe { from.cast::<c_void>().copy_to_nonoverlapping(out.as_mut_ptr().cast(), out.len()) };
            fence(Ordering::SeqCst);
            if entry.number.load(Ordering::Acquire) == number {
                return Some(size);
            }
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// There is one camera: these take turns.
    pub static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn a_size_is_made_to_fit_in_its_shape() {
        for (is, to) in [((1920, 1080), (1920, 1080)), ((3840, 2160), (1920, 1080)), ((2560, 1440), (1920, 1080)), ((1080, 1920), (1080, 1920)), ((1280, 721), (1280, 720)), ((3, 3), (16, 16))] {
            assert_eq!(fitted(is), to, "{is:?}");
        }
        for w in (1..9000).step_by(37) {
            assert!((1..9000).step_by(41).all(|h| fits(fitted((w, h)))), "{w}");
        }
        assert!(!fits((1920, 1082)) && !fits((1921, 1080)) && !fits((0, 0)) && !fits((u32::MAX, 2)));
    }

    #[test]
    fn a_picture_is_read_whole_or_not_at_all() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (mut reader, mut out) = (Reader::new(PLACE), Vec::new());
        assert_eq!(reader.read(&mut out), None, "nobody is there");
        let writer = Writer::start(PLACE).unwrap();
        assert_eq!(reader.read(&mut out), None, "there is no picture yet");
        std::thread::scope(|s| {
            let work = s.spawn(|| {
                for n in 1..=300u32 {
                    let size = if n.is_multiple_of(2) { (640, 360) } else { (1280, 720) };
                    writer.give(size, 60, &vec![n as u8; bytes(size)]);
                }
            });
            let mut seen = 0;
            while !work.is_finished() || seen == 0 {
                if let Some(size) = reader.read(&mut out) {
                    assert_eq!(out.len(), bytes(size));
                    assert!(out.iter().all(|b| *b == out[0]), "two pictures in one");
                    seen += 1;
                }
            }
        });
        assert_eq!(reader.like(), Some(((640, 360), 60)));
        // What does not fit is no picture.
        writer.give((640, 360), 30, &[1; 100]);
        writer.give((4000, 2000), 30, &[1; 12_000_000]);
        assert_eq!(reader.like(), Some(((640, 360), 60)));
        drop(writer);
        assert!(reader.read(&mut out).is_none() && reader.like().is_none() && reader.memory.is_none());
    }

    #[test]
    fn the_name_can_be_taken_by_something_smaller() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let other = unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, 64, &HSTRING::from(PLACE)) }.unwrap();
        assert!(Writer::start(PLACE).is_err() && Reader::new(PLACE).like().is_none());
        _ = unsafe { CloseHandle(other) };
        drop(Writer::start(PLACE).unwrap());
    }
}
