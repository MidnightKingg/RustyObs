//! Pictures from files, and texts.

use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;

use umbercast_core::project::{Align, Size, Text};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ, GENERIC_WRITE, HGLOBAL};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Graphics::Gdi::{DEFAULT_CHARSET, LOGFONTW};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICBitmapTransformFlipHorizontal, WICBitmapTransformFlipVertical, WICBitmapTransformOptions, WICBitmapTransformRotate0, WICBitmapTransformRotate90, WICBitmapTransformRotate180,
    WICBitmapEncoderNoCache, WICBitmapTransformRotate270, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, PROPVARIANT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STREAM_SEEK_END, STREAM_SEEK_SET};
use windows::core::{BOOL, Error, HSTRING, IUnknown, Interface, Ref, Result, implement};
use windows_numerics::{Matrix3x2, Vector2};

use crate::com;
use crate::gpu::{Gpu, Picture};

/// The largest side Direct3D 11 takes.
const LARGEST: u32 = 16_384;

/// How a photo has to be turned to stand upright: cameras do not turn the picture, but say how they were
/// held.
fn turn(photo: &IWICBitmapFrameDecode) -> WICBitmapTransformOptions {
    let held = || unsafe {
        let mut value = PROPVARIANT::default();
        photo.GetMetadataQueryReader()?.GetMetadataByName(windows::core::w!("System.Photo.Orientation"), &mut value)?;
        u16::try_from(&value)
    };
    // First mirrored, then turned.
    match held().unwrap_or(1) {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
        8 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    }
}

/// Reads the first picture of a file, blue first; with `only_size`, nothing but how large it is.
pub(crate) fn decode(file: &Path, only_size: bool) -> Result<(Size, Vec<u8>)> {
    com();
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let first = decoder.GetFrame(0)?;
        let turn = turn(&first);
        let mut size = (0, 0);
        first.GetSize(&mut size.0, &mut size.1)?;
        let on_its_side = turn.0 & WICBitmapTransformRotate90.0 != 0;
        if on_its_side {
            size = (size.1, size.0);
        }
        if size.0.max(size.1) > LARGEST || size.0.min(size.1) == 0 {
            return Err(Error::new(E_FAIL, format!("the picture is {}×{}, more than {LARGEST} on a side", size.0, size.1)));
        }
        if only_size {
            return Ok((size, Vec::new()));
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&first, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut pixels = vec![0; size.0 as usize * size.1 as usize * 4];
        if turn == WICBitmapTransformRotate0 {
            converter.CopyPixels(std::ptr::null(), size.0 * 4, &mut pixels)?;
        } else {
            let turner = factory.CreateBitmapFlipRotator()?;
            // Read whole first: turned, it would be read anew for each row.
            turner.Initialize(&factory.CreateBitmapFromSource(&converter, WICBitmapCacheOnLoad)?, turn)?;
            turner.CopyPixels(std::ptr::null(), size.0 * 4, &mut pixels)?;
        }
        Ok((size, pixels))
    }
}

/// Writes a picture as a PNG.
pub fn save(gpu: &Gpu, picture: &Picture, file: &Path) -> Result<()> {
    com();
    let stream = unsafe {
        let stream = factory()?.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(file), GENERIC_WRITE.0)?;
        stream
    };
    write(gpu, picture, &stream, picture.size, false)
}

/// A picture of this size as the bytes of a file: a JPEG or a PNG.
pub fn bytes(gpu: &Gpu, picture: &Picture, size: Size, jpeg: bool) -> Result<Vec<u8>> {
    com();
    unsafe {
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        write(gpu, picture, &stream, size, jpeg)?;
        let mut long = 0;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut long))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let (mut bytes, mut read) = (vec![0; long as usize], 0);
        stream.Read(bytes.as_mut_ptr().cast(), long as u32, Some(&mut read)).ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn write(gpu: &Gpu, picture: &Picture, stream: &IStream, size: Size, jpeg: bool) -> Result<()> {
    let (pixels, wide, high) = gpu.read_texture(&picture.texture, |data, pitch, desc| (data.chunks(pitch).flat_map(|row| &row[..desc.Width as usize * 4]).copied().collect::<Vec<u8>>(), desc.Width, desc.Height))?;
    let (is, becomes) = if picture.opaque || jpeg { (GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat24bppBGR) } else { (GUID_WICPixelFormat32bppPBGRA, GUID_WICPixelFormat32bppBGRA) };
    unsafe {
        let factory = factory()?;
        let encoder = factory.CreateEncoder(if jpeg { &GUID_ContainerFormatJpeg } else { &GUID_ContainerFormatPng }, std::ptr::null())?;
        encoder.Initialize(stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or_else(Error::empty)?;
        frame.Initialize(options.as_ref())?;
        frame.SetSize(size.0, size.1)?;
        let mut format = becomes;
        frame.SetPixelFormat(&mut format)?;
        let mut source: IWICBitmapSource = factory.CreateBitmapFromMemory(wide, high, &is, wide * 4, &pixels)?.cast()?;
        if size != (wide, high) {
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&source, size.0, size.1, WICBitmapInterpolationModeFant)?;
            source = scaler.cast()?;
        }
        frame.WriteSource(&WICConvertBitmapSource(&format, &source)?, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()
    }
}

/// Any picture that Windows can read: PNG, JPEG, WebP, GIF (its first picture), BMP and more.
pub fn picture(gpu: &Gpu, file: &Path) -> Result<Picture> {
    let (size, pixels) = decode(file, false)?;
    Picture::from_pixels(gpu, size, &pixels, false)
}

pub fn picture_size(file: &Path) -> Result<Size> {
    Ok(decode(file, true)?.0)
}

struct Letters {
    write: IDWriteFactory,
    draw: ID2D1Factory,
}

// Both are made for several threads.
unsafe impl Send for Letters {}
unsafe impl Sync for Letters {}

fn letters() -> Result<&'static Letters> {
    static LETTERS: OnceLock<Result<Letters>> = OnceLock::new();
    LETTERS
        .get_or_init(|| unsafe { Ok(Letters { write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?, draw: D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)? }) })
        .as_ref()
        .map_err(Clone::clone)
}

/// A font that is installed. Older programs, OBS among them, call each weight of one by a name of its own, such as
/// "Segoe UI Semibold": then this is the one they mean.
fn font(name: &str, bold: bool, italic: bool) -> Result<IDWriteFont> {
    let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let style = if italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
    unsafe {
        let write = &letters()?.write;
        let (mut collection, mut at, mut there) = (None, 0, BOOL(0));
        write.GetSystemFontCollection(&mut collection, false)?;
        let collection = collection.ok_or_else(Error::empty)?;
        collection.FindFamilyName(&HSTRING::from(name), &mut at, &mut there)?;
        if there.as_bool() {
            return collection.GetFontFamily(at)?.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style);
        }
        let mut old = LOGFONTW { lfWeight: weight.0, lfItalic: italic.into(), lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        // The last one stays zero.
        old.lfFaceName[..31].iter_mut().zip(name.encode_utf16()).for_each(|(to, from)| *to = from);
        write.GetGdiInterop()?.CreateFontFromLOGFONT(&old)
    }
}

/// How large the letters of a font are, as a part of the height of its lines. Nothing if it is not installed.
pub fn letters_of(name: &str) -> Option<f32> {
    let mut metrics = DWRITE_FONT_METRICS::default();
    unsafe { font(name, false, false).ok()?.GetMetrics(&mut metrics) };
    Some(f32::from(metrics.designUnitsPerEm) / f32::from(metrics.ascent.saturating_add(metrics.descent).max(1)))
}

fn first_name(of: &IDWriteLocalizedStrings) -> Result<HSTRING> {
    unsafe {
        let mut name = vec![0; of.GetStringLength(0)? as usize + 1];
        of.GetString(0, &mut name)?;
        Ok(HSTRING::from_wide(&name[..name.len() - 1]))
    }
}

/// The letters in their places, how large a picture they need, and where in it they begin.
fn lay_out(text: &Text) -> Result<(IDWriteTextLayout, Size, Vector2)> {
    let what: Vec<u16> = text.spelled().encode_utf16().collect();
    let across = match text.across {
        Align::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
        Align::Middle => DWRITE_TEXT_ALIGNMENT_CENTER,
        Align::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
    };
    // Half of the outline is outside of the letters.
    let edge = text.outline.map_or(0.0, |o| (o.wide / 2.0).ceil());
    unsafe {
        let write = &letters()?.write;
        // Of one that is not installed, Windows takes another.
        let font = font(&text.font, text.bold, text.italic).or_else(|_| font("Segoe UI", text.bold, text.italic))?;
        // The slant and the weight are asked for: Windows makes them if the font has none.
        let weight = if text.bold { DWRITE_FONT_WEIGHT(font.GetWeight().0.max(DWRITE_FONT_WEIGHT_BOLD.0)) } else { font.GetWeight() };
        let style = if text.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
        let format = write.CreateTextFormat(&first_name(&font.GetFontFamily()?.GetFamilyNames()?)?, None, weight, style, font.GetStretch(), text.size, windows::core::w!("en-us"))?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let layout = write.CreateTextLayout(&what, &format, 0.0, 0.0)?;
        if let Some(frame) = text.frame {
            let (w, h) = (frame.size.0 as f32, frame.size.1 as f32);
            if frame.wrap {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            }
            layout.SetMaxWidth((w - 2.0 * edge).max(1.0))?;
            layout.SetMaxHeight((h - 2.0 * edge).max(1.0))?;
            layout.SetTextAlignment(across)?;
            layout.SetParagraphAlignment(match text.down {
                Align::Start => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                Align::Middle => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                Align::End => DWRITE_PARAGRAPH_ALIGNMENT_FAR,
            })?;
            return Ok((layout, frame.size, Vector2 { X: edge, Y: edge }));
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        if text.across != Align::Start {
            // The lines go by the longest of them.
            layout.SetMaxWidth(metrics.widthIncludingTrailingWhitespace)?;
            layout.SetTextAlignment(across)?;
        }
        // Slanted letters and swashes reach over the edges of their box. They are measured from the box that
        // the layout was given, not from the one the letters need.
        let over: DWRITE_OVERHANG_METRICS = layout.GetOverhangMetrics()?;
        let (left, top) = (over.left.max(0.0).ceil() + edge, over.top.max(0.0).ceil() + edge);
        let right = metrics.widthIncludingTrailingWhitespace.max(over.right + layout.GetMaxWidth()).ceil() + edge;
        let bottom = metrics.height.max(over.bottom).ceil() + edge;
        let size = (((left + right) as u32).clamp(1, LARGEST), ((top + bottom) as u32).clamp(1, LARGEST));
        Ok((layout, size, Vector2 { X: left, Y: top }))
    }
}

pub fn text_size(text: &Text) -> Result<Size> {
    Ok(lay_out(text)?.1)
}

fn ink(rgb: [u8; 3], seen: f32) -> D2D1_COLOR_F {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
    D2D1_COLOR_F { r, g, b, a: seen }
}

/// Draws around the letters of a layout.
#[implement(IDWriteTextRenderer)]
struct Outliner {
    factory: ID2D1Factory,
    target: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    wide: f32,
}

impl IDWritePixelSnapping_Impl for Outliner_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
        Ok(BOOL(0))
    }

    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { transform.write(DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() }) };
        Ok(())
    }

    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Outliner_Impl {
    fn DrawGlyphRun(&self, _: *const c_void, x: f32, y: f32, _: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN, _: *const DWRITE_GLYPH_RUN_DESCRIPTION, _: Ref<IUnknown>) -> Result<()> {
        unsafe {
            let run = &*run;
            let Some(face) = &*run.fontFace else { return Ok(()) };
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let offsets = (!run.glyphOffsets.is_null()).then_some(run.glyphOffsets);
            face.GetGlyphRunOutline(run.fontEmSize, run.glyphIndices, Some(run.glyphAdvances), offsets, run.glyphCount, run.isSideways.as_bool(), run.bidiLevel % 2 == 1, &sink)?;
            sink.Close()?;
            self.target.SetTransform(&Matrix3x2 { M11: 1.0, M22: 1.0, M31: x, M32: y, ..Default::default() });
            self.target.DrawGeometry(&path, &self.brush, self.wide, &self.round);
            self.target.SetTransform(&Matrix3x2::identity());
        }
        Ok(())
    }

    fn DrawUnderline(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }

    fn DrawStrikethrough(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }

    fn DrawInlineObject(&self, _: *const c_void, _: f32, _: f32, _: Ref<IDWriteInlineObject>, _: BOOL, _: BOOL, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }
}

/// What the letters are filled with.
unsafe fn filling(target: &ID2D1RenderTarget, text: &Text, size: Size) -> Result<ID2D1Brush> {
    let first = ink(text.rgb, text.seen);
    let Some(gradient) = text.gradient else { return unsafe { target.CreateSolidColorBrush(&first, None)?.cast() } };
    let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: first }, D2D1_GRADIENT_STOP { position: 1.0, color: ink(gradient.paint.rgb, gradient.paint.seen) }];
    let (y, x) = gradient.degrees.to_radians().sin_cos();
    let (w, h) = (size.0 as f32, size.1 as f32);
    // From corner to corner, whichever way it goes.
    let half = ((w * x).abs() + (h * y).abs()) / 2.0;
    let (from, to) = (Vector2 { X: w / 2.0 - x * half, Y: h / 2.0 - y * half }, Vector2 { X: w / 2.0 + x * half, Y: h / 2.0 + y * half });
    unsafe {
        let stops = target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        target.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: from, endPoint: to }, None, &stops)?.cast()
    }
}

/// `text` as a picture just large enough for it, or as large as its frame.
pub fn text(gpu: &Gpu, text: &Text) -> Result<Picture> {
    let (layout, size, at) = lay_out(text)?;
    let texture = gpu.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, None)?;
    let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
    let properties = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    let _turn = gpu.turn();
    unsafe {
        let factory = &letters()?.draw;
        let target = factory.CreateDxgiSurfaceRenderTarget(&texture.cast::<IDXGISurface>()?, &properties)?;
        let brush = filling(&target, text, size)?;
        let outliner = match text.outline {
            Some(outline) => {
                let line = D2D1_STROKE_STYLE_PROPERTIES { lineJoin: D2D1_LINE_JOIN_ROUND, startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, miterLimit: 1.0, ..Default::default() };
                let brush = target.CreateSolidColorBrush(&ink(outline.paint.rgb, outline.paint.seen), None)?;
                Some(IDWriteTextRenderer::from(Outliner { factory: factory.clone(), target: target.clone(), brush, round: factory.CreateStrokeStyle(&line, None)?, wide: outline.wide }))
            }
            None => None,
        };
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        target.BeginDraw();
        target.Clear(text.back.map(|back| ink(back.rgb, back.seen)).as_ref().map(|c| c as *const _));
        let drawn = outliner.map_or(Ok(()), |outliner| layout.Draw(None, &outliner, at.X, at.Y));
        target.DrawTextLayout(at, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        target.EndDraw(None, None)?;
        drawn?;
    }
    Picture::of(gpu, &texture, size, false)
}

/// The names of the fonts there are, in order.
pub fn fonts() -> Vec<String> {
    let list = || -> Result<Vec<String>> {
        let mut collection = None;
        unsafe {
            letters()?.write.GetSystemFontCollection(&mut collection, false)?;
            let collection = collection.ok_or_else(Error::empty)?;
            let name = |n| Ok::<_, Error>(first_name(&collection.GetFontFamily(n)?.GetFamilyNames()?)?.to_string());
            Ok((0..collection.GetFontFamilyCount()).filter_map(|n| name(n).ok()).collect())
        }
    };
    let mut fonts = list().unwrap_or_default();
    fonts.sort();
    fonts
}

#[cfg(test)]
#[path = "tests/draw.rs"]
mod tests;
