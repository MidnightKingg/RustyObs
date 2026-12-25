//! H.264, by the graphics card, or by Windows on the processor where it cannot.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusty_core::project::Size;
use rusty_core::{Packet, PICTURE_CLOCK, VideoFormat, nal_units};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, IUnknown, IUnknownImpl, Interface, Ref, Result, implement};

use crate::clock::SECOND;
use crate::compose::Nv12;
use crate::gpu::Gpu;
use crate::{media, say};

/// How many pictures may wait for the encoder before one is left out.
const WAITING: usize = 6;
/// How long it may say nothing at the end.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Quality {
    /// The same number of bits every second, as platforms want it.
    Steady(u32),
    /// As many as the picture needs, from 0 to 100.
    Picture(u32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub size: Size,
    pub fps: u32,
    pub quality: Quality,
}

pub enum Out {
    /// Comes once, before the first packet.
    Format(VideoFormat),
    Packet(Packet),
    /// Nothing comes any more.
    Failed(String),
}

enum Job {
    Picture(Arc<Nv12>, i64),
    Wants,
    Has,
    Drained,
    Failed(Error),
    End,
}

/// Encodes on a thread of its own. Dropped, it finishes what it was given.
pub struct Encoder {
    jobs: Sender<Job>,
    waiting: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
    pub name: String,
}

impl Encoder {
    pub fn start(gpu: &Gpu, settings: Settings, out: impl FnMut(Out) + Send + 'static) -> Result<Self> {
        media::start()?;
        Self::with(gpu, settings, encoders()?, out)
    }

    /// With the first of `encoders` that takes the job.
    fn with(gpu: &Gpu, settings: Settings, encoders: Vec<(IMFActivate, bool)>, mut out: impl FnMut(Out) + Send + 'static) -> Result<Self> {
        let (jobs, todo) = channel();
        let mut last = Error::new(E_FAIL, "this computer has no H.264 encoder");
        for (activate, hardware) in encoders {
            match Engine::open(gpu, &activate, hardware, &settings, &jobs) {
                Ok(mut engine) => {
                    let name = media::text(&activate, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default();
                    let waiting = Arc::new(AtomicUsize::new(0));
                    let left = waiting.clone();
                    let worker = thread::spawn(move || {
                        crate::com();
                        if let Err(e) = engine.run(&todo, &left, &mut out) {
                            // From now on nobody takes pictures: all are left out.
                            left.store(WAITING, Ordering::Release);
                            out(Out::Failed(say(&e)));
                        }
                    });
                    return Ok(Self { jobs, waiting, worker: Some(worker), name });
                }
                Err(e) => last = e,
            }
            // What the failed one had to say does not concern the next.
            while todo.try_recv().is_ok() {}
        }
        Err(last)
    }

    /// Returns whether it is taken: the encoder may be too slow. `time`: in Windows' units from the start.
    pub fn give(&self, picture: Arc<Nv12>, time: i64) -> bool {
        if self.waiting.load(Ordering::Acquire) >= WAITING {
            return false;
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        self.jobs.send(Job::Picture(picture, time)).is_ok()
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        _ = self.jobs.send(Job::End);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

/// Those of the graphics cards first, then that of Windows.
fn encoders() -> Result<Vec<(IMFActivate, bool)>> {
    let from = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let to = MFT_REGISTER_TYPE_INFO { guidSubtype: MFVideoFormat_H264, ..from };
    let mut all = Vec::new();
    for (flags, hardware) in [(MFT_ENUM_FLAG_HARDWARE, true), (MFT_ENUM_FLAG_SYNCMFT, false)] {
        let list = media::listed(|list, count| unsafe { MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags | MFT_ENUM_FLAG_SORTANDFILTER, Some(&from), Some(&to), list, count) })?;
        all.extend(list.into_iter().map(|a| (a, hardware)));
    }
    Ok(all)
}

/// Hears from an encoder of a graphics card when it wants a picture or has a packet.
#[implement(IMFAsyncCallback)]
struct Hear {
    events: IMFMediaEventGenerator,
    tell: Mutex<Sender<Job>>,
}

impl IMFAsyncCallback_Impl for Hear_Impl {
    fn GetParameters(&self, _: *mut u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> Result<()> {
        let event = unsafe { self.events.EndGetEvent(result.as_ref())? };
        let (kind, status) = unsafe { (MF_EVENT_TYPE(event.GetType()? as i32), event.GetStatus()?) };
        #[expect(non_upper_case_globals, reason = "Windows' own names")]
        let job = match kind {
            METransformNeedInput => Some(Job::Wants),
            METransformHaveOutput => Some(Job::Has),
            METransformDrainComplete => Some(Job::Drained),
            MEError => Some(Job::Failed(status.into())),
            _ => None,
        };
        if let Some(job) = job {
            _ = self.tell.lock().unwrap().send(job);
        }
        let again: IMFAsyncCallback = self.to_interface();
        unsafe { self.events.BeginGetEvent(&again, None) }
    }
}

/// Keeps a picture until the encoder has let go of the sample it was in.
#[implement(IMFAsyncCallback)]
struct Kept(#[expect(dead_code)] Arc<Nv12>);

impl IMFAsyncCallback_Impl for Kept_Impl {
    fn GetParameters(&self, _: *mut u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, _: Ref<IMFAsyncResult>) -> Result<()> {
        Ok(())
    }
}

struct Engine {
    gpu: Gpu,
    transform: IMFTransform,
    hardware: bool,
    settings: Settings,
    format: Option<VideoFormat>,
    /// The device, for as long as the encoder uses it.
    _manager: Option<IMFDXGIDeviceManager>,
}

unsafe impl Send for Engine {}

impl Engine {
    fn open(gpu: &Gpu, activate: &IMFActivate, hardware: bool, settings: &Settings, tell: &Sender<Job>) -> Result<Self> {
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let mut manager = None;
            if hardware {
                transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                let mut token = 0;
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                let manager = manager.as_ref().ok_or_else(Error::empty)?;
                manager.ResetDevice(gpu.device(), token)?;
                transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            }
            let rate = settle(&transform.cast()?, settings)?;
            let kind = |what: &GUID| -> Result<IMFMediaType> {
                let kind = MFCreateMediaType()?;
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                kind.SetGUID(&MF_MT_SUBTYPE, what)?;
                kind.SetUINT64(&MF_MT_FRAME_SIZE, media::pair(settings.size.0, settings.size.1))?;
                kind.SetUINT64(&MF_MT_FRAME_RATE, media::pair(settings.fps, 1))?;
                kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, media::pair(1, 1))?;
                kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(kind)
            };
            let out = kind(&MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            transform.SetOutputType(0, &out, 0)?;
            transform.SetInputType(0, &kind(&MFVideoFormat_NV12)?, 0)?;
            if hardware {
                let events: IMFMediaEventGenerator = transform.cast()?;
                let hear: IMFAsyncCallback = Hear { events: events.clone(), tell: Mutex::new(tell.clone()) }.into();
                events.BeginGetEvent(&hear, None)?;
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { gpu: gpu.clone(), transform, hardware, settings: *settings, format: None, _manager: manager })
        }
    }

    fn run(&mut self, todo: &Receiver<Job>, waiting: &AtomicUsize, out: &mut impl FnMut(Out)) -> Result<()> {
        let (mut wanted, mut pictures, mut ending) = (0, VecDeque::new(), false);
        while !ending || !pictures.is_empty() {
            // An encoder that wants none of the last pictures is given up.
            let job = if ending { todo.recv_timeout(PATIENCE).map_err(|_| Error::new(E_FAIL, "the encoder does not answer"))? } else { todo.recv().unwrap_or(Job::End) };
            match job {
                Job::Picture(picture, time) if self.hardware => pictures.push_back((picture, time)),
                Job::Picture(picture, time) => {
                    unsafe { self.transform.ProcessInput(0, &self.in_memory(&picture, time)?, 0)? };
                    waiting.fetch_sub(1, Ordering::AcqRel);
                    self.hand_out(out)?;
                }
                Job::Wants => wanted += 1,
                Job::Has => self.hand_out(out)?,
                Job::Failed(e) => return Err(e),
                Job::Drained => {}
                Job::End => ending = true,
            }
            while wanted > 0 && let Some((picture, time)) = pictures.pop_front() {
                unsafe { self.transform.ProcessInput(0, &self.on_the_card(picture, time)?, 0)? };
                waiting.fetch_sub(1, Ordering::AcqRel);
                wanted -= 1;
            }
        }
        unsafe {
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        if !self.hardware {
            return self.hand_out(out);
        }
        while let Ok(job) = todo.recv_timeout(PATIENCE) {
            match job {
                Job::Has => self.hand_out(out)?,
                Job::Failed(e) => return Err(e),
                Job::Drained => break,
                _ => {}
            }
        }
        Ok(())
    }

    fn long(&self) -> i64 {
        SECOND / i64::from(self.settings.fps)
    }

    fn on_the_card(&self, picture: Arc<Nv12>, time: i64) -> Result<IMFSample> {
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &picture.texture, 0, false)?;
            buffer.SetCurrentLength(self.settings.size.0 * self.settings.size.1 * 3 / 2)?;
            let tracked = MFCreateTrackedSample()?;
            let kept: IMFAsyncCallback = Kept(picture).into();
            tracked.SetAllocator(&kept, None::<&IUnknown>)?;
            let sample: IMFSample = tracked.cast()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(self.long())?;
            Ok(sample)
        }
    }

    fn in_memory(&self, picture: &Nv12, time: i64) -> Result<IMFSample> {
        let (wide, high) = (self.settings.size.0 as usize, self.settings.size.1 as usize);
        let bytes: Vec<u8> = self.gpu.read_texture(&picture.texture, |data, pitch, _| data.chunks(pitch).take(high * 3 / 2).flat_map(|row| &row[..wide]).copied().collect())?;
        media::sample(&bytes, time, self.long())
    }

    /// Hands out all packets there are.
    fn hand_out(&mut self, out: &mut impl FnMut(Out)) -> Result<()> {
        while let Some(sample) = media::output(&self.transform)? {
            let time = unsafe { sample.GetSampleTime()? };
            let mut data = Vec::new();
            let mut key = false;
            let (mut sps, mut pps) = (None, None);
            media::with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| {
                data.reserve(bytes.len() + 16);
                for unit in nal_units(bytes) {
                    match unit.first().map(|b| b & 31) {
                        Some(7) => sps = Some(unit.to_vec()),
                        Some(8) => pps = Some(unit.to_vec()),
                        // Where a picture begins: files and streams say so themselves.
                        Some(9) | None => {}
                        Some(kind) => {
                            key |= kind == 5;
                            data.extend((unit.len() as u32).to_be_bytes());
                            data.extend(unit);
                        }
                    }
                }
            })?;
            if let (None, Some(sps), Some(pps)) = (&self.format, sps, pps) {
                let Settings { size: (width, height), fps, quality } = self.settings;
                let bitrate = if let Quality::Steady(bitrate) = quality { bitrate } else { 0 };
                let format = VideoFormat { width, height, fps, sps, pps, bitrate };
                self.format = Some(format.clone());
                out(Out::Format(format));
            }
            if self.format.is_some() && !data.is_empty() {
                // Rounded: times that Windows cut off would be uneven otherwise.
                let time = (time * i64::from(PICTURE_CLOCK) + SECOND / 2) / SECOND;
                out(Out::Packet(Packet { data: data.into(), time, key }));
            }
            // One for each time that an encoder of a graphics card says that it has one.
            if self.hardware {
                break;
            }
        }
        Ok(())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
            _ = unsafe { shutdown.Shutdown() };
        }
    }
}

/// Tells the encoder how to work, and returns about how many bits a second to expect. What it does not
/// know, it leaves out; whether it did as told is seen in what comes.
fn settle(api: &ICodecAPI, settings: &Settings) -> Result<u32> {
    let set = |what: &GUID, value: u32| unsafe { api.SetValue(what, &VARIANT::from(value)) };
    // A key picture every two seconds: platforms cut the stream there.
    _ = set(&CODECAPI_AVEncMPVGOPSize, settings.fps * 2);
    _ = set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);
    let pixels = f64::from(settings.size.0) * f64::from(settings.size.1) * f64::from(settings.fps);
    match settings.quality {
        Quality::Steady(rate) => {
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32)?;
            set(&CODECAPI_AVEncCommonMeanBitRate, rate)?;
            // No more than a second's worth at once.
            _ = set(&CODECAPI_AVEncCommonBufferSize, rate);
            Ok(rate)
        }
        Quality::Picture(quality) => {
            let guess = (pixels * 0.16 * f64::from(quality) / 70.0) as u32;
            if set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32).is_ok() && set(&CODECAPI_AVEncCommonQuality, quality).is_ok() {
                return Ok(guess);
            }
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32)?;
            set(&CODECAPI_AVEncCommonMeanBitRate, guess)?;
            Ok(guess)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::Composer;
    use crate::gpu::Picture;

    /// Encodes three seconds of noise, another every fifth picture, and returns the packets.
    fn noise(encoders: Vec<(IMFActivate, bool)>, quality: Quality) -> Result<Vec<Packet>> {
        let (gpu, size) = (Gpu::new().unwrap(), (640, 360));
        let composer = Composer::new(&gpu).unwrap();
        let (tell, told) = channel();
        let encoder = Encoder::with(&gpu, Settings { size, fps: 30, quality }, encoders, move |out| tell.send(out).unwrap())?;
        println!("{} {quality:?}", encoder.name);
        for n in 0..90 {
            let mut seed = n as u32 / 5 + 1;
            let pixels: Vec<u8> = std::iter::repeat_with(|| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).take(64 * 36 * 4).collect();
            let (small, large) = (Picture::from_pixels(&gpu, (64, 36), &pixels, true).unwrap(), gpu.canvas(size).unwrap());
            composer.scale(&small, &large).unwrap();
            let picture = Arc::new(Nv12::new(&gpu, size).unwrap());
            composer.convert(&large.picture, &picture).unwrap();
            while !encoder.give(picture.clone(), n * SECOND / 30) {
                thread::sleep(Duration::from_millis(1));
            }
            if n == 60 {
                assert!(Arc::strong_count(&picture) <= 3, "the encoder keeps no more of a picture than it has to");
            }
        }
        drop(encoder);
        Ok(told.iter().filter_map(|out| match out {
            Out::Packet(packet) => Some(packet),
            Out::Format(format) => {
                assert_eq!((format.sps[0] & 31, format.pps[0] & 31, format.sps[1]), (7, 8, 100), "the high profile");
                None
            }
            Out::Failed(e) => panic!("{e}"),
        }).collect())
    }

    #[test]
    fn every_encoder_keeps_to_its_rate_and_its_key_pictures() {
        media::start().unwrap();
        let all = encoders().unwrap();
        assert!(all.iter().any(|(_, hardware)| !hardware), "Windows always has one");
        for one in all {
            let hardware = one.1;
            let packets = match noise(vec![one], Quality::Steady(2_000_000)) {
                Ok(packets) => packets,
                // That of a second graphics card does not take pictures from the first.
                Err(_) if hardware => continue,
                Err(e) => panic!("{e}"),
            };
            assert_eq!(packets.len(), 90);
            let keys: Vec<i64> = packets.iter().filter(|p| p.key).map(|p| p.time / 3000).collect();
            assert_eq!(keys, [0, 60], "one every two seconds");
            let bits = packets.iter().map(|p| p.data.len() * 8).sum::<usize>() / 3;
            println!("hardware: {hardware}, {bits} bits a second");
            assert!((1_200_000..2_600_000).contains(&bits), "{bits}");
        }
    }

    #[test]
    fn a_better_picture_takes_more() {
        media::start().unwrap();
        let [low, high] = [30, 85].map(|q| noise(encoders().unwrap(), Quality::Picture(q)).unwrap().iter().map(|p| p.data.len()).sum::<usize>());
        println!("{low} and {high} bytes");
        assert!(high > low * 3 / 2, "{low} and {high}");
    }
}
