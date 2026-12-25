//! Pictures from files, and texts.

use std::path::Path;
use std::sync::OnceLock;

use rusty_core::project::{Size, Text};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_MULTI_THREADED, D2D1_RENDER_TARGET_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_OVERHANG_METRICS,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode, IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICBitmapTransformFlipHorizontal, WICBitmapTransformFlipVertical, WICBitmapTransformOptions, WICBitmapTransformRotate0, WICBitmapTransformRotate90, WICBitmapTransformRotate180,
    WICBitmapEncoderNoCache, WICBitmapTransformRotate270, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Error, HSTRING, Interface, Result};
use windows_numerics::Vector2;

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
    let (pixels, wide, high) = gpu.read_texture(&picture.texture, |data, pitch, desc| (data.chunks(pitch).flat_map(|row| &row[..desc.Width as usize * 4]).copied().collect::<Vec<u8>>(), desc.Width, desc.Height))?;
    let (is, becomes) = if picture.opaque { (GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat24bppBGR) } else { (GUID_WICPixelFormat32bppPBGRA, GUID_WICPixelFormat32bppBGRA) };
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(file), GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or_else(Error::empty)?;
        frame.Initialize(options.as_ref())?;
        frame.SetSize(wide, high)?;
        let mut format = becomes;
        frame.SetPixelFormat(&mut format)?;
        let source = factory.CreateBitmapFromMemory(wide, high, &is, wide * 4, &pixels)?;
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

/// The letters in their places, how large a picture they need, and where in it they begin.
fn lay_out(text: &Text) -> Result<(IDWriteTextLayout, Size, Vector2)> {
    let what: Vec<u16> = text.text.encode_utf16().collect();
    let weight = if text.bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let style = if text.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
    unsafe {
        let write = &letters()?.write;
        let format = write.CreateTextFormat(&HSTRING::from(&text.font), None, weight, style, DWRITE_FONT_STRETCH_NORMAL, text.size, windows::core::w!("en-us"))?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let layout = write.CreateTextLayout(&what, &format, 0.0, 0.0)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        // Slanted letters and swashes reach over the edges of their box.
        let over: DWRITE_OVERHANG_METRICS = layout.GetOverhangMetrics()?;
        let (left, top) = (over.left.max(0.0).ceil(), over.top.max(0.0).ceil());
        let right = metrics.widthIncludingTrailingWhitespace.max(over.right).ceil();
        let bottom = metrics.height.max(over.bottom).ceil();
        let size = (((left + right) as u32).clamp(1, LARGEST), ((top + bottom) as u32).clamp(1, LARGEST));
        Ok((layout, size, Vector2 { X: left, Y: top }))
    }
}

pub fn text_size(text: &Text) -> Result<Size> {
    Ok(lay_out(text)?.1)
}

/// `text` as a picture just large enough for it.
pub fn text(gpu: &Gpu, text: &Text) -> Result<Picture> {
    let (layout, size, at) = lay_out(text)?;
    let texture = gpu.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, None)?;
    let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
    let properties = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    let _turn = gpu.turn();
    unsafe {
        let target = letters()?.draw.CreateDxgiSurfaceRenderTarget(&texture.cast::<IDXGISurface>()?, &properties)?;
        let [r, g, b] = text.rgb.map(|c| f32::from(c) / 255.0);
        let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a: 1.0 }, None)?;
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        target.BeginDraw();
        target.Clear(None);
        target.DrawTextLayout(at, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        target.EndDraw(None, None)?;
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
            let name = |n| -> Result<String> {
                let names = collection.GetFontFamily(n)?.GetFamilyNames()?;
                let mut buffer = vec![0; names.GetStringLength(0)? as usize + 1];
                names.GetString(0, &mut buffer)?;
                Ok(crate::narrow(&buffer))
            };
            Ok((0..collection.GetFontFamilyCount()).filter_map(|n| name(n).ok()).collect())
        }
    };
    let mut fonts = list().unwrap_or_default();
    fonts.sort();
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{Composer, Fill};
    use rusty_core::geometry::{Rect, Turned};

    #[test]
    fn a_text_is_as_large_as_its_letters() {
        let gpu = Gpu::new().unwrap();
        let of = |what: &str, size: f32| text(&gpu, &Text { text: what.into(), size, ..Text::default() }).unwrap();
        let (one, two, large) = (of("Hello", 40.0), of("Hello\nyou", 40.0), of("Hello", 80.0));
        assert!(one.size.0 > 60 && one.size.0 < 140, "{:?}", one.size);
        assert_eq!((two.size.1 as f32 / one.size.1 as f32).round(), 2.0);
        assert!(large.size.0 > one.size.0 * 19 / 10);
        assert_eq!(of("", 40.0).size.0, 1);
        // White letters on nothing.
        let canvas = gpu.canvas(one.size).unwrap();
        let whole = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
        let layers = [(Fill::Color([0, 0, 255]), whole, 1.0), (Fill::Picture(&one, whole.rect), whole, 1.0)];
        Composer::new(&gpu).unwrap().paint(&canvas, (1, 1), layers.into_iter()).unwrap();
        let pixels = gpu.read(&canvas).unwrap();
        let (white, blue) = (pixels.chunks(4).filter(|p| p[..3] == [255; 3]).count(), pixels.chunks(4).filter(|p| p[..3] == [255, 0, 0]).count());
        assert!(white > 100 && blue > white, "{white} and {blue}");
    }

    #[test]
    fn a_picture_is_saved_and_read_again() {
        let gpu = Gpu::new().unwrap();
        let file = std::env::temp_dir().join(format!("rusty-win-save-{}.png", std::process::id()));
        // Red, and a green of which half shows through: darkened by as much.
        let pixels = [0, 0, 255, 255, 0, 128, 0, 128];
        for (opaque, read) in [(false, pixels), (true, [0, 0, 255, 255, 0, 128, 0, 255])] {
            save(&gpu, &Picture::from_pixels(&gpu, (2, 1), &pixels, opaque).unwrap(), &file).unwrap();
            assert_eq!(decode(&file, false).unwrap(), ((2, 1), read.to_vec()), "{opaque}");
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_picture_that_is_none_says_so() {
        let gpu = Gpu::new().unwrap();
        let file = std::env::temp_dir().join(format!("rusty-win-{}.png", std::process::id()));
        std::fs::write(&file, b"not a picture").unwrap();
        assert!(picture(&gpu, &file).is_err());
        // Two by one pixels, red and half blue, as BMP.
        let mut bmp = b"BM\x3e\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x02\0\0\0\x01\0\0\0\x01\0\x20\0".to_vec();
        bmp.extend([0; 24]);
        bmp.extend([0, 0, 255, 255, 255, 0, 0, 255]);
        std::fs::write(&file, bmp).unwrap();
        assert_eq!(picture(&gpu, &file).unwrap().size, (2, 1));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_photo_stands_upright() {
        let file = std::env::temp_dir().join(format!("rusty-win-photo-{}.tif", std::process::id()));
        // Two by two grey pixels, and how the camera was held.
        for (held, upright) in [(1, [0, 85, 170, 255]), (2, [85, 0, 255, 170]), (3, [255, 170, 85, 0]), (4, [170, 255, 0, 85]), (5, [0, 170, 85, 255]), (6, [170, 0, 255, 85]), (7, [255, 85, 170, 0]), (8, [85, 255, 0, 170])] {
            let mut tiff = b"II*\0\x08\0\0\0\x0A\0".to_vec();
            for (tag, value) in [(256u16, 2u32), (257, 2), (258, 8), (259, 1), (262, 1), (273, 134), (274, held), (277, 1), (278, 2), (279, 4)] {
                tiff.extend([&tag.to_le_bytes()[..], &[3, 0, 1, 0, 0, 0], &value.to_le_bytes()].concat());
            }
            tiff.extend([0, 0, 0, 0, 0, 85, 170, 255]);
            std::fs::write(&file, tiff).unwrap();
            let (size, pixels) = decode(&file, false).unwrap();
            assert_eq!((size, pixels.chunks(4).map(|p| p[0]).collect::<Vec<_>>()), ((2, 2), upright.to_vec()), "held {held}");
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn there_are_fonts() {
        assert!(fonts().iter().any(|f| f == "Segoe UI"));
    }
}
