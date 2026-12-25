//! Pictures from files, and texts.

use std::path::Path;
use std::sync::OnceLock;

use rusty_core::project::{Size, Text};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ};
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
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Error, HSTRING, Interface, Result};
use windows_numerics::Vector2;

use crate::com;
use crate::gpu::{Gpu, Picture};

/// The largest side Direct3D 11 takes.
const LARGEST: u32 = 16_384;

/// Reads the first picture of a file, blue first; with `only_size`, nothing but how large it is.
fn decode(file: &Path, only_size: bool) -> Result<(Size, Vec<u8>)> {
    com();
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let first = decoder.GetFrame(0)?;
        let mut size = (0, 0);
        first.GetSize(&mut size.0, &mut size.1)?;
        if size.0.max(size.1) > LARGEST || size.0.min(size.1) == 0 {
            return Err(Error::new(E_FAIL, format!("the picture is {}×{}, more than {LARGEST} on a side", size.0, size.1)));
        }
        if only_size {
            return Ok((size, Vec::new()));
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&first, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut pixels = vec![0; size.0 as usize * size.1 as usize * 4];
        converter.CopyPixels(std::ptr::null(), size.0 * 4, &mut pixels)?;
        Ok((size, pixels))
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
    fn there_are_fonts() {
        assert!(fonts().iter().any(|f| f == "Segoe UI"));
    }
}
