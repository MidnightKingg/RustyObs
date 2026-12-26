//! Encoders: those of the graphics cards, that of Windows on the processor, and those of FFmpeg.

use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusty_core::project::Size;
use rusty_core::back::Back;
use rusty_core::codec::{RECORDED, STREAMED, Tool, Wish, tools};
use rusty_core::video::{self, Unpacked};
use rusty_core::{Codec, Effort, PICTURE_CLOCK, Packet, Quality, VideoFormat};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, IUnknown, IUnknownImpl, Interface, Ref, Result, implement};

use crate::clock::SECOND;
use crate::compose::Nv12;
use crate::ffmpeg::{self, Ffmpeg, Run};
use crate::gpu::Gpu;
use crate::{media, say};

/// How many pictures may wait for the encoder before one is left out.
const WAITING: usize = 6;
/// How long it may say nothing at the end.
const PATIENCE: Duration = Duration::from_secs(3);
/// How much memory pictures may take on their way to whoever encodes them elsewhere, if they are more than a few.
const MEMORY: usize = 1 << 30;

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
#[derive(Clone, PartialEq, Debug)]
pub struct Maker {
    pub codec: Codec,
    /// What Windows or FFmpeg calls it. It stays the same.
    pub name: String,
    pub hardware: bool,
    /// The entry of FFmpeg, if it is one of these.
    pub tool: Option<&'static Tool>,
}

impl Maker {
    /// As people know it.
    pub fn label(&self) -> String {
        let has = |part: &str| self.name.to_lowercase().contains(part);
        if let Some(tool) = self.tool {
            return if tool.label == "FFmpeg" { tool.label.to_owned() } else { format!("{} (FFmpeg)", tool.label) };
        }
        let by = if !self.hardware {
            "Software (Windows)"
        } else if has("nvidia") {
            "NVIDIA NVENC"
        } else if has("amd") {
            "AMD HW"
        } else if has("intel") {
            "Intel QuickSync"
        } else {
            &self.name
        };
        by.to_owned()
    }
}

/// What this computer can encode with.
#[derive(Clone, Default)]
pub struct Backend {
    /// All encoders there are, the best of each codec first.
    pub makers: Vec<Maker>,
    pub ffmpeg: Option<Arc<Ffmpeg>>,
}

impl Backend {
    /// Takes a moment.
    pub fn look() -> Self {
        let ffmpeg = media::start().ok().and_then(|()| ffmpeg::get());
        Self { makers: makers(ffmpeg.as_ref()), ffmpeg }
    }

    pub fn has(&self, codec: Codec) -> bool {
        if codec == Codec::Raw { self.ffmpeg.is_some() } else { self.makers.iter().any(|m| m.codec == codec) }
    }
}

fn makers(ffmpeg: Option<&Arc<Ffmpeg>>) -> Vec<Maker> {
    let mut all = Vec::new();
    for codec in STREAMED.iter().map(|s| s.codec).chain(RECORDED.iter().map(|r| r.codec)) {
        for one in ways(codec, "", ffmpeg) {
            let (name, tool) = match &one {
                One::Windows(activate, _) => (media::text(activate, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default(), None),
                One::Program(tool, _) => (tool.name.to_owned(), Some(*tool)),
                One::Memory => continue,
            };
            let new = Maker { codec, name, hardware: matches!(one, One::Windows(_, Way::Card | Way::OtherCard)) || tool.is_some_and(|t| t.hardware), tool };
            // One for each display that a graphics card has, and codecs that are in both lists.
            if !all.contains(&new) {
                all.push(new);
            }
        }
    }
    all
}

/// One way to encode.
enum One {
    Windows(IMFActivate, Way),
    Program(&'static Tool, Arc<Ffmpeg>),
    /// Not at all: the pictures are handed on as they are.
    Memory,
}

/// All ways to encode this, the best first. `by`: the name of the only one that is wanted, if it is there.
fn ways(codec: Codec, by: &str, ffmpeg: Option<&Arc<Ffmpeg>>) -> Vec<One> {
    if codec == Codec::Raw {
        return vec![One::Memory];
    }
    let (mut cards, windows): (Vec<_>, Vec<_>) = encoders(codec).unwrap_or_default().into_iter().partition(|(_, hardware)| *hardware);
    // A card of its own encodes better than one within the processor, even if the pictures have to be copied.
    cards.sort_by_cached_key(|(activate, _)| std::cmp::Reverse(Gpu::memory(vendor(activate))));
    let cards = cards.into_iter().flat_map(|(activate, _)| [Way::Card, Way::OtherCard].map(|way| One::Windows(activate.clone(), way)));
    let programs = ffmpeg.into_iter().flat_map(|f| tools(codec).iter().filter(|t| f.has(t)).map(|t| One::Program(t, f.clone())));
    let mut all: Vec<One> = cards.chain(programs).chain(windows.into_iter().map(|(activate, _)| One::Windows(activate, Way::Processor))).collect();
    let named = |one: &One| match one {
        One::Windows(activate, _) => media::text(activate, &MFT_FRIENDLY_NAME_Attribute).is_some_and(|name| name == by),
        One::Program(tool, _) => tool.name == by,
        One::Memory => false,
    };
    // One that is gone, as after a change of the graphics card, is replaced by the best there is.
    if all.iter().any(named) {
        all.retain(named);
    }
    all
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
        let ffmpeg = if tools(settings.codec).is_empty() || settings.codec == Codec::Raw { None } else { ffmpeg::get() };
        let ways = ways(settings.codec, &settings.by, ffmpeg.as_ref());
        Self::with(gpu, settings, ways, out)
    }

    /// With the first of `ways` that takes the job.
    fn with(gpu: &Gpu, settings: Settings, ways: Vec<One>, mut out: impl FnMut(Out) + Send + 'static) -> Result<Self> {
        let (jobs, mut todo) = channel();
        let more = if tools(settings.codec).is_empty() || ffmpeg::get().is_some() { "" } else { ". FFmpeg has one: see Settings, Advanced" };
        let mut last = Error::new(E_FAIL, format!("this computer has no encoder for {}{more}", settings.codec.name()));
        for one in ways {
            match Work::open(gpu, &one, &settings, &jobs) {
                Ok(mut work) => {
                    let name = match &one {
                        One::Windows(activate, _) => media::text(activate, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default(),
                        One::Program(tool, _) => tool.name.to_owned(),
                        One::Memory => String::new(),
                    };
                    let waiting = Arc::new(AtomicUsize::new(0));
                    let left = waiting.clone();
                    let worker = thread::spawn(move || {
                        crate::com();
                        let mut telling = Telling { settings, told: false, out: &mut out };
                        let done = match &mut work {
                            Work::Windows(engine) => engine.run(&todo, &left, &mut telling).map_err(|e| say(&e)),
                            Work::Program(program) => program.run(&mut todo, &left, &mut telling),
                            Work::Memory(gpu) => in_memory(gpu, &todo, &left, &mut telling).map_err(|e| say(&e)),
                        };
                        if let Err(why) = done {
                            // From now on nobody takes pictures: all are left out.
                            left.store(WAITING, Ordering::Release);
                            out(Out::Failed(why));
                        }
                    });
                    return Ok(Self { jobs, waiting, worker: Some(worker), name });
                }
                Err(e) => last = e,
            }
            if let One::Windows(activate, _) = &one {
                _ = unsafe { activate.ShutdownObject() };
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

/// Tells what was made: the format once, before the first packet.
struct Telling<'a, F> {
    settings: Settings,
    told: bool,
    out: &'a mut F,
}

impl<F: FnMut(Out)> Telling<'_, F> {
    /// `time`: in Windows' units.
    fn tell(&mut self, made: Unpacked, time: i64) {
        if let (false, Some(config)) = (self.told, made.config) {
            self.told = true;
            let Settings { codec, size: (width, height), fps, quality, .. } = self.settings;
            let bitrate = if let Quality::Steady(bitrate) = quality { bitrate } else { 0 };
            (self.out)(Out::Format(VideoFormat { codec, width, height, fps, config, bitrate }));
        }
        if self.told && !made.data.is_empty() {
            self.packet(made.data.into(), time, made.key);
        }
    }

    fn packet(&mut self, data: Arc<[u8]>, time: i64, key: bool) {
        // Rounded: times that Windows cut off would be uneven otherwise.
        let time = (time * i64::from(PICTURE_CLOCK) + SECOND / 2) / SECOND;
        (self.out)(Out::Packet(Packet { data, time, key }));
    }
}

/// An encoder that is ready.
enum Work {
    Windows(Engine),
    Program(Program),
    Memory(Gpu),
}

impl Work {
    fn open(gpu: &Gpu, one: &One, settings: &Settings, tell: &Sender<Job>) -> Result<Self> {
        Ok(match one {
            One::Windows(activate, way) => Self::Windows(Engine::open(gpu, activate, *way, settings, tell)?),
            One::Program(tool, ffmpeg) => Self::Program(Program::open(gpu, tool, ffmpeg, settings)?),
            One::Memory => Self::Memory(gpu.clone()),
        })
    }
}

/// Writes a picture out, its rows without gaps.
pub(crate) fn read(gpu: &Gpu, picture: &Nv12, wide: u32, into: &mut [u8]) -> Result<()> {
    let wide = wide as usize;
    gpu.read_texture(&picture.texture, |data, pitch, _| data.chunks(pitch).zip(into.chunks_exact_mut(wide)).for_each(|(from, to)| to.copy_from_slice(&from[..wide])))
}

pub(crate) fn long((width, height): Size) -> usize {
    width as usize * height as usize * 3 / 2
}

/// How many pictures there are in memory at most. They wait for the sound that belongs before them, which is a second
/// late if one of the sounds is put that much earlier.
fn most(size: Size, fps: u32) -> usize {
    (fps as usize * 5 / 4).min(MEMORY / long(size).max(1)).max(12)
}

/// Hands the pictures on as they are. There are never more than so many: one that is too slow for them
/// loses some, and does not fill the memory.
fn in_memory<F: FnMut(Out)>(gpu: &Gpu, todo: &Receiver<Job>, waiting: &AtomicUsize, telling: &mut Telling<F>) -> Result<()> {
    let (mut pool, size): (Vec<Arc<[u8]>>, Size) = (Vec::new(), telling.settings.size);
    telling.tell(Unpacked { config: Some(Vec::new()), ..Unpacked::default() }, 0);
    for job in todo {
        let (picture, time) = match job {
            Job::Picture(picture, time) => (picture, time),
            Job::End => break,
            _ => continue,
        };
        let at = loop {
            if let Some(free) = pool.iter_mut().position(|p| Arc::get_mut(p).is_some()) {
                break free;
            }
            if pool.len() < most(size, telling.settings.fps) {
                pool.push(vec![0; long(size)].into());
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        };
        if let Some(bytes) = Arc::get_mut(&mut pool[at]) {
            read(gpu, &picture, size.0, bytes)?;
        }
        waiting.fetch_sub(1, Ordering::AcqRel);
        telling.packet(pool[at].clone(), time, true);
    }
    Ok(())
}

/// FFmpeg, which gets the pictures and sends back what it made of them.
struct Program {
    gpu: Gpu,
    codec: Codec,
    fps: u32,
    run: Option<Run>,
}

impl Program {
    fn open(gpu: &Gpu, tool: &Tool, ffmpeg: &Ffmpeg, settings: &Settings) -> Result<Self> {
        let &Settings { codec, size, fps, quality, key, effort, .. } = settings;
        let mut args: Vec<String> = ["-f", "rawvideo", "-pix_fmt", "nv12", "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-s"].map(str::to_owned).into();
        args.extend([format!("{}x{}", size.0, size.1), "-framerate".into(), fps.to_string(), "-i".into(), "pipe:0".into()]);
        args.extend(tool.arguments(&Wish { size, fps, quality, key, effort, profile: "" }, &[]));
        args.extend(["-flush_packets", "1", "-f", Back::<BufReader<std::process::ChildStdout>>::format(codec), "pipe:1"].map(str::to_owned));
        let run = ffmpeg.run(&args, true).map_err(|e| Error::new(E_FAIL, format!("FFmpeg: {e}")))?;
        Ok(Self { gpu: gpu.clone(), codec, fps, run: Some(run) })
    }

    fn run<F: FnMut(Out)>(&mut self, todo: &mut Receiver<Job>, waiting: &AtomicUsize, telling: &mut Telling<F>) -> std::result::Result<(), String> {
        let Some(mut run) = self.run.take() else { return Ok(()) };
        let (Some(mut to), Some(from)) = (run.input.take(), run.output.take()) else { return Err("FFmpeg cannot be talked with".into()) };
        // It counts its pictures and not their times, of which some may be missing.
        let times = Mutex::new(VecDeque::new());
        let (gpu, given, size) = (&self.gpu, &times, telling.settings.size);
        let read_back = thread::scope(|s| {
            s.spawn(move || {
                let mut bytes = vec![0; long(size)];
                for job in todo.iter() {
                    let (picture, time) = match job {
                        Job::Picture(picture, time) => (picture, time),
                        Job::End => break,
                        _ => continue,
                    };
                    let done = read(gpu, &picture, size.0, &mut bytes);
                    waiting.fetch_sub(1, Ordering::AcqRel);
                    given.lock().unwrap().push_back(time);
                    // If it is gone, it says why when it is asked.
                    if done.is_err() || to.write_all(&bytes).is_err() {
                        break;
                    }
                }
                // Dropped here, `to` says that there are no more.
            });
            for made in Back::new(BufReader::new(from), self.codec) {
                let made = made?;
                let mut time = if made.data.is_empty() { 0 } else { times.lock().unwrap().pop_front().unwrap_or(0) };
                if self.codec == Codec::Vvc {
                    // It sends pictures before those that need them, so FFmpeg shows all of them later: by five
                    // pictures, for a group of 32. That is taken back here, or the sound would be early.
                    time -= 5 * SECOND / i64::from(self.fps);
                }
                telling.tell(made, time);
            }
            Ok::<(), std::io::Error>(())
        });
        run.finish(PATIENCE)?;
        read_back.map_err(|e| format!("FFmpeg: {e}"))
    }
}

/// The number of who made its graphics card.
fn vendor(activate: &IMFActivate) -> u32 {
    // Such as VEN_1002.
    let name = media::text(activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute).unwrap_or_default();
    u32::from_str_radix(name.trim_start_matches("VEN_"), 16).unwrap_or(0)
}

/// Those of the graphics cards, and that of Windows. None for a codec that Windows does not know.
fn encoders(codec: Codec) -> Result<Vec<(IMFActivate, bool)>> {
    let Some((subtype, _)) = windows_name(codec) else { return Ok(Vec::new()) };
    let from = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let to = MFT_REGISTER_TYPE_INFO { guidSubtype: subtype, ..from };
    let mut all = Vec::new();
    for (flags, hardware) in [(MFT_ENUM_FLAG_HARDWARE, true), (MFT_ENUM_FLAG_SYNCMFT, false)] {
        let list = media::listed(|list, count| unsafe { MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags | MFT_ENUM_FLAG_SORTANDFILTER, Some(&from), Some(&to), list, count) })?;
        all.extend(list.into_iter().map(|a| (a, hardware)));
    }
    Ok(all)
}

/// What Windows calls a codec, and its usual profile.
fn windows_name(codec: Codec) -> Option<(GUID, i32)> {
    Some(match codec {
        Codec::H264 => (MFVideoFormat_H264, eAVEncH264VProfile_High.0),
        Codec::Hevc => (MFVideoFormat_HEVC, eAVEncH265VProfile_Main_420_8.0),
        Codec::Av1 => (MFVideoFormat_AV1, eAVEncAV1VProfile_Main_420_8.0),
        _ => return None,
    })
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
    /// The device, for as long as the encoder uses it.
    _manager: Option<IMFDXGIDeviceManager>,
}

unsafe impl Send for Engine {}

impl Engine {
    fn open(gpu: &Gpu, activate: &IMFActivate, way: Way, settings: &Settings, tell: &Sender<Job>) -> Result<Self> {
        let (subtype, profile) = windows_name(settings.codec).ok_or_else(Error::empty)?;
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let (mut manager, mut other) = (None, None);
            if way != Way::Processor {
                transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            }
            if way == Way::OtherCard {
                other = Some(Gpu::made_by(vendor(activate))?);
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
            let out = kind(&subtype)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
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
            Ok(Self { gpu: gpu.clone(), other, transform, way, settings: settings.clone(), _manager: manager })
        }
    }

    fn run<F: FnMut(Out)>(&mut self, todo: &Receiver<Job>, waiting: &AtomicUsize, out: &mut Telling<F>) -> Result<()> {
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
        let mut bytes = vec![0; long(self.settings.size)];
        read(&self.gpu, picture, self.settings.size.0, &mut bytes)?;
        Ok(bytes)
    }

    /// Hands out all packets there are.
    fn hand_out<F: FnMut(Out)>(&mut self, out: &mut Telling<F>) -> Result<()> {
        while let Some(sample) = media::output(&self.transform)? {
            let time = unsafe { sample.GetSampleTime()? };
            let made = media::with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| video::unpack(self.settings.codec, bytes))?;
            out.tell(made, time);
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
    fn noise(codec: Codec, ways: Vec<One>, quality: Quality) -> Result<Vec<Packet>> {
        let (gpu, size) = (Gpu::new().unwrap(), (640, 360));
        let composer = Composer::new(&gpu).unwrap();
        let (tell, told) = channel();
        let encoder = Encoder::with(&gpu, Settings { codec, size, fps: 30, quality, key: 2, ..Settings::default() }, ways, move |out| tell.send(out).unwrap())?;
        println!("{codec:?} {} {quality:?}", encoder.name);
        for n in 0..90 {
            let mut seed = n as u32 / 5 + 1;
            let pixels: Vec<u8> = std::iter::repeat_with(|| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).take(24 * 14 * 4).collect();
            let (small, large) = (Picture::from_pixels(&gpu, (24, 14), &pixels, true).unwrap(), gpu.canvas(size).unwrap());
            composer.scale(&small, &large).unwrap();
            let picture = Arc::new(Nv12::new(&gpu, size).unwrap());
            composer.convert(&large.picture, &picture).unwrap();
            let began = std::time::Instant::now();
            while !encoder.give(picture.clone(), n * SECOND / 30) {
                thread::sleep(Duration::from_millis(1));
                if began.elapsed() > Duration::from_secs(20) {
                    drop(encoder);
                    panic!("it takes no more: {:?}", told.iter().find_map(|out| if let Out::Failed(why) = out { Some(why) } else { None }));
                }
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
        assert!(encoders(Codec::H264).unwrap().iter().any(|(_, hardware)| !hardware), "Windows always has one");
        for (codec, one) in [Codec::H264, Codec::Hevc, Codec::Av1].into_iter().flat_map(|c| ways(c, "", None).into_iter().map(move |one| (c, one))) {
            let One::Windows(activate, way) = &one else { unreachable!() };
            // Each is there for both of the ways to a graphics card, and only one of them is right.
            let (hardware, name) = (*way != Way::Processor, media::text(activate, &MFT_FRIENDLY_NAME_Attribute));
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
        let [low, high] = [30, 85].map(|q| noise(Codec::H264, ways(Codec::H264, "", None), Quality::Picture(q)).unwrap().iter().map(|p| p.data.len()).sum::<usize>());
        println!("{low} and {high} bytes");
        assert!(high > low * 3 / 2, "{low} and {high}");
    }

    /// Every codec for streams that this FFmpeg has, one after the other as they come back.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn what_ffmpeg_makes_comes_back() {
        media::start().unwrap();
        let ffmpeg = ffmpeg::get().expect("no FFmpeg");
        println!("{} {}, lasting: {}", ffmpeg.file.display(), ffmpeg.version, ffmpeg.lasting);
        for one in STREAMED {
            for tool in one.tools.iter().filter(|t| ffmpeg.has(t)) {
                for quality in [Quality::Steady(2_000_000), Quality::Picture(60)] {
                    let packets = noise(one.codec, vec![One::Program(tool, ffmpeg.clone())], quality).unwrap();
                    assert_eq!(packets.len(), 90, "{}", tool.name);
                    assert!(packets.iter().map(|p| p.time).eq((0..90).map(|n| n * 3000)), "{}: the times are those of the pictures", tool.name);
                    let keys: Vec<i64> = packets.iter().filter(|p| p.key).map(|p| p.time / 3000).collect();
                    let bits = packets.iter().map(|p| p.data.len() * 8).sum::<usize>() / 3;
                    println!("{} {quality:?}: keys {keys:?}, {bits} bits a second", tool.name);
                    // H.266 has them only where 32 divides.
                    assert!(keys.first() == Some(&0) && keys.iter().any(|k| (32..=64).contains(k)), "one every two seconds: {keys:?}");
                    if let (Quality::Steady(_), Some(_)) = (quality, tool.steady) {
                        // Some take less if the picture needs no more.
                        assert!((300_000..3_200_000).contains(&bits), "{bits}");
                    }
                }
            }
        }
    }

    #[test]
    fn pictures_in_memory_are_never_many() {
        let gpu = Gpu::new().unwrap();
        let picture = Arc::new(Nv12::new(&gpu, (64, 36)).unwrap());
        let (tell, told) = channel();
        let settings = Settings { codec: Codec::Raw, size: (64, 36), fps: 30, ..Settings::default() };
        let encoder = Encoder::start(&gpu, settings, move |out| tell.send(out).unwrap()).unwrap();
        let mut taken = 0;
        for n in 0..200 {
            taken += usize::from(encoder.give(picture.clone(), n * SECOND / 30));
            thread::sleep(Duration::from_millis(1));
        }
        let most = most((64, 36), 30);
        assert!((most..=most + WAITING + 1).contains(&taken), "nobody reads them, and {taken} were taken");
        let first: Vec<Out> = told.iter().take(3).collect();
        assert!(matches!(&first[..], [Out::Format(_), Out::Packet(a), Out::Packet(_)] if a.data.len() == 64 * 36 * 3 / 2 && a.key));
        drop(first);
        // Read, they come again.
        let rest = thread::spawn(move || told.iter().count());
        thread::sleep(Duration::from_millis(100));
        assert!(encoder.give(picture, 300 * SECOND / 30));
        drop(encoder);
        assert_eq!(rest.join().unwrap(), taken + 1 - 2);
    }
}
