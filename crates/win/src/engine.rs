//! The encoders that Windows has: those of the graphics cards, and its own on the processor.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use umbercast_core::video;
use umbercast_core::{Codec, Effort, Quality};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, IUnknown, IUnknownImpl, Interface, Ref, Result, implement};

use crate::clock::SECOND;
use crate::compose::Nv12;
use crate::encode::{Job, Out, PATIENCE, Settings, Telling, long};
use crate::gpu::Gpu;
use crate::media;
pub(crate) use crate::com as enter;
pub(crate) use crate::media::start;

/// An encoder there is, and one way to it.
pub(crate) struct Found(IMFActivate, Way);

impl Found {
    pub fn name(&self) -> String {
        media::text(&self.0, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default()
    }

    pub fn hardware(&self) -> bool {
        self.1 != Way::Processor
    }
}

/// All of them for a codec, the best first.
pub(crate) fn find(codec: Codec) -> Vec<Found> {
    let (mut cards, windows): (Vec<_>, Vec<_>) = encoders(codec).unwrap_or_default().into_iter().partition(|(_, hardware)| *hardware);
    // A card of its own encodes better than one within the processor, even if the pictures have to be copied.
    cards.sort_by_cached_key(|(activate, _)| std::cmp::Reverse(Gpu::memory(vendor(activate))));
    let cards = cards.into_iter().flat_map(|(activate, _)| [Way::Card, Way::OtherCard].map(|way| Found(activate.clone(), way)));
    cards.chain(windows.into_iter().map(|(activate, _)| Found(activate, Way::Processor))).collect()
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
    /// Where it hears: it holds the encoder too.
    queue: u32,
}

impl IMFAsyncCallback_Impl for Hear_Impl {
    fn GetParameters(&self, flags: *mut u32, queue: *mut u32) -> Result<()> {
        unsafe {
            flags.write(0);
            queue.write(self.queue);
        }
        Ok(())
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

/// Lets go of something where it is called.
#[implement(IMFAsyncCallback)]
struct Last<T>(Mutex<Option<T>>, Sender<()>)
where
    T: 'static;

impl<T> IMFAsyncCallback_Impl for Last_Impl<T> {
    fn GetParameters(&self, _: *mut u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, _: Ref<IMFAsyncResult>) -> Result<()> {
        drop(self.0.lock().unwrap().take());
        _ = self.1.send(());
        Ok(())
    }
}

/// One thread of Media Foundation, on which an encoder does what it does beside us.
struct Queue(u32);

impl Queue {
    fn new() -> Result<Self> {
        Ok(Self(unsafe { MFAllocateWorkQueueEx(MF_STANDARD_WORKQUEUE)? }))
    }

    /// Lets go of this on that thread, after all that was to be done there before, and waits for it.
    fn let_go<T: 'static>(&self, last: T) {
        let (tell, told) = channel();
        // If it cannot be put there, it goes here.
        _ = unsafe { MFPutWorkItem(self.0, &IMFAsyncCallback::from(Last(Mutex::new(Some(last)), tell)), None) };
        _ = told.recv_timeout(PATIENCE);
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        _ = unsafe { MFUnlockWorkQueue(self.0) };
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

pub(crate) struct Engine {
    gpu: Gpu,
    /// The other card, if it is on one.
    other: Option<Gpu>,
    activate: IMFActivate,
    transform: ManuallyDrop<IMFTransform>,
    /// Where the encoder works, if it lets itself be told.
    queue: Queue,
    way: Way,
    settings: Settings,
    /// The device, for as long as the encoder uses it.
    manager: Option<IMFDXGIDeviceManager>,
}

unsafe impl Send for Engine {}

impl Engine {
    pub fn open(gpu: &Gpu, &Found(ref activate, way): &Found, settings: &Settings, tell: &Sender<Job>) -> Result<Self> {
        let (subtype, profile) = windows_name(settings.codec).ok_or_else(Error::empty)?;
        unsafe {
            let (queue, transform) = (Queue::new()?, ManuallyDrop::new(activate.ActivateObject()?));
            // From here on it ends as it should, also if something fails.
            let mut engine = Self { gpu: gpu.clone(), other: None, activate: activate.clone(), transform, queue, way, settings: settings.clone(), manager: None };
            let transform = IMFTransform::clone(&engine.transform);
            if let Ok(real) = transform.cast::<IMFRealTimeClientEx>() {
                _ = real.SetWorkQueueEx(engine.queue.0, 0);
            }
            if way != Way::Processor {
                transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            }
            if way == Way::OtherCard {
                engine.other = Some(Gpu::made_by(vendor(activate))?);
            }
            if way != Way::Processor {
                let mut token = 0;
                MFCreateDXGIDeviceManager(&mut token, &mut engine.manager)?;
                let manager = engine.manager.as_ref().ok_or_else(Error::empty)?;
                manager.ResetDevice(engine.other.as_ref().unwrap_or(gpu).device(), token)?;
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
                let hear: IMFAsyncCallback = Hear { events: events.clone(), tell: Mutex::new(tell.clone()), queue: engine.queue.0 }.into();
                events.BeginGetEvent(&hear, None)?;
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(engine)
        }
    }

    pub fn run<F: FnMut(Out)>(&mut self, todo: &Receiver<Job>, waiting: &AtomicUsize, out: &mut Telling<F>) -> Result<()> {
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
                Job::Rate(rate) if matches!(self.settings.quality, Quality::Steady(_)) => pace(&self.transform.cast()?, rate),
                Job::Rate(_) => {}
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
        picture.read(&self.gpu, &mut bytes)?;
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
        let transform = unsafe { ManuallyDrop::take(&mut self.transform) };
        // That holds it as well, until then.
        _ = unsafe { self.activate.ShutdownObject() };
        // NVIDIA's says that it is done before the last of its work has come, and that looks for it without holding it.
        self.queue.let_go(transform);
    }
}

/// Another steady rate, also while it works. One that does not know that goes on as before.
fn pace(api: &ICodecAPI, rate: u32) {
    // No more than a second's worth at once.
    for what in [&CODECAPI_AVEncCommonMeanBitRate, &CODECAPI_AVEncCommonBufferSize] {
        _ = unsafe { api.SetValue(what, &VARIANT::from(rate)) };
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
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::encode::{Encoder, One};
    use crate::encode::tests::{noise, noise_and};

    /// Something that is to be done on a queue, and takes a while.
    #[implement(IMFAsyncCallback)]
    struct Slow(Arc<AtomicUsize>);

    impl IMFAsyncCallback_Impl for Slow_Impl {
        fn GetParameters(&self, _: *mut u32, _: *mut u32) -> Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn Invoke(&self, _: Ref<IMFAsyncResult>) -> Result<()> {
            thread::sleep(Duration::from_millis(50));
            self.0.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    }

    /// NVIDIA's encoder says that it is done while something of its own is still to come, which then looked
    /// for an encoder that was gone: the program crashed now and then.
    #[test]
    fn an_encoder_goes_after_all_that_it_still_does() {
        struct Gone(Arc<AtomicUsize>, Sender<usize>);
        impl Drop for Gone {
            fn drop(&mut self) {
                self.1.send(self.0.load(Ordering::Acquire)).unwrap();
            }
        }
        start().unwrap();
        let (queue, done, (tell, told)) = (Queue::new().unwrap(), Arc::new(AtomicUsize::new(0)), channel());
        for _ in 0..3 {
            unsafe { MFPutWorkItem(queue.0, &IMFAsyncCallback::from(Slow(done.clone())), None).unwrap() };
        }
        queue.let_go(Gone(done, tell));
        assert_eq!(told.try_recv(), Ok(3), "it is gone when that returns, and not before the rest was done");
    }

    #[test]
    fn every_encoder_takes_another_rate_while_it_works() {
        start().unwrap();
        for (codec, one) in [Codec::H264, Codec::Hevc, Codec::Av1].into_iter().flat_map(|c| find(c).into_iter().map(move |one| (c, one))) {
            let (hardware, name) = (one.hardware(), one.name());
            let follows = std::cell::Cell::new(false);
            let also = |encoder: &Encoder, n| if n == 29 {
                follows.set(encoder.follows);
                encoder.rate(400_000);
            };
            let packets = match noise_and(codec, vec![One::System(one)], Quality::Steady(4_000_000), also) {
                Ok(packets) => packets,
                Err(_) if hardware => continue,
                Err(e) => panic!("{e}"),
            };
            // A second each. What is between them is on its way there. Windows' own needs no more than 1 Mbit for this noise.
            let bits = |from: i64| packets.iter().filter(|p| (from..from + 30).contains(&(p.time / 3000))).map(|p| p.data.len() * 8).sum::<usize>();
            println!("{codec:?} {name}: {} and then {} bits a second", bits(0), bits(60));
            assert_eq!(bits(60) * 4 < bits(0) * 3, follows.get(), "{codec:?} {name}: {} and then {}", bits(0), bits(60));
        }
    }

    #[test]
    fn every_encoder_keeps_to_its_rate_and_its_key_pictures() {
        start().unwrap();
        assert!(encoders(Codec::H264).unwrap().iter().any(|(_, hardware)| !hardware), "Windows always has one");
        for (codec, one) in [Codec::H264, Codec::Hevc, Codec::Av1].into_iter().flat_map(|c| find(c).into_iter().map(move |one| (c, one))) {
            // Each is there for both of the ways to a graphics card, and only one of them is right.
            let (hardware, name) = (one.hardware(), one.name());
            // Another key picture is asked for near the end.
            let packets = match noise(codec, vec![One::System(one)], Quality::Steady(2_000_000)) {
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
            // It is one of those that wait, or the one after them.
            assert!(keys.get(2).is_some_and(|k| (66..=86).contains(k)), "and one when it is asked for: {keys:?}");
            let bits = packets.iter().map(|p| p.data.len() * 8).sum::<usize>() / 3;
            println!("hardware: {hardware}, {bits} bits a second");
            assert!((1_200_000..2_900_000).contains(&bits), "{bits}");
        }
    }
}
