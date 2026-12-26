//! The camera as Windows and other programs see it: a DirectShow filter with one pin, from which the pictures come.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, E_UNEXPECTED, RECT, S_FALSE, S_OK, SIZE};
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows::Win32::Media::DirectShow::{
    ALLOCATOR_PROPERTIES, AM_FILTER_MISC_FLAGS_IS_SOURCE, AMPROPERTY_PIN_CATEGORY, FILTER_INFO, FILTER_STATE, IAMFilterMiscFlags, IAMFilterMiscFlags_Impl, IAMStreamConfig, IAMStreamConfig_Impl, IBaseFilter, IBaseFilter_Impl, IEnumMediaTypes,
    IEnumMediaTypes_Impl, IEnumPins, IEnumPins_Impl, IFilterGraph, IMediaFilter_Impl, IMemAllocator, IMemInputPin, IPin, IPin_Impl, PIN_DIRECTION, PIN_INFO, PINDIR_OUTPUT, State_Paused, State_Running, State_Stopped, VFW_E_ALREADY_CONNECTED,
    VFW_E_NO_ACCEPTABLE_TYPES, VFW_E_NOT_CONNECTED, VFW_E_NOT_FOUND, VFW_E_NOT_STOPPED, VFW_E_TYPE_NOT_ACCEPTED, VIDEO_STREAM_CONFIG_CAPS,
};
use windows::Win32::Media::KernelStreaming::{IKsPropertySet, IKsPropertySet_Impl};
use windows::Win32::Media::IReferenceClock;
use windows::Win32::Media::MediaFoundation::{AM_MEDIA_TYPE, AMPROPSETID_Pin, CLSID_MemoryAllocator, FORMAT_VideoInfo, MEDIASUBTYPE_IYUV, MEDIASUBTYPE_NV12, MEDIASUBTYPE_YUY2, MEDIATYPE_Video, PIN_CATEGORY_CAPTURE, VIDEOINFOHEADER};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, IClassFactory, IClassFactory_Impl, IPersist_Impl};
use windows::core::{BOOL, ComObject, Error, GUID, HRESULT, IUnknown, IUnknownImpl, Interface, OutRef, PCWSTR, PWSTR, Ref, Result, Weak, implement};

use crate::fit::{self, Layout};
use crate::memory::{PLACE, Reader, Size, fits};

/// A second, as DirectShow counts.
const SECOND: i64 = 10_000_000;
const SIZES: [Size; 8] = [(1920, 1080), (1280, 720), (960, 540), (854, 480), (640, 480), (640, 360), (1080, 1920), (720, 1280)];

fn fails(code: HRESULT) -> Error {
    Error::from_hresult(code)
}

/// What the camera and a program agree on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Format {
    layout: Layout,
    size: Size,
    /// How long a picture stays.
    long: i64,
}

impl Format {
    fn kind(&self) -> GUID {
        match self.layout {
            Layout::Nv12 => MEDIASUBTYPE_NV12,
            Layout::I420 => MEDIASUBTYPE_IYUV,
            Layout::Yuy2 => MEDIASUBTYPE_YUY2,
        }
    }

    fn bytes(&self) -> usize {
        self.layout.bytes(self.size)
    }

    /// All there are, the best one first: that of Umbercast, if it is there.
    fn all() -> Vec<Self> {
        let (own, fps) = Reader::new(PLACE).like().unwrap_or((SIZES[0], 30));
        let sizes = std::iter::once(own).chain(SIZES.into_iter().filter(|s| *s != own));
        sizes.flat_map(|size| Layout::ALL.map(|layout| Self { layout, size, long: SECOND / i64::from(fps) })).collect()
    }

    /// Writes it to `to`, whose contents are not looked at.
    ///
    /// # Safety
    /// `to` has room for it.
    unsafe fn write(&self, to: *mut AM_MEDIA_TYPE) -> Result<()> {
        let long = size_of::<VIDEOINFOHEADER>();
        let header = unsafe { CoTaskMemAlloc(long) }.cast::<VIDEOINFOHEADER>();
        if header.is_null() {
            return Err(fails(E_OUTOFMEMORY));
        }
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let rect = RECT { left: 0, top: 0, right: w, bottom: h };
        let bytes = self.bytes() as u32;
        let rate = (u64::from(bytes) * 8 * SECOND as u64 / self.long.max(1) as u64).min(u32::MAX.into()) as u32;
        let picture = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: h,
            // Yuy2 lies in one plane, and the others count as one.
            biPlanes: 1,
            biBitCount: self.layout.bits() as u16,
            // The first part of the number of a layout are its four letters.
            biCompression: self.kind().data1,
            biSizeImage: bytes,
            ..Default::default()
        };
        unsafe {
            header.write(VIDEOINFOHEADER { rcSource: rect, rcTarget: rect, dwBitRate: rate, dwBitErrorRate: 0, AvgTimePerFrame: self.long, bmiHeader: picture });
            to.write(AM_MEDIA_TYPE { majortype: MEDIATYPE_Video, subtype: self.kind(), bFixedSizeSamples: true.into(), bTemporalCompression: false.into(), lSampleSize: bytes, formattype: FORMAT_VideoInfo, pUnk: Default::default(), cbFormat: long as u32, pbFormat: header.cast() });
        }
        Ok(())
    }

    /// The same in memory of its own, which the caller of Windows lets go.
    fn handed(&self) -> Result<*mut AM_MEDIA_TYPE> {
        let to = unsafe { CoTaskMemAlloc(size_of::<AM_MEDIA_TYPE>()) }.cast::<AM_MEDIA_TYPE>();
        if to.is_null() {
            return Err(fails(E_OUTOFMEMORY));
        }
        unsafe { self.write(to) }.inspect_err(|_| unsafe { CoTaskMemFree(Some(to.cast())) })?;
        Ok(to)
    }

    /// Reads what a program asks for. Nothing if the camera cannot give that.
    ///
    /// # Safety
    /// `from` is null or points to a media type.
    unsafe fn read(from: *const AM_MEDIA_TYPE) -> Option<Self> {
        let kind = unsafe { from.as_ref() }?;
        if kind.majortype != MEDIATYPE_Video || kind.formattype != FORMAT_VideoInfo || (kind.cbFormat as usize) < size_of::<VIDEOINFOHEADER>() || kind.pbFormat.is_null() {
            return None;
        }
        let header = unsafe { kind.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned() };
        let picture = header.bmiHeader;
        let size = (u32::try_from(picture.biWidth).ok()?, picture.biHeight.unsigned_abs());
        let long = if header.AvgTimePerFrame <= 0 { SECOND / 30 } else { header.AvgTimePerFrame.clamp(SECOND / 60, SECOND) };
        let layout = Layout::ALL.into_iter().find(|layout| Self { layout: *layout, size, long }.kind() == kind.subtype)?;
        fits(size).then_some(Self { layout, size, long })
    }
}

/// A media type of our own for as long as a call lasts.
struct Lent(AM_MEDIA_TYPE);

impl Lent {
    fn new(format: &Format) -> Result<Self> {
        let mut this = Self(AM_MEDIA_TYPE::default());
        unsafe { format.write(&mut this.0)? };
        Ok(this)
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.pbFormat.cast())) };
    }
}

/// Lets go of a media type that was given to us.
unsafe fn let_go(kind: *mut AM_MEDIA_TYPE) {
    unsafe {
        if let Some(inner) = kind.as_mut() {
            CoTaskMemFree(Some(inner.pbFormat.cast()));
            std::mem::ManuallyDrop::drop(&mut inner.pUnk);
            CoTaskMemFree(Some(kind.cast()));
        }
    }
}

/// Text that the caller of Windows lets go.
fn text(text: &str) -> Result<PWSTR> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let to = unsafe { CoTaskMemAlloc(wide.len() * 2) }.cast::<u16>();
    if to.is_null() {
        return Err(fails(E_OUTOFMEMORY));
    }
    unsafe { wide.as_ptr().copy_to_nonoverlapping(to, wide.len()) };
    Ok(PWSTR(to))
}

/// Objects of DirectShow can be used by any thread.
#[derive(Clone)]
struct Free<T>(T);
unsafe impl<T> Send for Free<T> {}
unsafe impl<T> Sync for Free<T> {}

/// To whom the pictures go.
#[derive(Clone)]
struct Link {
    pin: IPin,
    input: IMemInputPin,
    memory: IMemAllocator,
    format: Format,
}

struct State {
    is: FILTER_STATE,
    /// When it began to run, by the clock.
    begun: i64,
    clock: Option<Free<IReferenceClock>>,
    /// The graph holds the filter: this one does not count, as Windows wants it.
    graph: usize,
    name: [u16; 128],
    /// What the program chose before it connected.
    chosen: Option<Format>,
    link: Option<Free<Link>>,
    work: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
}

/// What the filter and its pin share.
struct Shared(Mutex<State>);

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn begin(self: &Arc<Self>) -> Result<()> {
        let mut state = self.state();
        if let (None, Some(link)) = (&state.work, state.link.clone()) {
            unsafe { link.0.memory.Commit()? };
            let (stop, me) = (Arc::new(AtomicBool::new(false)), self.clone());
            let told = stop.clone();
            let thread = thread::Builder::new().spawn(move || work(&me, link, &told)).map_err(|_| fails(E_FAIL))?;
            state.work = Some((stop, thread));
        }
        Ok(())
    }

    fn end(&self) {
        let (work, link) = {
            let mut state = self.state();
            (state.work.take(), state.link.clone())
        };
        let Some((stop, thread)) = work else { return };
        stop.store(true, Ordering::Release);
        // Who waits for room in it waits no longer.
        if let Some(link) = link {
            _ = unsafe { link.0.memory.Decommit() };
        }
        if thread.thread().id() != thread::current().id() {
            _ = thread.join();
        }
    }
}

/// Hands on one picture after the other until it is told to stop.
fn work(shared: &Shared, link: Free<Link>, stop: &AtomicBool) {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let link = link.0;
    let (mut reader, mut picture, mut format) = (Reader::new(PLACE), Vec::new(), link.format);
    let (begun, mut number) = (Instant::now(), 0u32);
    let mut sign: Option<(Size, Vec<u8>)> = None;
    while !stop.load(Ordering::Acquire) {
        let mut sample = None;
        if unsafe { link.memory.GetBuffer(&mut sample, None, None, 0) }.is_err() {
            // It is being stopped, or the program has no room yet.
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        let Some(sample) = sample else { continue };
        // The program can ask for another format with it.
        if let Ok(kind) = unsafe { sample.GetMediaType() } {
            format = unsafe { Format::read(kind) }.unwrap_or(format);
            unsafe { let_go(kind) };
        }
        let mut made = match reader.read(&mut picture) {
            Some(size) if size == format.size => std::mem::take(&mut picture),
            Some(size) => fit::fit(&picture, size, format.size),
            None => {
                if sign.as_ref().is_none_or(|(size, _)| *size != format.size) {
                    sign = Some((format.size, fit::sign(format.size)));
                }
                sign.as_ref().map(|s| s.1.clone()).unwrap_or_default()
            }
        };
        fit::recolor(format.size, &mut made);
        let bytes = format.bytes();
        let room = unsafe { sample.GetSize() };
        if let (Ok(to), true) = (unsafe { sample.GetPointer() }, usize::try_from(room).is_ok_and(|room| room >= bytes))
            && !to.is_null()
        {
            format.layout.lay(format.size, &made, unsafe { std::slice::from_raw_parts_mut(to, bytes) });
        } else {
            break;
        }
        let time = shared.now();
        unsafe {
            _ = sample.SetActualDataLength(bytes as i32);
            _ = sample.SetSyncPoint(true);
            _ = sample.SetDiscontinuity(number == 0);
            _ = match time {
                Some(time) => sample.SetTime(Some(&time), Some(&(time + format.long))),
                None => sample.SetTime(None, None),
            };
            // Here it waits while the program is paused and has a picture.
            if link.input.Receive(&sample).is_err() {
                break;
            }
        }
        number = number.wrapping_add(1);
        let due = Duration::from_nanos(format.long as u64 * 100 * u64::from(number));
        match due.checked_sub(begun.elapsed()) {
            Some(wait) => thread::sleep(wait),
            // Too late: what was missed is not made up for.
            None => number = (begun.elapsed().as_nanos() / (format.long as u128 * 100).max(1)) as u32,
        }
    }
    if com {
        unsafe { CoUninitialize() };
    }
}

impl Shared {
    /// How long it has been running, by the clock that all in the graph go by.
    fn now(&self) -> Option<i64> {
        let (clock, begun) = {
            let state = self.state();
            (state.clock.clone().filter(|_| state.is == State_Running)?, state.begun)
        };
        Some((unsafe { clock.0.GetTime() }.ok()? - begun).max(0))
    }
}

/// Makes cameras.
#[implement(IClassFactory)]
struct Maker;

pub fn maker() -> IClassFactory {
    Maker.into()
}

impl IClassFactory_Impl for Maker_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, wanted: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if wanted.is_null() || out.is_null() {
            return Err(fails(E_POINTER));
        }
        unsafe { *out = std::ptr::null_mut() };
        if outer.is_some() {
            return Err(fails(CLASS_E_NOAGGREGATION));
        }
        unsafe { camera().query(wanted, out) }.ok()
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

fn camera() -> IBaseFilter {
    let shared = Arc::new(Shared(Mutex::new(State { is: State_Stopped, begun: 0, clock: None, graph: 0, name: [0; 128], chosen: None, link: None, work: None })));
    let pin = ComObject::new(Pin { shared: shared.clone(), filter: Mutex::new(None) });
    let filter: IBaseFilter = Filter { shared, pin: pin.to_interface() }.into();
    if let Ok(mut to) = pin.filter.lock() {
        *to = filter.downgrade().ok().map(Free);
    }
    filter
}

#[implement(IBaseFilter, IAMFilterMiscFlags)]
struct Filter {
    shared: Arc<Shared>,
    pin: IPin,
}

impl Drop for Filter {
    fn drop(&mut self) {
        self.shared.end();
    }
}

impl IPersist_Impl for Filter_Impl {
    fn GetClassID(&self) -> Result<GUID> {
        Ok(crate::ID)
    }
}

impl IMediaFilter_Impl for Filter_Impl {
    fn Stop(&self) -> Result<()> {
        self.shared.state().is = State_Stopped;
        self.shared.end();
        Ok(())
    }

    fn Pause(&self) -> Result<()> {
        self.shared.begin()?;
        self.shared.state().is = State_Paused;
        Ok(())
    }

    fn Run(&self, start: i64) -> Result<()> {
        self.shared.begin()?;
        let mut state = self.shared.state();
        (state.is, state.begun) = (State_Running, start);
        Ok(())
    }

    fn GetState(&self, _: u32) -> Result<FILTER_STATE> {
        // Pictures come while it is paused too: there is nothing to wait for.
        Ok(self.shared.state().is)
    }

    fn SetSyncSource(&self, clock: Ref<IReferenceClock>) -> Result<()> {
        let old = std::mem::replace(&mut self.shared.state().clock, clock.cloned().map(Free));
        drop(old);
        Ok(())
    }

    fn GetSyncSource(&self) -> Result<IReferenceClock> {
        self.shared.state().clock.clone().map(|c| c.0).ok_or_else(Error::empty)
    }
}

impl IBaseFilter_Impl for Filter_Impl {
    fn EnumPins(&self) -> Result<IEnumPins> {
        Ok(Pins { pin: self.pin.clone(), at: AtomicUsize::new(0) }.into())
    }

    fn FindPin(&self, id: &PCWSTR) -> Result<IPin> {
        let is = !id.is_null() && unsafe { id.to_string() }.is_ok_and(|id| id == PIN);
        is.then(|| self.pin.clone()).ok_or_else(|| fails(VFW_E_NOT_FOUND))
    }

    fn QueryFilterInfo(&self, to: *mut FILTER_INFO) -> Result<()> {
        let to = unsafe { to.as_mut() }.ok_or_else(|| fails(E_POINTER))?;
        let (name, graph) = {
            let state = self.shared.state();
            (state.name, state.graph as *mut c_void)
        };
        to.achName = name;
        // This one counts.
        to.pGraph = std::mem::ManuallyDrop::new(unsafe { IFilterGraph::from_raw_borrowed(&graph) }.cloned());
        Ok(())
    }

    fn JoinFilterGraph(&self, graph: Ref<IFilterGraph>, name: &PCWSTR) -> Result<()> {
        let mut state = self.shared.state();
        state.graph = graph.as_ref().map_or(0, |g| g.as_raw() as usize);
        state.name = [0; 128];
        if !name.is_null() {
            let wide = unsafe { name.as_wide() };
            state.name.iter_mut().take(127).zip(wide).for_each(|(to, from)| *to = *from);
        }
        Ok(())
    }

    fn QueryVendorInfo(&self) -> Result<PWSTR> {
        Err(fails(E_NOTIMPL))
    }
}

impl IAMFilterMiscFlags_Impl for Filter_Impl {
    fn GetMiscFlags(&self) -> u32 {
        AM_FILTER_MISC_FLAGS_IS_SOURCE.0 as u32
    }
}

const PIN: &str = "Capture";

#[implement(IPin, IAMStreamConfig, IKsPropertySet)]
struct Pin {
    shared: Arc<Shared>,
    /// The filter holds the pin, and not the other way round too.
    filter: Mutex<Option<Free<Weak<IBaseFilter>>>>,
}

impl Pin {
    /// The formats that are offered: once one was chosen, no other.
    fn formats(&self) -> Vec<Format> {
        let state = self.shared.state();
        match state.link.as_ref().map(|link| link.0.format).or(state.chosen) {
            Some(one) => vec![one],
            None => {
                drop(state);
                Format::all()
            }
        }
    }
}

/// Agrees with the pin of another filter on this format, and on the memory for the pictures.
fn connect(me: &IPin, to: &IPin, format: Format) -> Result<Link> {
    let input: IMemInputPin = to.cast()?;
    let kind = Lent::new(&format)?;
    unsafe { to.ReceiveConnection(me, &kind.0)? };
    let bytes = format.bytes() as i32;
    let agree = || -> Result<IMemAllocator> {
        let wants = unsafe { input.GetAllocatorRequirements() }.unwrap_or_default();
        let wanted = ALLOCATOR_PROPERTIES { cBuffers: wants.cBuffers.clamp(3, 16), cbBuffer: wants.cbBuffer.max(bytes), cbAlign: wants.cbAlign.max(1), cbPrefix: wants.cbPrefix.max(0) };
        let try_with = |memory: IMemAllocator| -> Result<IMemAllocator> {
            let got = unsafe { memory.SetProperties(&wanted)? };
            if got.cbBuffer < bytes || got.cBuffers < 1 {
                return Err(fails(E_FAIL));
            }
            unsafe { input.NotifyAllocator(&memory, false)? };
            Ok(memory)
        };
        // Its own memory first, then that of Windows.
        unsafe { input.GetAllocator() }.and_then(try_with).or_else(|_| unsafe { CoCreateInstance(&CLSID_MemoryAllocator, None, CLSCTX_INPROC_SERVER) }.and_then(try_with))
    };
    match agree() {
        Ok(memory) => Ok(Link { pin: to.clone(), input, memory, format }),
        Err(why) => {
            _ = unsafe { to.Disconnect() };
            Err(why)
        }
    }
}

impl IPin_Impl for Pin_Impl {
    fn Connect(&self, to: Ref<IPin>, kind: *const AM_MEDIA_TYPE) -> Result<()> {
        let to = to.as_ref().ok_or(fails(E_POINTER))?;
        {
            let state = self.shared.state();
            if state.link.is_some() {
                return Err(fails(VFW_E_ALREADY_CONNECTED));
            }
            if state.is != State_Stopped {
                return Err(fails(VFW_E_NOT_STOPPED));
            }
        }
        // What is left empty in it can be anything.
        let wanted = unsafe { kind.as_ref() };
        let formats = match wanted {
            Some(wanted) if wanted.formattype != GUID::zeroed() => vec![unsafe { Format::read(wanted) }.ok_or(fails(VFW_E_TYPE_NOT_ACCEPTED))?],
            Some(wanted) if ![GUID::zeroed(), MEDIATYPE_Video].contains(&wanted.majortype) => return Err(fails(VFW_E_TYPE_NOT_ACCEPTED)),
            Some(wanted) if wanted.subtype != GUID::zeroed() => self.formats().into_iter().filter(|f| f.kind() == wanted.subtype).collect(),
            _ => self.formats(),
        };
        let me: IPin = self.to_interface();
        let link = formats.into_iter().find_map(|format| connect(&me, to, format).ok()).ok_or(fails(VFW_E_NO_ACCEPTABLE_TYPES))?;
        self.shared.state().link = Some(Free(link));
        Ok(())
    }

    fn ReceiveConnection(&self, _: Ref<IPin>, _: *const AM_MEDIA_TYPE) -> Result<()> {
        // It gives pictures, and takes none.
        Err(fails(E_UNEXPECTED))
    }

    fn Disconnect(&self) -> Result<()> {
        if self.shared.state().is != State_Stopped {
            return Err(fails(VFW_E_NOT_STOPPED));
        }
        let old = self.shared.state().link.take();
        drop(old);
        Ok(())
    }

    fn ConnectedTo(&self) -> Result<IPin> {
        self.shared.state().link.as_ref().map(|link| link.0.pin.clone()).ok_or(fails(VFW_E_NOT_CONNECTED))
    }

    fn ConnectionMediaType(&self, to: *mut AM_MEDIA_TYPE) -> Result<()> {
        if to.is_null() {
            return Err(fails(E_POINTER));
        }
        let format = self.shared.state().link.as_ref().map(|link| link.0.format).ok_or(fails(VFW_E_NOT_CONNECTED))?;
        unsafe { format.write(to) }
    }

    fn QueryPinInfo(&self, to: *mut PIN_INFO) -> Result<()> {
        let to = unsafe { to.as_mut() }.ok_or(fails(E_POINTER))?;
        let filter = self.filter.lock().ok().and_then(|f| f.as_ref().and_then(|f| f.0.upgrade()));
        to.pFilter = std::mem::ManuallyDrop::new(filter);
        to.dir = PINDIR_OUTPUT;
        to.achName = [0; 128];
        to.achName.iter_mut().zip(PIN.encode_utf16()).for_each(|(to, from)| *to = from);
        Ok(())
    }

    fn QueryDirection(&self) -> Result<PIN_DIRECTION> {
        Ok(PINDIR_OUTPUT)
    }

    fn QueryId(&self) -> Result<PWSTR> {
        text(PIN)
    }

    fn QueryAccept(&self, kind: *const AM_MEDIA_TYPE) -> HRESULT {
        if unsafe { Format::read(kind) }.is_some() { S_OK } else { S_FALSE }
    }

    fn EnumMediaTypes(&self) -> Result<IEnumMediaTypes> {
        Ok(Formats { all: self.formats(), at: AtomicUsize::new(0) }.into())
    }

    fn QueryInternalConnections(&self, _: OutRef<IPin>, _: *mut u32) -> Result<()> {
        Err(fails(E_NOTIMPL))
    }

    fn EndOfStream(&self) -> Result<()> {
        Err(fails(E_UNEXPECTED))
    }

    fn BeginFlush(&self) -> Result<()> {
        Err(fails(E_UNEXPECTED))
    }

    fn EndFlush(&self) -> Result<()> {
        Err(fails(E_UNEXPECTED))
    }

    fn NewSegment(&self, _: i64, _: i64, _: f64) -> Result<()> {
        Ok(())
    }
}

impl IAMStreamConfig_Impl for Pin_Impl {
    fn SetFormat(&self, kind: *const AM_MEDIA_TYPE) -> Result<()> {
        let mut state = self.shared.state();
        if state.is != State_Stopped {
            return Err(fails(VFW_E_NOT_STOPPED));
        }
        if state.link.is_some() {
            return Err(fails(VFW_E_ALREADY_CONNECTED));
        }
        // With nothing the choice is free again.
        state.chosen = match kind.is_null() {
            true => None,
            false => Some(unsafe { Format::read(kind) }.ok_or(fails(VFW_E_TYPE_NOT_ACCEPTED))?),
        };
        Ok(())
    }

    fn GetFormat(&self) -> Result<*mut AM_MEDIA_TYPE> {
        self.formats().first().ok_or(fails(E_FAIL))?.handed()
    }

    fn GetNumberOfCapabilities(&self, count: *mut i32, size: *mut i32) -> Result<()> {
        if count.is_null() || size.is_null() {
            return Err(fails(E_POINTER));
        }
        unsafe { (*count, *size) = (Format::all().len() as i32, size_of::<VIDEO_STREAM_CONFIG_CAPS>() as i32) };
        Ok(())
    }

    fn GetStreamCaps(&self, at: i32, kind: *mut *mut AM_MEDIA_TYPE, caps: *mut u8) -> Result<()> {
        if kind.is_null() || caps.is_null() {
            return Err(fails(E_POINTER));
        }
        let all = Format::all();
        let format = usize::try_from(at).ok().and_then(|at| all.get(at)).ok_or(fails(E_INVALIDARG))?;
        let size = SIZE { cx: format.size.0 as i32, cy: format.size.1 as i32 };
        let bits = format.bytes() as i64 * 8;
        let most = VIDEO_STREAM_CONFIG_CAPS {
            guid: FORMAT_VideoInfo,
            InputSize: size,
            MinCroppingSize: size,
            MaxCroppingSize: size,
            CropGranularityX: 1,
            CropGranularityY: 1,
            CropAlignX: 1,
            CropAlignY: 1,
            MinOutputSize: size,
            MaxOutputSize: size,
            OutputGranularityX: 1,
            OutputGranularityY: 1,
            MinFrameInterval: SECOND / 60,
            MaxFrameInterval: SECOND,
            MinBitsPerSecond: bits as i32,
            MaxBitsPerSecond: (bits * 60).min(i32::MAX.into()) as i32,
            ..Default::default()
        };
        unsafe {
            *kind = format.handed()?;
            caps.cast::<VIDEO_STREAM_CONFIG_CAPS>().write_unaligned(most);
        }
        Ok(())
    }
}

/// `E_PROP_ID_UNSUPPORTED` and `E_PROP_SET_UNSUPPORTED`
const NO_SUCH: HRESULT = HRESULT(0x8007_0490_u32 as i32);
const NO_SUCH_SET: HRESULT = HRESULT(0x8007_0492_u32 as i32);

/// What programs ask to find out whether a pin gives the pictures of a camera.
impl IKsPropertySet_Impl for Pin_Impl {
    fn Set(&self, _: *const GUID, _: u32, _: *const c_void, _: u32, _: *const c_void, _: u32) -> Result<()> {
        Err(fails(E_NOTIMPL))
    }

    fn Get(&self, set: *const GUID, which: u32, _: *const c_void, _: u32, to: *mut c_void, room: u32, wrote: *mut u32) -> Result<()> {
        self.QuerySupported(set, which)?;
        if to.is_null() && wrote.is_null() {
            return Err(fails(E_POINTER));
        }
        let long = size_of::<GUID>() as u32;
        if let Some(wrote) = unsafe { wrote.as_mut() } {
            *wrote = long;
        }
        if !to.is_null() {
            if room < long {
                return Err(fails(E_UNEXPECTED));
            }
            unsafe { to.cast::<GUID>().write_unaligned(PIN_CATEGORY_CAPTURE) };
        }
        Ok(())
    }

    fn QuerySupported(&self, set: *const GUID, which: u32) -> Result<u32> {
        /// `KSPROPERTY_SUPPORT_GET`
        const GET: u32 = 1;
        match unsafe { set.as_ref() } {
            None => Err(fails(E_POINTER)),
            Some(set) if *set != AMPROPSETID_Pin => Err(fails(NO_SUCH_SET)),
            Some(_) if which != AMPROPERTY_PIN_CATEGORY.0 as u32 => Err(fails(NO_SUCH)),
            Some(_) => Ok(GET),
        }
    }
}

/// Goes through `all`: hands `give` each place in the list of the caller and what comes there. Returns how many
/// were handed over.
fn next<T>(at: &AtomicUsize, all: &[T], most: u32, mut give: impl FnMut(usize, &T) -> bool) -> u32 {
    let mut given = 0;
    while given < most as usize {
        let Some(one) = all.get(at.load(Ordering::Relaxed)) else { break };
        if !give(given, one) {
            break;
        }
        at.fetch_add(1, Ordering::Relaxed);
        given += 1;
    }
    given as u32
}

fn told(given: u32, most: u32, to: *mut u32) -> HRESULT {
    if let Some(to) = unsafe { to.as_mut() } {
        *to = given;
    }
    if given == most { S_OK } else { S_FALSE }
}

fn skip(at: &AtomicUsize, count: u32, all: usize) -> Result<()> {
    let to = at.load(Ordering::Relaxed).saturating_add(count as usize);
    at.store(to.min(all), Ordering::Relaxed);
    if to <= all { Ok(()) } else { Err(fails(S_FALSE)) }
}

#[implement(IEnumPins)]
struct Pins {
    pin: IPin,
    at: AtomicUsize,
}

impl IEnumPins_Impl for Pins_Impl {
    fn Next(&self, most: u32, to: *mut Option<IPin>, count: *mut u32) -> HRESULT {
        if to.is_null() || count.is_null() && most != 1 {
            return E_POINTER;
        }
        let given = next(&self.at, std::slice::from_ref(&self.pin), most, |n, pin| {
            unsafe { to.add(n).write(Some(pin.clone())) };
            true
        });
        told(given, most, count)
    }

    fn Skip(&self, count: u32) -> Result<()> {
        skip(&self.at, count, 1)
    }

    fn Reset(&self) -> Result<()> {
        self.at.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumPins> {
        Ok(Pins { pin: self.pin.clone(), at: AtomicUsize::new(self.at.load(Ordering::Relaxed)) }.into())
    }
}

#[implement(IEnumMediaTypes)]
struct Formats {
    all: Vec<Format>,
    at: AtomicUsize,
}

impl IEnumMediaTypes_Impl for Formats_Impl {
    fn Next(&self, most: u32, to: *mut *mut AM_MEDIA_TYPE, count: *mut u32) -> HRESULT {
        if to.is_null() || count.is_null() && most != 1 {
            return E_POINTER;
        }
        let given = next(&self.at, &self.all, most, |n, format| match format.handed() {
            Ok(kind) => {
                unsafe { to.add(n).write(kind) };
                true
            }
            Err(_) => false,
        });
        told(given, most, count)
    }

    fn Skip(&self, count: u32) -> Result<()> {
        skip(&self.at, count, self.all.len())
    }

    fn Reset(&self) -> Result<()> {
        self.at.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumMediaTypes> {
        Ok(Formats { all: self.all.clone(), at: AtomicUsize::new(self.at.load(Ordering::Relaxed)) }.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Writer;
    use crate::memory::tests::TURN;
    use windows::Win32::Media::DirectShow::{IMediaSample, IMemInputPin_Impl};

    /// A program that shows a camera, and takes only one layout.
    #[implement(IPin, IMemInputPin)]
    struct Call {
        takes: GUID,
        agreed: Mutex<Option<Format>>,
        pictures: Mutex<Vec<(Vec<u8>, Option<i64>)>>,
    }

    impl IMemInputPin_Impl for Call_Impl {
        fn GetAllocator(&self) -> Result<IMemAllocator> {
            Err(fails(E_NOTIMPL))
        }
        fn NotifyAllocator(&self, _: Ref<IMemAllocator>, _: BOOL) -> Result<()> {
            Ok(())
        }
        fn GetAllocatorRequirements(&self) -> Result<ALLOCATOR_PROPERTIES> {
            Err(fails(E_NOTIMPL))
        }
        fn Receive(&self, sample: Ref<IMediaSample>) -> Result<()> {
            let sample = sample.as_ref().unwrap();
            let (bytes, mut from, mut to) = unsafe { (std::slice::from_raw_parts(sample.GetPointer()?, sample.GetActualDataLength() as usize).to_vec(), 0, 0) };
            let time = unsafe { sample.GetTime(&mut from, &mut to) }.is_ok().then_some(from);
            self.pictures.lock().unwrap().push((bytes, time));
            Ok(())
        }
        fn ReceiveMultiple(&self, _: *const Option<IMediaSample>, _: i32) -> Result<i32> {
            Err(fails(E_NOTIMPL))
        }
        fn ReceiveCanBlock(&self) -> Result<()> {
            Ok(())
        }
    }

    impl IPin_Impl for Call_Impl {
        fn Connect(&self, _: Ref<IPin>, _: *const AM_MEDIA_TYPE) -> Result<()> {
            Err(fails(E_UNEXPECTED))
        }
        fn ReceiveConnection(&self, _: Ref<IPin>, kind: *const AM_MEDIA_TYPE) -> Result<()> {
            if unsafe { (*kind).subtype } != self.takes {
                return Err(fails(VFW_E_TYPE_NOT_ACCEPTED));
            }
            *self.agreed.lock().unwrap() = unsafe { Format::read(kind) };
            Ok(())
        }
        fn Disconnect(&self) -> Result<()> {
            *self.agreed.lock().unwrap() = None;
            Ok(())
        }
        fn ConnectedTo(&self) -> Result<IPin> {
            Err(fails(VFW_E_NOT_CONNECTED))
        }
        fn ConnectionMediaType(&self, _: *mut AM_MEDIA_TYPE) -> Result<()> {
            Err(fails(VFW_E_NOT_CONNECTED))
        }
        fn QueryPinInfo(&self, _: *mut PIN_INFO) -> Result<()> {
            Err(fails(E_NOTIMPL))
        }
        fn QueryDirection(&self) -> Result<PIN_DIRECTION> {
            Ok(PIN_DIRECTION(0))
        }
        fn QueryId(&self) -> Result<PWSTR> {
            text("In")
        }
        fn QueryAccept(&self, _: *const AM_MEDIA_TYPE) -> HRESULT {
            S_OK
        }
        fn EnumMediaTypes(&self) -> Result<IEnumMediaTypes> {
            Err(fails(E_NOTIMPL))
        }
        fn QueryInternalConnections(&self, _: OutRef<IPin>, _: *mut u32) -> Result<()> {
            Err(fails(E_NOTIMPL))
        }
        fn EndOfStream(&self) -> Result<()> {
            Ok(())
        }
        fn BeginFlush(&self) -> Result<()> {
            Ok(())
        }
        fn EndFlush(&self) -> Result<()> {
            Ok(())
        }
        fn NewSegment(&self, _: i64, _: i64, _: f64) -> Result<()> {
            Ok(())
        }
    }

    fn com() {
        _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    }

    fn only_pin(filter: &IBaseFilter) -> IPin {
        let mut pins = [None, None];
        let mut count = 0;
        assert_eq!(unsafe { filter.EnumPins().unwrap().Next(&mut pins, Some(&mut count)) }, S_FALSE);
        assert_eq!(count, 1);
        pins[0].take().unwrap()
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let begun = Instant::now();
        while !done() {
            assert!(begun.elapsed() < Duration::from_secs(5), "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_program_gets_the_pictures_in_the_layout_it_takes() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        com();
        for layout in Layout::ALL {
            let size = (1920, 1080);
            let writer = Writer::start(PLACE).unwrap();
            let mut picture = vec![200; 1920 * 1080];
            picture.resize(1920 * 1080 * 3 / 2, 90);
            writer.give(size, 60, &picture);

            let filter = camera();
            let pin = only_pin(&filter);
            let wanted = Format { layout, size, long: SECOND / 60 };
            let call = ComObject::new(Call { takes: wanted.kind(), agreed: Mutex::new(None), pictures: Mutex::new(Vec::new()) });
            let input: IPin = call.to_interface();
            unsafe { pin.Connect(&input, None) }.unwrap();
            assert_eq!(*call.agreed.lock().unwrap(), Some(wanted), "the size and speed of Umbercast come first");
            assert!(unsafe { pin.Connect(&input, None) }.is_err());
            thread::sleep(Duration::from_millis(50));
            assert!(call.pictures.lock().unwrap().is_empty(), "nothing before it runs");

            unsafe { filter.Run(0) }.unwrap();
            assert!(unsafe { pin.Disconnect() }.is_err());
            let last = || call.pictures.lock().unwrap().last().map(|p| (p.0.len(), p.0[0]));
            wait("its picture", || last() == Some((wanted.bytes(), 200)));
            // Without Umbercast there is the sign, and with it its pictures again.
            drop(writer);
            wait("the sign", || last() == Some((wanted.bytes(), 32)));
            let writer = Writer::start(PLACE).unwrap();
            writer.give(size, 60, &picture);
            wait("its picture again", || last() == Some((wanted.bytes(), 200)));

            unsafe { filter.Stop() }.unwrap();
            let count = call.pictures.lock().unwrap().len();
            thread::sleep(Duration::from_millis(50));
            assert_eq!(call.pictures.lock().unwrap().len(), count, "nothing after it stopped");
            unsafe { pin.Disconnect() }.unwrap();
            assert!(unsafe { pin.ConnectedTo() }.is_err());
        }
    }

    #[test]
    fn a_program_that_just_lets_go_leaves_nothing_behind() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        com();
        let filter = camera();
        let pin = only_pin(&filter);
        let call = ComObject::new(Call { takes: MEDIASUBTYPE_NV12, agreed: Mutex::new(None), pictures: Mutex::new(Vec::new()) });
        unsafe { pin.Connect(&call.to_interface::<IPin>(), None).unwrap() };
        unsafe { filter.Run(0) }.unwrap();
        wait("a picture", || !call.pictures.lock().unwrap().is_empty());
        let (filter_left, pin_left) = (filter.downgrade().unwrap(), pin.downgrade().unwrap());
        drop(filter);
        assert!(filter_left.upgrade().is_none(), "the filter is gone");
        let count = call.pictures.lock().unwrap().len();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(call.pictures.lock().unwrap().len(), count);
        drop(pin);
        assert!(pin_left.upgrade().is_none(), "and so is its pin");
    }

    #[test]
    fn only_what_it_can_give_is_taken() {
        com();
        let pin = only_pin(&camera());
        let choice: IAMStreamConfig = pin.cast().unwrap();
        let good = Format { layout: Layout::Yuy2, size: (640, 480), long: SECOND / 30 };
        let try_with = |change: &dyn Fn(&mut AM_MEDIA_TYPE, &mut VIDEOINFOHEADER)| {
            let mut kind = Lent::new(&good).unwrap();
            let header = unsafe { &mut *kind.0.pbFormat.cast::<VIDEOINFOHEADER>() };
            change(&mut kind.0, header);
            unsafe { choice.SetFormat(&kind.0) }.is_ok()
        };
        assert!(try_with(&|_, _| ()));
        let now = || unsafe {
            let kind = choice.GetFormat().unwrap();
            let is = Format::read(kind);
            let_go(kind);
            is
        };
        assert_eq!(now(), Some(good));
        assert!(try_with(&|_, h| h.AvgTimePerFrame = 1));
        assert_eq!(now().unwrap().long, SECOND / 60, "not faster than it can be");
        assert!(!try_with(&|_, h| h.bmiHeader.biWidth = 641));
        assert!(!try_with(&|_, h| h.bmiHeader.biWidth = -640));
        assert!(!try_with(&|_, h| h.bmiHeader.biHeight = i32::MIN));
        assert!(!try_with(&|_, h| h.bmiHeader.biHeight = 100_000));
        assert!(!try_with(&|k, _| k.cbFormat = 8));
        assert!(!try_with(&|k, _| k.subtype = GUID::from_u128(7)));
        assert!(!try_with(&|k, _| k.formattype = GUID::from_u128(7)));
        // Every one that it says it has is one it takes.
        let (mut count, mut size) = (0, 0);
        unsafe { choice.GetNumberOfCapabilities(&mut count, &mut size) }.unwrap();
        assert_eq!((count as usize, size as usize), (SIZES.len() * 3, size_of::<VIDEO_STREAM_CONFIG_CAPS>()));
        for at in 0..count {
            let (mut kind, mut caps) = (std::ptr::null_mut(), VIDEO_STREAM_CONFIG_CAPS::default());
            unsafe {
                choice.GetStreamCaps(at, &mut kind, (&raw mut caps).cast()).unwrap();
                assert_eq!(pin.QueryAccept(kind), S_OK);
                assert_eq!((*kind).lSampleSize as i64 * 8, i64::from(caps.MinBitsPerSecond));
                let_go(kind);
            }
        }
        let (mut kind, mut caps) = (std::ptr::null_mut(), VIDEO_STREAM_CONFIG_CAPS::default());
        assert!(unsafe { choice.GetStreamCaps(count, &mut kind, (&raw mut caps).cast()) }.is_err() && kind.is_null());
    }

    #[test]
    fn it_says_that_it_is_a_camera() {
        com();
        let filter = camera();
        assert_eq!(unsafe { filter.GetClassID() }.unwrap(), crate::ID);
        let pin = only_pin(&filter);
        let about: IKsPropertySet = pin.cast().unwrap();
        let (mut kind, mut long) = (GUID::zeroed(), 0);
        unsafe { about.Get(&AMPROPSETID_Pin, AMPROPERTY_PIN_CATEGORY.0 as u32, std::ptr::null(), 0, (&raw mut kind).cast(), 16, &mut long) }.unwrap();
        assert_eq!((kind, long), (PIN_CATEGORY_CAPTURE, 16));
        let mut info = PIN_INFO::default();
        unsafe { pin.QueryPinInfo(&mut info) }.unwrap();
        assert_eq!((unsafe { std::mem::ManuallyDrop::take(&mut info.pFilter) }, info.dir), (Some(filter.clone()), PINDIR_OUTPUT));
        // Windows asks the library for it like this.
        let mut maker = std::ptr::null_mut();
        assert!(unsafe { crate::DllGetClassObject(&crate::ID, &IClassFactory::IID, &mut maker) }.is_ok());
        let maker = unsafe { IClassFactory::from_raw(maker) };
        assert!(unsafe { maker.CreateInstance::<_, IBaseFilter>(None) }.is_ok());
        assert!(unsafe { crate::DllGetClassObject(&GUID::from_u128(1), &IClassFactory::IID, &mut std::ptr::null_mut()) }.is_err());
    }
}
