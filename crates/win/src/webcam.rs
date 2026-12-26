//! Webcams and capture cards, through Media Foundation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use umbercast_core::project::Mode;
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_BUSY, ERROR_NOT_FOUND, ERROR_SHARING_VIOLATION};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{Error, Result};

use crate::gpu::{Gpu, Picture};
use crate::{com, media, say};

const FIRST: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

#[derive(Clone, Debug)]
pub struct Device {
    /// Stays the same when it is plugged in again.
    pub id: String,
    pub name: String,
}

fn found() -> Result<Vec<IMFActivate>> {
    media::start()?;
    unsafe {
        let mut wanted = None;
        MFCreateAttributes(&mut wanted, 1)?;
        let wanted = wanted.ok_or_else(Error::empty)?;
        wanted.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        media::listed(|list, count| MFEnumDeviceSources(&wanted, list, count))
    }
}

fn id(device: &IMFActivate) -> Option<String> {
    media::text(device, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)
}

pub fn devices() -> Vec<Device> {
    let name = |d: &IMFActivate| media::text(d, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME);
    found().unwrap_or_default().iter().filter_map(|d| Some(Device { id: id(d)?, name: name(d)? })).collect()
}

/// The camera that other programs call by its name and its place on the computer. They end that place with a
/// number of their own.
pub fn called(what: &str) -> Option<String> {
    let what = what.to_lowercase();
    let place = |id: &str| id.to_lowercase().rsplit_once("#{").map(|(place, _)| place.to_owned());
    devices().into_iter().map(|d| d.id).find(|id| place(id).is_some_and(|place| what.contains(&place)))
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<Picture>>,
    #[cfg(test)]
    count: std::sync::atomic::AtomicU32,
    trouble: Mutex<Option<String>>,
    modes: Mutex<Vec<Mode>>,
}

/// Films until it is dropped. If the camera goes away, waits until it is back.
pub struct Webcam(Arc<Shared>);

impl Webcam {
    /// `device`: its id, or nothing for the first. `wanted`: nothing for the best it has.
    pub fn start(gpu: &Gpu, device: String, wanted: Option<Mode>) -> Self {
        let shared = Arc::new(Shared::default());
        let (mine, gpu) = (shared.clone(), gpu.clone());
        thread::spawn(move || {
            com();
            while !mine.stop.load(Ordering::Relaxed) {
                let ended = mine.open(&device, wanted).and_then(|reader| mine.film(&gpu, &reader));
                *mine.latest.lock().unwrap() = None;
                *mine.trouble.lock().unwrap() = ended.err().map(|e| plain(&e));
                if !mine.stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(700));
                }
            }
        });
        Self(shared)
    }

    pub fn picture(&self) -> Option<Picture> {
        self.0.latest.lock().unwrap().clone()
    }

    /// Why there is no picture, if so.
    pub fn trouble(&self) -> Option<String> {
        self.0.trouble.lock().unwrap().clone()
    }

    /// What it can give, the largest first. It is known once the camera is open.
    pub fn modes(&self) -> Vec<Mode> {
        self.0.modes.lock().unwrap().clone()
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // Not waited for: a camera that hangs would hold up everything.
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

/// What is wrong with a camera, and what helps. Windows itself only has a word for programmers.
fn plain(e: &Error) -> String {
    let busy = [MF_E_HW_MFT_FAILED_START_STREAMING, MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED, ERROR_SHARING_VIOLATION.to_hresult(), ERROR_BUSY.to_hresult()];
    match e.code() {
        E_ACCESSDENIED => "Windows does not let programs use the camera. Allow it in the settings of Windows: Privacy & security, Camera.".into(),
        code if busy.contains(&code) => "The camera does not start. Close other programs that use it, or plug it in again.".into(),
        _ => say(e),
    }
}

fn mode(kind: &IMFMediaType) -> Option<Mode> {
    let (size, rate) = unsafe { (kind.GetUINT64(&MF_MT_FRAME_SIZE).ok()?, kind.GetUINT64(&MF_MT_FRAME_RATE).ok()?) };
    let (over, under) = media::unpair(rate);
    let under = under.max(1);
    // Such as 30000 of them in 1001 seconds.
    Some(Mode { size: media::unpair(size), fps: over.saturating_add(under / 2) / under })
}

/// Has the reader decode and turn into colours whatever comes.
fn converting() -> Result<IMFAttributes> {
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        Ok(attributes)
    }
}

impl Shared {
    fn open(&self, device: &str, wanted: Option<Mode>) -> Result<IMFSourceReader> {
        let missing = |why| Error::new(ERROR_NOT_FOUND.to_hresult(), why);
        let mut all = found()?.into_iter().peekable();
        all.peek().ok_or_else(|| missing("No camera is connected to this computer"))?;
        let camera = if device.is_empty() { all.next() } else { all.find(|d| id(d).as_deref() == Some(device)) };
        let camera = camera.ok_or_else(|| missing("This camera is not connected"))?;
        unsafe {
            let source: IMFMediaSource = camera.ActivateObject()?;
            let reader = MFCreateSourceReaderFromMediaSource(&source, &converting()?)?;
            let (mut modes, kinds): (Vec<_>, Vec<_>) = (0..).map_while(|n| reader.GetNativeMediaType(FIRST, n).ok()).filter_map(|kind| Some((mode(&kind)?, kind))).unzip();
            if let Some(best) = Mode::choose(&modes, wanted) {
                reader.SetCurrentMediaType(FIRST, None, &kinds[best])?;
            }
            modes.sort_by_key(|m| std::cmp::Reverse((m.size.0 * m.size.1, m.size.0, m.fps)));
            modes.dedup();
            *self.modes.lock().unwrap() = modes;
            Ok(reader)
        }
    }

    /// Until it should stop, or the pictures end.
    fn film(&self, gpu: &Gpu, reader: &IMFSourceReader) -> Result<()> {
        unsafe {
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(FIRST, None, &wanted)?;
            while !self.stop.load(Ordering::Relaxed) {
                let (mut flags, mut sample) = (0, None);
                reader.ReadSample(FIRST, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                    return Err(Error::new(ERROR_NOT_FOUND.to_hresult(), "the camera stopped"));
                }
                if let Some(sample) = sample {
                    self.keep(gpu, &reader.GetCurrentMediaType(FIRST)?, &sample)?;
                    *self.trouble.lock().unwrap() = None;
                }
            }
        }
        Ok(())
    }

    fn keep(&self, gpu: &Gpu, kind: &IMFMediaType, sample: &IMFSample) -> Result<()> {
        unsafe {
            // shortcut: through the processor's memory. Read onto the graphics card (D3D manager) once 4K or
            // several webcams at once cost too much.
            let Some((size, pixels)) = media::pixels(kind, sample)? else { return Ok(()) };
            let mut latest = self.latest.lock().unwrap();
            match &*latest {
                Some(picture) if picture.size == size => gpu.context().UpdateSubresource(&picture.texture, 0, None, pixels.as_ptr().cast(), size.0 * 4, 0),
                _ => *latest = Some(Picture::from_pixels(gpu, size, &pixels, true)?),
            }
            #[cfg(test)]
            self.count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aac::Aac;
    use crate::clock::SECOND;
    use crate::compose::{Composer, Fill, Nv12};
    use crate::encode::{Encoder, Out, Settings};
    use umbercast_core::Quality;
    use umbercast_core::geometry::{Rect, Turned};
    use umbercast_core::mp4::{Mp4, Track};
    use umbercast_core::Packet;
    use std::sync::mpsc::channel;
    use windows::core::HSTRING;

    /// A film of two seconds, whose upper half is red and whose lower half is blue.
    fn film(gpu: &Gpu, file: &std::path::Path, quality: Quality) -> Vec<Packet> {
        let size = (640, 360);
        let composer = Composer::new(gpu).unwrap();
        let canvas = gpu.canvas(size).unwrap();
        let half = |y| Turned { rect: Rect::new(0.0, y, 640.0, 180.0), degrees: 0.0 };
        composer.paint(&canvas, size, [(Fill::Color([220, 20, 20]), half(0.0), 1.0), (Fill::Color([20, 20, 220]), half(180.0), 1.0)].into_iter()).unwrap();
        let (tell, told) = channel();
        let encoder = Encoder::start(gpu, Settings { size, fps: 30, quality, key: 2, ..Settings::default() }, move |out| tell.send(out).unwrap()).unwrap();
        println!("encoded by {}", encoder.name);
        for n in 0..60 {
            let picture = Arc::new(Nv12::new(gpu, size).unwrap());
            composer.convert(&canvas.picture, &picture).unwrap();
            while !encoder.give(picture.clone(), n * SECOND / 30) {
                thread::sleep(Duration::from_millis(2));
            }
        }
        drop(encoder);
        let (mut format, mut packets) = (None, Vec::new());
        for out in told {
            match out {
                Out::Format(f) => format = Some(f),
                Out::Packet(p) => packets.push(p),
                Out::Failed(e) => panic!("{e}"),
            }
        }
        let mut aac = Aac::new(128_000).unwrap();
        let mut mp4 = Mp4::new(std::fs::File::create(file).unwrap(), vec![Track::Video(format.unwrap()), Track::Audio(aac.format())]).unwrap();
        for packet in &packets {
            mp4.push(0, packet.clone()).unwrap();
        }
        for _ in 0..200 {
            aac.encode(&[[0.0; 2]; 480]).unwrap().into_iter().for_each(|p| mp4.push(1, p).unwrap());
        }
        mp4.finish().unwrap();
        packets
    }

    #[test]
    fn a_camera_says_what_it_can_and_what_is_wrong() {
        let kind = |over, under| unsafe {
            let kind = MFCreateMediaType().unwrap();
            kind.SetUINT64(&MF_MT_FRAME_SIZE, media::pair(1920, 1080)).unwrap();
            kind.SetUINT64(&MF_MT_FRAME_RATE, media::pair(over, under)).unwrap();
            mode(&kind)
        };
        media::start().unwrap();
        for (over, under, fps) in [(30, 1, 30), (30_000, 1001, 30), (60_000, 1001, 60), (10_000_000, 333_333, 30), (15, 2, 8), (5, 0, 5)] {
            assert_eq!(kind(over, under), Some(Mode { size: (1920, 1080), fps }));
        }
        assert_eq!(mode(&unsafe { MFCreateMediaType() }.unwrap()), None);
        let of = |code| plain(&Error::from_hresult(code));
        assert!(of(E_ACCESSDENIED).contains("Privacy & security"));
        assert!(of(MF_E_HW_MFT_FAILED_START_STREAMING).contains("other programs") && of(ERROR_BUSY.to_hresult()).contains("other programs"));
        assert_eq!(plain(&Error::new(ERROR_NOT_FOUND.to_hresult(), "the camera stopped")), "the camera stopped");
    }

    #[test]
    fn what_was_encoded_and_written_is_read_again() {
        let gpu = Gpu::new().unwrap();
        let file = std::env::temp_dir().join(format!("umbercast-win-film-{}.mp4", std::process::id()));
        let packets = film(&gpu, &file, Quality::Picture(70));
        assert_eq!(packets.len(), 60);
        assert!(packets.iter().zip(0..).all(|(p, n)| p.time == n * 3000 && p.key == (n == 0)));
        // Read back as a camera is: it goes through the same decoding and turning into colours.
        media::start().unwrap();
        let reader = unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(file.as_path()), &converting().unwrap()).unwrap() };
        let shared = Shared::default();
        assert_eq!(say(&shared.film(&gpu, &reader).unwrap_err()), "the camera stopped");
        assert_eq!(shared.count.load(Ordering::Relaxed), 60);
        let picture = shared.latest.lock().unwrap().clone().unwrap();
        assert_eq!(picture.size, (640, 360));
        let canvas = gpu.canvas(picture.size).unwrap();
        Composer::new(&gpu).unwrap().scale(&picture, &canvas).unwrap();
        let pixels = gpu.read(&canvas).unwrap();
        let near = |y: usize, bgr: [u8; 3]| (0..3).all(|n| pixels[(y * 640 + 320) * 4 + n].abs_diff(bgr[n]) < 12);
        assert!(near(60, [20, 20, 220]) && near(300, [220, 20, 20]), "{:?} {:?}", &pixels[(60 * 640 + 320) * 4..][..4], &pixels[(300 * 640 + 320) * 4..][..4]);
        drop(reader);
        std::fs::remove_file(file).unwrap();
    }
}
