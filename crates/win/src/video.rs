//! The pictures and the sound of files, one after another: videos and songs through Windows' own reader,
//! see-through WebM, animated GIF, and slides.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use rusty_core::RATE;
use rusty_core::geometry::{Rect, Turned};
use rusty_core::mix::Frame;
use rusty_core::project::Size;
use rusty_core::transition::Way;
use rusty_core::webm::{Format, Webm};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt32};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Error, GUID, HRESULT, HSTRING, Interface, PCWSTR, Result, w};

use crate::clock::SECOND;
use crate::compose::{Composer, Fill};
use crate::gpu::{Gpu, Picture, Pool};
use crate::{com, draw, media, say};

const PICTURES: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/// What is needed to make pictures. A clone draws with the same.
#[derive(Clone)]
pub struct Tools {
    pub gpu: Gpu,
    pub composer: Arc<Composer>,
}

impl Tools {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self { gpu: gpu.clone(), composer: Arc::new(Composer::new(gpu)?) })
    }
}

/// A picture, and when it is shown. Times count from the beginning of the file, as `clock` does.
pub(crate) struct Shown {
    pub at: i64,
    /// Until the next one; 0 if the file does not say.
    pub long: i64,
    pub picture: Picture,
}

fn wrong(why: impl Into<String>) -> Error {
    Error::new(HRESULT(E_FAIL.0), why.into())
}

/// Why a file cannot be played, in words that say what can be done about it.
pub(crate) fn explain(file: &Path, e: &Error) -> String {
    let name = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
    match e.code() {
        MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE => format!("{name}: this Windows has no decoder for it. Some are free in the Microsoft Store, such as the VP9 Video Extensions."),
        MF_E_UNSUPPORTED_BYTESTREAM_TYPE => format!("{name}: Windows cannot read this kind of file."),
        _ => format!("{name}: {}.", say(e)),
    }
}

/// How large the pictures of a file are, without making any. Nothing if it has none.
pub(crate) fn size(file: &Path) -> Result<Option<Size>> {
    com();
    let mut head = [0; 6];
    if File::open(file)?.read_exact(&mut head).is_ok() && matches!(&head, b"GIF87a" | b"GIF89a") {
        return Gif::open(file).map(|gif| Some(gif.size));
    }
    if let Ok(Some(webm)) = Webm::open(File::open(file)?) {
        return Ok(Some(webm.size));
    }
    let reader = Reader::open(file, None)?;
    // One without pictures has no such stream.
    unsafe { reader.reader.GetNativeMediaType(PICTURES, 0) }.ok().map(|kind| Ok(media::sizes(&kind)?.1)).transpose()
}

/// The pictures of a file.
pub(crate) enum Film {
    Windows(Reader),
    SeeThrough(Box<SeeThrough>),
    Gif(Gif),
    Slide(Slide),
}

impl Film {
    /// Nothing if there are no pictures in the file.
    pub fn open(tools: &Tools, pool: &mut Pool, file: &Path) -> Result<Option<Self>> {
        com();
        if !file.is_file() {
            return Err(wrong("it is not there"));
        }
        let mut head = [0; 6];
        if File::open(file)?.read_exact(&mut head).is_ok() && matches!(&head, b"GIF87a" | b"GIF89a") {
            return Gif::open(file).map(|gif| Some(Self::Gif(gif)));
        }
        // What it cannot make sense of may still be something for Windows.
        if let Ok(Some(webm)) = Webm::open(File::open(file)?) && webm.see_through {
            return Ok(Some(Self::SeeThrough(Box::new(SeeThrough::new(&tools.gpu, webm)?))));
        }
        // On the graphics card if it can. Some only say that they cannot when the first picture is asked for.
        let first = |on: Option<&Gpu>, pool: &mut Pool| -> Result<Option<Reader>> {
            let Some(mut reader) = Reader::pictures(file, on)? else { return Ok(None) };
            if let Some(mut first) = reader.picture(&tools.gpu, pool)? {
                reader.origin = if first.at < LATE { first.at } else { 0 };
                first.at -= reader.origin;
                reader.first = Some(first);
            }
            Ok(Some(reader))
        };
        Ok(first(Some(&tools.gpu), pool).or_else(|_| first(None, pool))?.map(Self::Windows))
    }

    /// How long the file says it is; 0 if it does not.
    pub fn long(&self) -> i64 {
        match self {
            Self::Windows(reader) => reader.long,
            Self::SeeThrough(film) => film.webm.long / 100,
            Self::Gif(gif) => gif.long,
            Self::Slide(slide) => slide.every,
        }
    }

    pub fn next(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Option<Shown>> {
        match self {
            Self::Windows(reader) => match reader.first.take() {
                Some(first) => Ok(Some(first)),
                None => reader.picture(&tools.gpu, pool),
            },
            Self::SeeThrough(film) => film.next(tools, pool),
            Self::Gif(gif) => gif.next(&tools.gpu),
            Self::Slide(slide) => slide.next(tools, pool),
        }
    }

    /// The next picture is the one at `to` or one before it.
    pub fn seek(&mut self, to: i64) -> Result<()> {
        match self {
            Self::Windows(reader) => {
                reader.first = None;
                reader.seek(to)
            }
            Self::SeeThrough(film) => film.seek(to),
            Self::Gif(gif) => {
                (gif.n, gif.at) = (0, 0);
                gif.sheet.fill(0);
                Ok(())
            }
            Self::Slide(slide) => {
                slide.n = 0;
                Ok(())
            }
        }
    }
}

/// Windows' own reader, for the pictures or for the sound of a file.
pub(crate) struct Reader {
    reader: IMFSourceReader,
    long: i64,
    /// What the pictures are like, until that changes.
    kind: Option<IMFMediaType>,
    first: Option<Shown>,
    /// The time of the first picture. An MP4 whose pictures are not stored in the order in which they are
    /// shown begins a few of them late, and says so in a place that Windows does not look at.
    origin: i64,
    on_card: bool,
}

/// What begins later than this is meant to.
const LATE: i64 = SECOND / 4;

impl Reader {
    fn open(file: &Path, on: Option<&Gpu>) -> Result<Self> {
        media::start()?;
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.ok_or_else(Error::empty)?;
            if let Some(gpu) = on {
                let (mut token, mut manager) = (0, None);
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                let manager = manager.ok_or_else(Error::empty)?;
                manager.ResetDevice(gpu.device(), token)?;
                attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
                attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            } else {
                attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            }
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file), &attributes)?;
            let long = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok();
            let long = long.and_then(|long| u64::try_from(&long).ok()).map_or(0, |long| long.min(i64::MAX as u64) as i64);
            Ok(Self { reader, long, kind: None, first: None, origin: 0, on_card: on.is_some() })
        }
    }

    /// Only this stream, turned into `kind`. False if the file has none.
    fn choose(&self, stream: u32, kind: &IMFMediaType) -> Result<bool> {
        unsafe {
            if self.reader.GetNativeMediaType(stream, 0).is_err() {
                return Ok(false);
            }
            self.reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            self.reader.SetStreamSelection(stream, true)?;
            self.reader.SetCurrentMediaType(stream, None, kind)?;
        }
        Ok(true)
    }

    fn pictures(file: &Path, on: Option<&Gpu>) -> Result<Option<Self>> {
        let this = Self::open(file, on)?;
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, if this.on_card { &MFVideoFormat_ARGB32 } else { &MFVideoFormat_RGB32 })?;
            if !this.choose(PICTURES, &kind)? {
                return Ok(None);
            }
            // Windows would make as many pictures a second of them as it takes the file for, which for many
            // files that is not MP4 is only half of them.
            let steps: IMFSourceReaderEx = this.reader.cast()?;
            for n in 0.. {
                let mut step = None;
                if steps.GetTransformForStream(PICTURES, n, None, &mut step).is_err() {
                    break;
                }
                // Only the one that does so knows this.
                _ = step.and_then(|step| step.GetAttributes().ok()).map(|a| a.SetUINT32(&MF_XVP_DISABLE_FRC, 1));
            }
        }
        Ok(Some(this))
    }

    /// The next of the stream that was chosen, its time and how long it is.
    fn next(&mut self, stream: u32) -> Result<Option<(i64, i64, IMFSample)>> {
        loop {
            let (mut flags, mut at, mut sample) = (0, 0, None);
            unsafe { self.reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))? };
            let is = |flag: MF_SOURCE_READER_FLAG| flags & flag.0 as u32 != 0;
            if is(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
                self.kind = None;
            }
            if let Some(sample) = sample {
                let long = unsafe { sample.GetSampleDuration() }.unwrap_or(0);
                return Ok(Some((at, long, sample)));
            }
            if is(MF_SOURCE_READERF_ERROR) {
                return Err(wrong("it is damaged"));
            }
            if is(MF_SOURCE_READERF_ENDOFSTREAM) {
                return Ok(None);
            }
        }
    }

    fn picture(&mut self, gpu: &Gpu, pool: &mut Pool) -> Result<Option<Shown>> {
        let Some((at, long, sample)) = self.next(PICTURES)? else { return Ok(None) };
        let at = at - self.origin;
        let kind = match &self.kind {
            Some(kind) => kind.clone(),
            None => self.kind.insert(unsafe { self.reader.GetCurrentMediaType(PICTURES)? }).clone(),
        };
        if !self.on_card {
            let Some((size, pixels)) = media::pixels(&kind, &sample)? else { return Err(wrong("it is damaged")) };
            let canvas = pool.canvas(gpu, size, true)?;
            unsafe { gpu.context().UpdateSubresource(&canvas.picture.texture, 0, None, pixels.as_ptr().cast(), size.0 * 4, 0) };
            return Ok(Some(Shown { at, long, picture: canvas.picture }));
        }
        let (_, size) = media::sizes(&kind)?;
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut texture: Option<ID3D11Texture2D> = None;
            buffer.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
            let texture = texture.ok_or_else(Error::empty)?;
            let canvas = pool.canvas(gpu, size, true)?;
            let part = D3D11_BOX { left: 0, top: 0, front: 0, right: size.0, bottom: size.1, back: 1 };
            gpu.context().CopySubresourceRegion(&canvas.picture.texture, 0, 0, 0, 0, &texture, buffer.GetSubresourceIndex()?, Some(&part));
            Ok(Some(Shown { at, long, picture: canvas.picture }))
        }
    }

    fn seek(&self, to: i64) -> Result<()> {
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(to)) }
    }
}

/// The sound of a file.
pub(crate) struct Voice {
    reader: Reader,
}

impl Voice {
    /// Nothing if there is no sound in it. `speed` is in percent: if it is not 100, there are fewer or more
    /// samples than `RATE` for each second of the file.
    pub fn open(file: &Path, speed: u32) -> Result<Option<Self>> {
        com();
        let rate = RATE * 100 / speed.max(1);
        let reader = Reader::open(file, None)?;
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            let block = size_of::<Frame>() as u32;
            for (what, value) in [(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32), (&MF_MT_AUDIO_NUM_CHANNELS, 2), (&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate), (&MF_MT_AUDIO_BLOCK_ALIGNMENT, block), (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * block)] {
                kind.SetUINT32(what, value)?;
            }
            Ok(reader.choose(SOUND, &kind)?.then_some(Self { reader }))
        }
    }

    pub fn long(&self) -> i64 {
        self.reader.long
    }

    /// The next piece, and when it is heard.
    pub fn next(&mut self) -> Result<Option<(i64, Vec<Frame>)>> {
        let Some((at, _, sample)) = self.reader.next(SOUND)? else { return Ok(None) };
        let piece = media::with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| {
            let value = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            bytes.as_chunks::<8>().0.iter().map(|b| [value(&b[..4]), value(&b[4..])]).collect()
        })?;
        Ok(Some((at, piece)))
    }

    pub fn seek(&self, to: i64) -> Result<()> {
        self.reader.seek(to)
    }
}

/// Windows' decoder for one of the two pictures that a see-through WebM has for each.
struct Decoder {
    transform: IMFTransform,
    /// How many bytes make a row, and how many rows there are before the colours.
    pitch: u32,
    high: u32,
    done: VecDeque<(i64, IMFSample)>,
}

impl Decoder {
    fn new(format: Format, size: Size) -> Result<Self> {
        media::start()?;
        let subtype = if format == Format::Vp8 { MFVideoFormat_VP80 } else { MFVideoFormat_VP90 };
        let takes = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
        unsafe {
            let found = media::listed(|list, count| MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, Some(&takes), None, list, count))?;
            let transform: IMFTransform = found.first().ok_or_else(|| Error::from_hresult(MF_E_TOPO_CODEC_NOT_FOUND))?.ActivateObject()?;
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            kind.SetUINT64(&MF_MT_FRAME_SIZE, media::pair(size.0, size.1))?;
            transform.SetInputType(0, &kind, 0)?;
            let (pitch, high) = Self::choose(&transform)?;
            Ok(Self { transform, pitch, high, done: VecDeque::new() })
        }
    }

    /// Has it make NV12.
    fn choose(transform: &IMFTransform) -> Result<(u32, u32)> {
        unsafe {
            let mut kinds = (0..).map_while(|n| transform.GetOutputAvailableType(0, n).ok());
            let kind = kinds.find(|k| k.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|s| s == MFVideoFormat_NV12)).ok_or_else(|| Error::from_hresult(MF_E_INVALIDMEDIATYPE))?;
            transform.SetOutputType(0, &kind, 0)?;
            let (wide, high) = media::sizes(&kind)?.0;
            Ok((kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(wide).max(wide), high))
        }
    }

    fn give(&mut self, at: i64, bytes: &[u8]) -> Result<()> {
        unsafe { self.transform.ProcessInput(0, &media::sample(bytes, at, 0)?, 0)? };
        self.take()
    }

    fn take(&mut self) -> Result<()> {
        let (transform, mut shape) = (self.transform.clone(), None);
        loop {
            let sample = media::output_as(&transform, || {
                shape = Some(Self::choose(&transform)?);
                Ok(())
            })?;
            if let Some(shape) = shape.take() {
                (self.pitch, self.high) = shape;
            }
            let Some(sample) = sample else { return Ok(()) };
            self.done.push_back((unsafe { sample.GetSampleTime()? }, sample));
        }
    }

    /// No more comes: what it still has is taken.
    fn end(&mut self) -> Result<()> {
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        self.take()
    }

    fn clear(&mut self) -> Result<()> {
        self.done.clear();
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) }
    }

    /// Hands what was decoded to `with`, if all of a picture of this size is there.
    fn read(&self, sample: &IMFSample, size: Size, with: impl FnOnce(&[u8])) -> Result<()> {
        let there = media::with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| {
            let enough = self.pitch >= size.0 && self.high >= size.1 && bytes.len() >= (self.pitch * (self.high + self.high.div_ceil(2))) as usize;
            if enough {
                with(bytes);
            }
            enough
        })?;
        if there { Ok(()) } else { Err(wrong("its pictures are smaller than it says")) }
    }
}

/// A texture that is filled anew for each picture.
struct Plane(ID3D11Texture2D, ID3D11ShaderResourceView);

impl Plane {
    fn new(gpu: &Gpu, size: Size, format: DXGI_FORMAT) -> Result<Self> {
        let texture = gpu.texture(size, format, D3D11_BIND_SHADER_RESOURCE, None)?;
        let mut view = None;
        unsafe { gpu.device().CreateShaderResourceView(&texture, None, Some(&mut view))? };
        Ok(Self(texture, view.ok_or_else(Error::empty)?))
    }

    fn fill(&self, gpu: &Gpu, bytes: &[u8], pitch: u32) {
        unsafe { gpu.context().UpdateSubresource(&self.0, 0, None, bytes.as_ptr().cast(), pitch, 0) };
    }
}

/// How many pictures wait at most for how see-through they are.
const WAIT: usize = 16;

/// A WebM with a second picture for each that says how opaque it is.
pub(crate) struct SeeThrough {
    webm: Webm<File>,
    color: Decoder,
    solid: Decoder,
    /// The times of pictures without a second one: they are whole.
    whole: VecDeque<i64>,
    planes: [Plane; 3],
    over: bool,
}

impl SeeThrough {
    fn new(gpu: &Gpu, webm: Webm<File>) -> Result<Self> {
        let (size, format) = (webm.size, webm.format);
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let planes = [Plane::new(gpu, size, DXGI_FORMAT_R8_UNORM)?, Plane::new(gpu, half, DXGI_FORMAT_R8G8_UNORM)?, Plane::new(gpu, size, DXGI_FORMAT_R8_UNORM)?];
        Ok(Self { color: Decoder::new(format, size)?, solid: Decoder::new(format, size)?, webm, whole: VecDeque::new(), planes, over: false })
    }

    fn next(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Option<Shown>> {
        loop {
            if let Some(at) = self.color.done.front().map(|(at, _)| *at) {
                self.solid.done.retain(|(t, _)| *t >= at);
                self.whole.retain(|t| *t >= at);
                let there = self.solid.done.front().map(|(t, _)| *t);
                if there.is_some() || self.whole.front() == Some(&at) || self.over || self.color.done.len() > WAIT {
                    return self.join(tools, pool, at, there == Some(at)).map(Some);
                }
            } else if self.over {
                return Ok(None);
            }
            match self.webm.shot()? {
                Some(shot) => {
                    let at = shot.time / 100;
                    self.color.give(at, &shot.color)?;
                    match shot.alpha {
                        Some(solid) => self.solid.give(at, &solid)?,
                        None => self.whole.push_back(at),
                    }
                }
                None => {
                    self.color.end()?;
                    self.solid.end()?;
                    self.over = true;
                }
            }
        }
    }

    fn join(&mut self, tools: &Tools, pool: &mut Pool, at: i64, solid: bool) -> Result<Shown> {
        let (gpu, size, [light, tint, mask]) = (&tools.gpu, self.webm.size, &self.planes);
        if let Some((_, sample)) = self.color.done.pop_front() {
            let (pitch, high) = (self.color.pitch, self.color.high);
            self.color.read(&sample, size, |bytes| {
                light.fill(gpu, bytes, pitch);
                tint.fill(gpu, &bytes[(pitch * high) as usize..], pitch);
            })?;
        }
        if let Some((_, sample)) = self.solid.done.pop_front_if(|_| solid) {
            self.solid.read(&sample, size, |bytes| mask.fill(gpu, bytes, self.solid.pitch))?;
        }
        let canvas = pool.canvas(gpu, size, false)?;
        // shortcut: as BT.709 always, which is what OBS takes videos for that do not say. Read `Colour` in the
        // WebM once one turns up that says otherwise.
        tools.composer.join(&light.1, &tint.1, solid.then_some(&mask.1), &canvas)?;
        Ok(Shown { at, long: 0, picture: canvas.picture })
    }

    fn seek(&mut self, to: i64) -> Result<()> {
        self.webm.seek(to.saturating_mul(100))?;
        self.color.clear()?;
        self.solid.clear()?;
        self.whole.clear();
        self.over = false;
        Ok(())
    }
}

/// An animated GIF. Each of its pictures changes a part of the one before.
pub(crate) struct Gif {
    factory: IWICImagingFactory,
    decoder: IWICBitmapDecoder,
    count: u32,
    n: u32,
    at: i64,
    long: i64,
    size: Size,
    sheet: Vec<u8>,
}

/// A number among what a GIF says about itself or one of its pictures.
fn said(of: &IWICMetadataQueryReader, what: PCWSTR) -> Option<u32> {
    unsafe {
        let mut value = PROPVARIANT::default();
        of.GetMetadataByName(what, &mut value).ok()?;
        PropVariantToUInt32(&value).ok()
    }
}

impl Gif {
    fn open(file: &Path) -> Result<Self> {
        unsafe {
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let about = decoder.GetMetadataQueryReader()?;
            let size = (said(&about, w!("/logscrdesc/Width")).unwrap_or(0), said(&about, w!("/logscrdesc/Height")).unwrap_or(0));
            if size.0.min(size.1) == 0 || size.0.max(size.1) > 8192 {
                return Err(wrong("it is damaged"));
            }
            let count = decoder.GetFrameCount()?;
            let mut this = Self { factory, decoder, count, n: 0, at: 0, long: 0, size, sheet: vec![0; size.0 as usize * size.1 as usize * 4] };
            this.long = (0..count).map(|n| this.about(n).map_or(0, |about| Self::delay(&about))).sum();
            Ok(this)
        }
    }

    fn about(&self, n: u32) -> Result<IWICMetadataQueryReader> {
        unsafe { self.decoder.GetFrame(n)?.GetMetadataQueryReader() }
    }

    fn delay(about: &IWICMetadataQueryReader) -> i64 {
        // Who writes none, or next to none, means what browsers make of it.
        let hundredths = said(about, w!("/grctlext/Delay")).filter(|d| *d > 1).unwrap_or(10);
        i64::from(hundredths) * SECOND / 100
    }

    fn next(&mut self, gpu: &Gpu) -> Result<Option<Shown>> {
        if self.n == self.count {
            return Ok(None);
        }
        let about = self.about(self.n)?;
        let number = |what| said(&about, what).unwrap_or(0) as usize;
        let (left, top, after) = (number(w!("/imgdesc/Left")), number(w!("/imgdesc/Top")), number(w!("/grctlext/Disposal")));
        let (mut wide, mut high, mut part) = (0, 0, Vec::new());
        unsafe {
            let frame = self.decoder.GetFrame(self.n)?;
            frame.GetSize(&mut wide, &mut high)?;
            if wide.max(high) > 8192 {
                return Err(wrong("it is damaged"));
            }
            let converter = self.factory.CreateFormatConverter()?;
            converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            part.resize(wide as usize * high as usize * 4, 0);
            converter.CopyPixels(std::ptr::null(), wide * 4, &mut part)?;
        }
        let before = (after == 3).then(|| self.sheet.clone());
        let row = self.size.0 as usize * 4;
        let from = (left * 4).min(row);
        let lines = |sheet: &mut Vec<u8>, with: &mut dyn FnMut(&mut [u8], &[u8])| {
            for (to, line) in sheet.chunks_exact_mut(row).skip(top).zip(part.chunks_exact(wide.max(1) as usize * 4)) {
                with(&mut to[from..], line);
            }
        };
        // A pixel is there or not: nothing is half see-through.
        lines(&mut self.sheet, &mut |to, line| to.as_chunks_mut::<4>().0.iter_mut().zip(line.as_chunks::<4>().0).filter(|(_, p)| p[3] != 0).for_each(|(to, p)| *to = *p));
        let picture = Picture::from_pixels(gpu, self.size, &self.sheet, false)?;
        match before {
            Some(before) => self.sheet = before,
            None if after == 2 => lines(&mut self.sheet, &mut |to, line| {
                let long = line.len().min(to.len());
                to[..long].fill(0);
            }),
            None => {}
        }
        let (at, long) = (self.at, Self::delay(&about));
        (self.n, self.at) = (self.n + 1, self.at + long);
        Ok(Some(Shown { at, long, picture }))
    }
}

/// One picture of a slide show, and the way to it from the one before.
pub(crate) struct Slide {
    before: Option<Picture>,
    picture: Picture,
    every: i64,
    fade: i64,
    n: i64,
}

impl Slide {
    /// Pictures a second while one goes over to the next.
    const RATE: i64 = 60;

    /// `size` is that of the slide show: the picture is in the middle of it, as large as it can be.
    pub fn open(tools: &Tools, pool: &mut Pool, file: &Path, size: Size, before: Option<Picture>, every: i64, fade: i64) -> Result<Self> {
        let picture = draw::picture(&tools.gpu, file)?;
        let canvas = pool.canvas(&tools.gpu, size, false)?;
        let rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32).fitting(picture.size.0 as f32, picture.size.1 as f32);
        tools.composer.paint(&canvas, size, std::iter::once((Fill::Picture(&picture, Rect::new(0.0, 0.0, 1.0, 1.0)), Turned { rect, degrees: 0.0 }, 1.0)))?;
        Ok(Self { fade: if before.is_some() { fade } else { 0 }, before, picture: canvas.picture, every, n: 0 })
    }

    /// What it is in the end.
    pub fn whole(&self) -> Picture {
        self.picture.clone()
    }

    fn next(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Option<Shown>> {
        let at = (self.n * SECOND / Self::RATE).min(self.fade);
        if self.n > 0 && (self.n - 1) * SECOND / Self::RATE >= self.fade {
            return Ok(None);
        }
        self.n += 1;
        let picture = match &self.before {
            Some(before) if at < self.fade => {
                let canvas = pool.canvas(&tools.gpu, self.picture.size, false)?;
                tools.composer.cross(&Way::Fade, at as f32 / self.fade as f32, before, &self.picture, &canvas)?;
                canvas.picture
            }
            _ => self.picture.clone(),
        };
        Ok(Some(Shown { at, long: if at < self.fade { 0 } else { self.every - at }, picture }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gif_with_a_picture_as_large_as_the_memory_is_refused() {
        media::start().unwrap();
        let file = std::env::temp_dir().join(format!("rusty-win-{}-large.gif", std::process::id()));
        // One of 20000 x 20000 in one of 1 x 1.
        let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0".to_vec();
        gif.extend([0x20, 0x4E, 0x20, 0x4E, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
        std::fs::write(&file, gif).unwrap();
        let got = Gif::open(&file).and_then(|mut gif| gif.next(&Gpu::new().unwrap()));
        let why = got.err().unwrap();
        assert!(why.message().contains("damaged"), "{why:?}");
        std::fs::remove_file(file).unwrap();
    }
}
