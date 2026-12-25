//! Encoders for H.264, HEVC and AV1: those of the graphics cards, and that of Windows on the processor.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusty_core::project::Size;
use rusty_core::{Codec, Effort, PICTURE_CLOCK, Packet, VideoFormat, video};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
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

impl Default for Quality {
    fn default() -> Self {
        Self::Picture(65)
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Settings {
    pub codec: Codec,
    /// The name of the encoder that is wanted; empty for the best one there is.
    pub by: String,
    pub size: Size,
    pub fps: u32,
    pub quality: Quality,
    /// Seconds from one key picture to the next. Platforms cut the stream there, and want 2.
    pub key: u32,
    pub effort: Effort,
}

pub enum Out {
    /// Comes once, before the first packet.
    Format(VideoFormat),
    Packet(Packet),
    /// Nothing comes any more.
    Failed(String),
}

/// An encoder that this computer has.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Maker {
    pub codec: Codec,
    /// What Windows calls it. It stays the same.
    pub name: String,
    pub hardware: bool,
}

impl Maker {
    /// As people know it.
    pub fn label(&self) -> String {
        let has = |part: &str| self.name.to_lowercase().contains(part);
        let by = if !self.hardware {
            "Software"
        } else if has("nvidia") {
            "NVIDIA NVENC"
        } else if has("amd") {
            "AMD HW"
        } else if has("intel") {
            "Intel QuickSync"
        } else {
            &self.name
        };
        format!("{by} {}", self.codec.name())
    }
}

/// All encoders there are. Windows takes a moment to find them.
pub fn makers() -> Result<Vec<Maker>> {
    media::start()?;
    let mut all = Vec::new();
    for codec in Codec::ALL {
        for (activate, hardware) in encoders(codec)? {
            let name = media::text(&activate, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default();
            let new = Maker { codec, name, hardware };
            // One for each display that a graphics card has.
            if !all.contains(&new) {
                all.push(new);
            }
        }
    }
    Ok(all)
}

enum Job {
    Picture(Arc<Nv12>, i64),
    Key,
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
        let mut all = encoders(settings.codec)?;
        // One that is gone, as after a change of the graphics card, is replaced by the best there is.
        let named = |a: &IMFActivate| media::text(a, &MFT_FRIENDLY_NAME_Attribute).is_some_and(|name| name == settings.by);
        if all.iter().any(|(a, _)| named(a)) {
            all.retain(|(a, _)| named(a));
        }
        Self::with(gpu, settings, all, out)
    }

    /// With the first of `encoders` that takes the job.
    fn with(gpu: &Gpu, settings: Settings, encoders: Vec<(IMFActivate, bool)>, mut out: impl FnMut(Out) + Send + 'static) -> Result<Self> {
        let (jobs, todo) = channel();
        let mut last = Error::new(E_FAIL, format!("this computer has no encoder for {}", settings.codec.name()));
        // The card that draws the pictures comes first: nothing has to be copied for it.
        let ways = [Way::Card, Way::OtherCard, Way::Processor];
        let all = ways.into_iter().flat_map(|way| encoders.iter().filter(move |(_, hardware)| *hardware == (way != Way::Processor)).map(move |(activate, _)| (activate, way)));
        for (activate, way) in all {
            match Engine::open(gpu, activate, way, &settings, &jobs) {
                Ok(mut engine) => {
                    let name = media::text(activate, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default();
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
            _ = unsafe { activate.ShutdownObject() };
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

    /// The next picture needs no other: somebody begins with it. Not every encoder can.
    pub fn key(&self) {
        _ = self.jobs.send(Job::Key);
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

/// Those of the graphics cards, and that of Windows.
fn encoders(codec: Codec) -> Result<Vec<(IMFActivate, bool)>> {
    let from = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let to = MFT_REGISTER_TYPE_INFO { guidSubtype: subtype(codec), ..from };
    let mut all = Vec::new();
    for (flags, hardware) in [(MFT_ENUM_FLAG_HARDWARE, true), (MFT_ENUM_FLAG_SYNCMFT, false)] {
        let list = media::listed(|list, count| unsafe { MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags | MFT_ENUM_FLAG_SORTANDFILTER, Some(&from), Some(&to), list, count) })?;
        all.extend(list.into_iter().map(|a| (a, hardware)));
    }
    Ok(all)
}

fn subtype(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
        Codec::Av1 => MFVideoFormat_AV1,
    }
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

/// How an encoder gets its pictures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// As they are, on the same graphics card.
    Card,
    /// On another graphics card: they are copied there.
    OtherCard,
    /// From the memory, one after the other.
    Processor,
}

struct Engine {
    gpu: Gpu,
    /// The other card, if it is on one.
    other: Option<Gpu>,
    transform: IMFTransform,
    way: Way,
    settings: Settings,
    format: Option<VideoFormat>,
    /// The device, for as long as the encoder uses it.
    _manager: Option<IMFDXGIDeviceManager>,
}

unsafe impl Send for Engine {}

impl Engine {
    fn open(gpu: &Gpu, activate: &IMFActivate, way: Way, settings: &Settings, tell: &Sender<Job>) -> Result<Self> {
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let (mut manager, mut other) = (None, None);
            if way != Way::Processor {
                transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            }
            if way == Way::OtherCard {
                // Such as VEN_1002.
                let vendor = media::text(activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute).unwrap_or_default();
                other = Some(Gpu::made_by(u32::from_str_radix(vendor.trim_start_matches("VEN_"), 16).unwrap_or(0))?);
            }
            if way != Way::Processor {
                let mut token = 0;
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                let manager = manager.as_ref().ok_or_else(Error::empty)?;
                manager.ResetDevice(other.as_ref().unwrap_or(gpu).device(), token)?;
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
            let out = kind(&subtype(settings.codec))?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
            let profile = match settings.codec {
                Codec::H264 => eAVEncH264VProfile_High.0,
                Codec::Hevc => eAVEncH265VProfile_Main_420_8.0,
                Codec::Av1 => eAVEncAV1VProfile_Main_420_8.0,
            };
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
            transform.SetOutputType(0, &out, 0)?;
            transform.SetInputType(0, &kind(&MFVideoFormat_NV12)?, 0)?;
            if way != Way::Processor {
                let events: IMFMediaEventGenerator = transform.cast()?;
                let hear: IMFAsyncCallback = Hear { events: events.clone(), tell: Mutex::new(tell.clone()) }.into();
                events.BeginGetEvent(&hear, None)?;
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { gpu: gpu.clone(), other, transform, way, settings: settings.clone(), format: None, _manager: manager })
        }
    }

    fn run(&mut self, todo: &Receiver<Job>, waiting: &AtomicUsize, out: &mut impl FnMut(Out)) -> Result<()> {
        let (mut wanted, mut pictures, mut ending) = (0, VecDeque::new(), false);
        while !ending || !pictures.is_empty() {
            // An encoder that wants none of the last pictures is given up.
            let job = if ending { todo.recv_timeout(PATIENCE).map_err(|_| Error::new(E_FAIL, "the encoder does not answer"))? } else { todo.recv().unwrap_or(Job::End) };
            match job {
                Job::Picture(picture, time) if self.way != Way::Processor => pictures.push_back((picture, time)),
                Job::Picture(picture, time) => {
                    unsafe { self.transform.ProcessInput(0, &self.in_memory(&picture, time)?, 0)? };
                    waiting.fetch_sub(1, Ordering::AcqRel);
                    self.hand_out(out)?;
                }
                Job::Key => _ = unsafe { self.transform.cast::<ICodecAPI>()?.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) },
                Job::Wants => wanted += 1,
                Job::Has => self.hand_out(out)?,
                Job::Failed(e) => return Err(e),
                Job::Drained => {}
                Job::End => ending = true,
            }
            while wanted > 0 && let Some((picture, time)) = pictures.pop_front() {
                let sample = self.on_the_card(picture, time)?;
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
                waiting.fetch_sub(1, Ordering::AcqRel);
                wanted -= 1;
            }
        }
        unsafe {
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        if self.way == Way::Processor {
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
        let copy = match &self.other {
            Some(other) => {
                let bytes = self.bytes(&picture)?;
                // Even numbers, and for the encoder alone.
                Some(other.texture(self.settings.size, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, Some((&bytes, self.settings.size.0)))?)
            }
            None => None,
        };
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, copy.as_ref().unwrap_or(&picture.texture), 0, false)?;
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
        media::sample(&self.bytes(picture)?, time, self.long())
    }

    fn bytes(&self, picture: &Nv12) -> Result<Vec<u8>> {
        let (wide, high) = (self.settings.size.0 as usize, self.settings.size.1 as usize);
        self.gpu.read_texture(&picture.texture, |data, pitch, _| data.chunks(pitch).take(high * 3 / 2).flat_map(|row| &row[..wide]).copied().collect())
    }

    /// Hands out all packets there are.
    fn hand_out(&mut self, out: &mut impl FnMut(Out)) -> Result<()> {
        while let Some(sample) = media::output(&self.transform)? {
            let time = unsafe { sample.GetSampleTime()? };
            let made = media::with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| video::unpack(self.settings.codec, bytes))?;
            if let (None, Some(config)) = (&self.format, made.config) {
                let Settings { codec, size: (width, height), fps, quality, .. } = self.settings;
                let bitrate = if let Quality::Steady(bitrate) = quality { bitrate } else { 0 };
                let format = VideoFormat { codec, width, height, fps, config, bitrate };
                self.format = Some(format.clone());
                out(Out::Format(format));
            }
            if self.format.is_some() && !made.data.is_empty() {
                // Rounded: times that Windows cut off would be uneven otherwise.
                let time = (time * i64::from(PICTURE_CLOCK) + SECOND / 2) / SECOND;
                out(Out::Packet(Packet { data: made.data.into(), time, key: made.key }));
            }
            // One for each time that an encoder of a graphics card says that it has one.
            if self.way != Way::Processor {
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
    _ = set(&CODECAPI_AVEncMPVGOPSize, settings.fps * settings.key.max(1));
    _ = set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);
    match settings.effort {
        Effort::Low => _ = set(&CODECAPI_AVEncCommonQualityVsSpeed, 0),
        Effort::Normal => {}
        Effort::High => _ = set(&CODECAPI_AVEncCommonQualityVsSpeed, 100),
    }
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
    fn noise(codec: Codec, encoders: Vec<(IMFActivate, bool)>, quality: Quality) -> Result<Vec<Packet>> {
        let (gpu, size) = (Gpu::new().unwrap(), (640, 360));
        let composer = Composer::new(&gpu).unwrap();
        let (tell, told) = channel();
        let encoder = Encoder::with(&gpu, Settings { codec, size, fps: 30, quality, key: 2, ..Settings::default() }, encoders, move |out| tell.send(out).unwrap())?;
        println!("{codec:?} {} {quality:?}", encoder.name);
        for n in 0..90 {
            let mut seed = n as u32 / 5 + 1;
            let pixels: Vec<u8> = std::iter::repeat_with(|| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).take(24 * 14 * 4).collect();
            let (small, large) = (Picture::from_pixels(&gpu, (24, 14), &pixels, true).unwrap(), gpu.canvas(size).unwrap());
            composer.scale(&small, &large).unwrap();
            let picture = Arc::new(Nv12::new(&gpu, size).unwrap());
            composer.convert(&large.picture, &picture).unwrap();
            while !encoder.give(picture.clone(), n * SECOND / 30) {
                thread::sleep(Duration::from_millis(1));
            }
            if n == 74 {
                encoder.key();
            }
            if n == 60 {
                assert!(Arc::strong_count(&picture) <= 3, "the encoder keeps no more of a picture than it has to");
            }
        }
        drop(encoder);
        Ok(told.iter().filter_map(|out| match out {
            Out::Packet(packet) => Some(packet),
            Out::Format(format) => {
                println!("{:02X?}", format.config);
                assert!(codec != Codec::H264 || format.config[1] == 100, "the high profile");
                None
            }
            Out::Failed(e) => panic!("{e}"),
        }).collect())
    }

    #[test]
    fn every_encoder_keeps_to_its_rate_and_its_key_pictures() {
        media::start().unwrap();
        println!("{:?}", makers().unwrap().iter().map(Maker::label).collect::<Vec<_>>());
        assert!(encoders(Codec::H264).unwrap().iter().any(|(_, hardware)| !hardware), "Windows always has one");
        for (codec, one) in Codec::ALL.into_iter().flat_map(|c| encoders(c).unwrap().into_iter().map(move |one| (c, one))) {
            let (hardware, name) = (one.1, media::text(&one.0, &MFT_FRIENDLY_NAME_Attribute));
            // Another key picture is asked for in the middle.
            let packets = match noise(codec, vec![one], Quality::Steady(2_000_000)) {
                Ok(packets) => packets,
                Err(e) if hardware => {
                    println!("{codec:?} {name:?}: {e}");
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            assert_eq!(packets.len(), 90);
            let keys: Vec<i64> = packets.iter().filter(|p| p.key).map(|p| p.time / 3000).collect();
            assert!(keys.starts_with(&[0, 60]), "one every two seconds: {keys:?}");
            // Pictures that wait are still before it.
            assert!(keys.get(2).is_some_and(|k| (66..=76).contains(k)), "and one when it is asked for: {keys:?}");
            let bits = packets.iter().map(|p| p.data.len() * 8).sum::<usize>() / 3;
            println!("hardware: {hardware}, {bits} bits a second");
            assert!((1_200_000..2_900_000).contains(&bits), "{bits}");
        }
    }

    #[test]
    fn a_better_picture_takes_more() {
        media::start().unwrap();
        let [low, high] = [30, 85].map(|q| noise(Codec::H264, encoders(Codec::H264).unwrap(), Quality::Picture(q)).unwrap().iter().map(|p| p.data.len()).sum::<usize>());
        println!("{low} and {high} bytes");
        assert!(high > low * 3 / 2, "{low} and {high}");
    }
}
