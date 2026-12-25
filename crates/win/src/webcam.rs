//! Webcams and capture cards, through Media Foundation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::ERROR_NOT_FOUND;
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

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<Picture>>,
    #[cfg(test)]
    count: std::sync::atomic::AtomicU32,
    trouble: Mutex<Option<String>>,
}

/// Films until it is dropped. If the camera goes away, waits until it is back.
pub struct Webcam(Arc<Shared>);

impl Webcam {
    /// `device`: its id, or nothing for the first.
    pub fn start(gpu: &Gpu, device: String) -> Self {
        let shared = Arc::new(Shared::default());
        let (mine, gpu) = (shared.clone(), gpu.clone());
        thread::spawn(move || {
            com();
            while !mine.stop.load(Ordering::Relaxed) {
                let ended = open(&device).and_then(|reader| mine.film(&gpu, &reader));
                *mine.latest.lock().unwrap() = None;
                *mine.trouble.lock().unwrap() = ended.err().map(|e| say(&e));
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
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // Not waited for: a camera that hangs would hold up everything.
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

fn open(device: &str) -> Result<IMFSourceReader> {
    let mut all = found()?.into_iter();
    let camera = if device.is_empty() { all.next() } else { all.find(|d| id(d).as_deref() == Some(device)) };
    let camera = camera.ok_or_else(|| Error::new(ERROR_NOT_FOUND.to_hresult(), "this camera is not connected"))?;
    unsafe {
        let source: IMFMediaSource = camera.ActivateObject()?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &converting()?)?;
        // The best it has: smooth first, then large, up to 1080p.
        let mut best = None;
        for n in 0.. {
            let Ok(kind) = reader.GetNativeMediaType(FIRST, n) else { break };
            let (Ok(size), Ok(rate)) = (kind.GetUINT64(&MF_MT_FRAME_SIZE), kind.GetUINT64(&MF_MT_FRAME_RATE)) else { continue };
            let ((wide, high), (over, under)) = (media::unpair(size), media::unpair(rate));
            let fps = over / under.max(1);
            let score = (fps >= 24, u64::from(wide.min(1920)) * u64::from(high.min(1080)), high <= 1080, fps.min(60));
            if best.as_ref().is_none_or(|(old, _)| score > *old) {
                best = Some((score, kind));
            }
        }
        if let Some((_, kind)) = best {
            reader.SetCurrentMediaType(FIRST, None, &kind)?;
        }
        Ok(reader)
    }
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
            let whole = media::unpair(kind.GetUINT64(&MF_MT_FRAME_SIZE)?);
            // Decoders work in blocks of 16 pixels, and say how much of the last ones is picture: two
            // offsets, which are zero here, and the size.
            let mut part = [0; 16];
            let size = match kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut part, None) {
                Ok(()) => (u32::from_le_bytes([part[8], part[9], part[10], part[11]]).clamp(1, whole.0), u32::from_le_bytes([part[12], part[13], part[14], part[15]]).clamp(1, whole.1)),
                Err(_) => whole,
            };
            let row = size.0 as usize * 4;
            // Rows from the bottom up have a pitch below zero.
            let pitch = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(whole.0 as i32 * 4, |p| p as i32);
            let long = pitch.unsigned_abs() as usize;
            // shortcut: through the processor's memory. Read onto the graphics card (D3D manager) once 4K or
            // several webcams at once cost too much.
            let pixels = media::with_bytes(&sample.ConvertToContiguousBuffer()?, |bytes| {
                if long < row || bytes.len() < long * whole.1 as usize {
                    return None;
                }
                let rows = bytes.chunks_exact(long).take(whole.1 as usize).map(|r| &r[..row]);
                let high = size.1 as usize;
                Some(if pitch < 0 { rows.rev().take(high).flatten().copied().collect::<Vec<u8>>() } else { rows.take(high).flatten().copied().collect() })
            })?;
            let Some(pixels) = pixels else { return Ok(()) };
            let mut latest = self.latest.lock().unwrap();
            match &*latest {
                Some(picture) if picture.size == size => gpu.context().UpdateSubresource(&picture.texture, 0, None, pixels.as_ptr().cast(), row as u32, 0),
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
    use rusty_core::Quality;
    use rusty_core::geometry::{Rect, Turned};
    use rusty_core::mp4::{Mp4, Track};
    use rusty_core::Packet;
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
    fn what_was_encoded_and_written_is_read_again() {
        let gpu = Gpu::new().unwrap();
        let file = std::env::temp_dir().join(format!("rusty-win-film-{}.mp4", std::process::id()));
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
