//! Pictures from files, and texts.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufWriter, Cursor, Seek, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use cosmic_text::fontdb::{FaceInfo, Family, Query};
use cosmic_text::{Attrs, Buffer, Command, FontSystem, Metrics, Placement, Shaping, Stretch, Style, SwashCache, SwashContent, Transform, Weight, Wrap};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageReader, RgbaImage};
use umbercast_core::project::{Align, Size, Text};
use swash::zeno::{Cap, Join, Mask, Stroke};

use crate::gpu::{Gpu, Picture};
use crate::{Result, wrong};

/// The largest side most graphics cards take.
const LARGEST: u32 = 16_384;

/// Reads the first picture of a file, blue first; with `only_size`, nothing but how large it is.
pub(crate) fn decode(file: &Path, only_size: bool) -> Result<(Size, Vec<u8>)> {
    let mut reader = ImageReader::open(file)?.with_guessed_format()?;
    // Checked here, before anything is made: `LARGEST` on each side is more than the library's own limit.
    reader.no_limits();
    let mut decoder = reader.into_decoder().map_err(wrong)?;
    // Cameras do not turn the picture, but say how they were held.
    let held = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut size = decoder.dimensions();
    if matches!(held, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH) {
        size = (size.1, size.0);
    }
    if size.0.max(size.1) > LARGEST || size.0.min(size.1) == 0 {
        return Err(wrong(format!("the picture is {}×{}, more than {LARGEST} on a side", size.0, size.1)));
    }
    if only_size {
        return Ok((size, Vec::new()));
    }
    let mut picture = DynamicImage::from_decoder(decoder).map_err(wrong)?;
    picture.apply_orientation(held);
    let mut pixels = picture.into_rgba8().into_raw();
    for p in pixels.as_chunks_mut::<4>().0 {
        let [r, g, b, a] = [p[0], p[1], p[2], p[3]];
        p.copy_from_slice(&[part(b, a), part(g, a), part(r, a), a]);
    }
    Ok((size, pixels))
}

/// `of` 255, as much of `what`.
fn part(what: u8, of: u8) -> u8 {
    ((u32::from(what) * u32::from(of) + 127) / 255) as u8
}

/// Writes a picture as a PNG.
pub fn save(gpu: &Gpu, picture: &Picture, file: &Path) -> Result<()> {
    let mut to = BufWriter::new(File::create(file)?);
    write(gpu, picture, &mut to, picture.size, false)?;
    Ok(to.flush()?)
}

/// A picture of this size as the bytes of a file: a JPEG or a PNG.
pub fn bytes(gpu: &Gpu, picture: &Picture, size: Size, jpeg: bool) -> Result<Vec<u8>> {
    let mut to = Cursor::new(Vec::new());
    write(gpu, picture, &mut to, size, jpeg)?;
    Ok(to.into_inner())
}

fn write(gpu: &Gpu, picture: &Picture, to: &mut (impl Write + Seek), size: Size, jpeg: bool) -> Result<()> {
    let (mut pixels, solid) = (gpu.pixels(picture)?, picture.opaque || jpeg);
    for p in pixels.as_chunks_mut::<4>().0 {
        let [b, g, r, a] = [p[0], p[1], p[2], p[3]];
        let own = |c: u8| if solid || a == 0 { c } else { ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8 };
        p.copy_from_slice(&[own(r), own(g), own(b), if solid { 255 } else { a }]);
    }
    let whole = RgbaImage::from_raw(picture.size.0, picture.size.1, pixels).ok_or_else(|| wrong("the picture is not whole"))?;
    let mut whole = DynamicImage::from(whole);
    if size != picture.size {
        whole = whole.thumbnail_exact(size.0, size.1);
    }
    let wrote = match (solid, jpeg) {
        (_, true) => JpegEncoder::new_with_quality(to, 90).write_image(&whole.to_rgb8(), size.0, size.1, ExtendedColorType::Rgb8),
        (true, _) => PngEncoder::new(to).write_image(&whole.to_rgb8(), size.0, size.1, ExtendedColorType::Rgb8),
        _ => PngEncoder::new(to).write_image(&whole.to_rgba8(), size.0, size.1, ExtendedColorType::Rgba8),
    };
    wrote.map_err(wrong)
}

/// Any picture that is known: PNG, JPEG, WebP, GIF (its first picture), BMP and TIFF.
pub fn picture(gpu: &Gpu, file: &Path) -> Result<Picture> {
    let (size, pixels) = decode(file, false)?;
    Picture::from_pixels(gpu, size, &pixels, false)
}

pub fn picture_size(file: &Path) -> Result<Size> {
    Ok(decode(file, true)?.0)
}

struct Letters {
    fonts: FontSystem,
    drawn: SwashCache,
}

fn letters() -> MutexGuard<'static, Letters> {
    static LETTERS: OnceLock<Mutex<Letters>> = OnceLock::new();
    let mut letters = LETTERS.get_or_init(|| {
        let mut fonts = FontSystem::new();
        // The usual one: what systems come with, so that a scene looks the same on most of them.
        let there = |name: &&&str| fonts.db().faces().any(|f| f.families.iter().any(|(family, _)| family == **name));
        let usual: &[&str] = if cfg!(target_os = "macos") { &["Helvetica Neue"] } else { &["Noto Sans", "DejaVu Sans", "Liberation Sans", "Open Sans", "Adwaita Sans", "Cantarell", "Ubuntu"] };
        if let Some(usual) = usual.iter().find(there) {
            fonts.db_mut().set_sans_serif_family(*usual);
        }
        Mutex::new(Letters { fonts, drawn: SwashCache::new() })
    }).lock().unwrap();
    // Each letter in each size is kept. While a text gets larger that is a lot, and none of it is needed again.
    if letters.drawn.image_cache.len() + letters.drawn.outline_command_cache.len() > 2000 {
        letters.drawn = SwashCache::new();
    }
    letters
}

/// The font called so. Older programs, OBS among them, call each weight of one by a name of its own, such as
/// "Segoe UI Semibold": then this is the one they mean.
fn font<'a>(fonts: &'a FontSystem, name: &str, bold: bool, italic: bool) -> Option<&'a FaceInfo> {
    let db = fonts.db();
    let (weight, style) = (if bold { Weight::BOLD } else { Weight::NORMAL }, if italic { Style::Italic } else { Style::Normal });
    let family = if name == "sans-serif" { Some(db.family_name(&Family::SansSerif)) } else { db.faces().flat_map(|f| &f.families).map(|(family, _)| family.as_str()).find(|f| f.eq_ignore_ascii_case(name)) };
    let found = family.and_then(|family| db.query(&Query { families: &[Family::Name(family)], weight, stretch: Stretch::Normal, style }));
    let plain = |name: &str| name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    found.and_then(|id| db.face(id)).or_else(|| db.faces().find(|f| plain(&f.post_script_name) == plain(name)))
}

/// The height above and below the line, and of the gap between lines, as parts of the size of the letters.
fn heights(fonts: &mut FontSystem, face: &FaceInfo) -> Option<(f32, f32)> {
    let metrics = fonts.get_font(face.id, face.weight)?.as_swash().metrics(&[]);
    let em = f32::from(metrics.units_per_em).max(1.0);
    Some(((metrics.ascent + metrics.descent) / em, metrics.leading.max(0.0) / em))
}

/// How large the letters of a font are, as a part of the height of its lines. Nothing if it is not installed.
pub fn letters_of(name: &str) -> Option<f32> {
    let fonts = &mut letters().fonts;
    let face = font(fonts, name, false, false)?.clone();
    Some(1.0 / heights(fonts, &face)?.0.max(0.01))
}

/// A letter in its place: the font and which one, and where the pen is for it.
struct Letter {
    key: cosmic_text::CacheKey,
    x: i32,
    y: i32,
}

/// The letters in their places, and how large a picture they need.
fn lay_out(letters: &mut Letters, text: &Text) -> (Vec<Letter>, Size) {
    let Letters { fonts, drawn } = letters;
    // Of one that is not installed, the usual one is taken.
    let face = font(fonts, &text.font, text.bold, text.italic).or_else(|| font(fonts, "sans-serif", text.bold, text.italic)).cloned();
    let (high, gap) = face.as_ref().and_then(|face| heights(fonts, face)).unwrap_or((1.2, 0.0));
    let size = text.size.max(1.0);
    let mut buffer = Buffer::new(fonts, Metrics::new(size, ((high + gap) * size).max(1.0)));
    let mut attrs = Attrs::new().style(if text.italic { Style::Italic } else { Style::Normal });
    if let Some(face) = &face {
        // shortcut: a font without a bold weight stays thin, make it thicker when somebody misses that.
        attrs = attrs.family(Family::Name(&face.families[0].0)).weight(face.weight).stretch(face.stretch);
    }
    let across = match text.across {
        Align::Start => None,
        Align::Middle => Some(cosmic_text::Align::Center),
        Align::End => Some(cosmic_text::Align::End),
    };
    // Half of the outline is outside of the letters.
    let edge = text.outline.map_or(0.0, |o| (o.wide / 2.0).ceil());
    let frame = text.frame.map(|f| ((f.size.0 as f32 - 2.0 * edge).max(1.0), (f.size.1 as f32 - 2.0 * edge).max(1.0)));
    buffer.set_wrap(if text.frame.is_some_and(|f| f.wrap) { Wrap::WordOrGlyph } else { Wrap::None });
    buffer.set_size(frame.map(|f| f.0), None);
    buffer.set_text(&text.spelled(), &attrs, Shaping::Advanced, across);
    buffer.shape_until_scroll(fonts, false);
    let extent = |buffer: &Buffer| buffer.layout_runs().fold((0.0f32, 0.0f32), |(w, h), run| (w.max(run.line_w), h.max(run.line_top + run.line_height)));
    let (wide, high) = extent(&buffer);
    if frame.is_none() && across.is_some() {
        // The lines go by the longest of them.
        buffer.set_size(Some(wide), None);
        buffer.shape_until_scroll(fonts, false);
    }
    let down = frame.map_or(0.0, |(_, room)| match text.down {
        Align::Start => 0.0,
        Align::Middle => (room - high) / 2.0,
        Align::End => room - high,
    });
    let mut all: Vec<Letter> = buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter().map(move |glyph| glyph.physical((edge, edge + (down + run.line_y).round()), 1.0)))
        .map(|at| Letter { key: at.cache_key, x: at.x, y: at.y })
        .collect();
    if let Some(frame) = text.frame {
        return (all, frame.size);
    }
    // Slanted letters and swashes reach over the edges of their box.
    let (mut left, mut top, mut right, mut bottom) = (0, 0, (wide + edge).ceil() as i32, (high + edge).ceil() as i32);
    for letter in &all {
        if let Some(seen) = drawn.get_image(fonts, letter.key) {
            let (x, y, Placement { width, height, .. }) = (letter.x + seen.placement.left, letter.y - seen.placement.top, seen.placement);
            if width > 0 {
                (left, top) = (left.min(x - edge as i32), top.min(y - edge as i32));
                (right, bottom) = (right.max(x + width as i32), bottom.max(y + height as i32));
            }
        }
    }
    all.iter_mut().for_each(|letter| (letter.x, letter.y) = (letter.x - left, letter.y - top));
    let long = |from: i32, to: i32| (to - from + edge as i32).clamp(1, LARGEST as i32) as u32;
    (all, (long(left, right), long(top, bottom)))
}

pub fn text_size(text: &Text) -> Result<Size> {
    Ok(lay_out(&mut letters(), text).1)
}

/// How much of each pixel is covered.
struct Cover {
    size: Size,
    much: Vec<u8>,
}

impl Cover {
    fn new(size: Size) -> Self {
        Self { size, much: vec![0; size.0 as usize * size.1 as usize] }
    }

    /// Where a letter is as well as another, it is not covered twice.
    fn add(&mut self, x: i32, y: i32, placement: Placement, much: &[u8]) {
        each(self.size, x, y, placement, |to, from| self.much[to] = self.much[to].max(much[from]));
    }
}

/// Which pixel of a picture belongs to which of something smaller that is put on it.
fn each(size: Size, x: i32, y: i32, placement: Placement, mut with: impl FnMut(usize, usize)) {
    for row in 0..placement.height as i32 {
        for column in 0..placement.width as i32 {
            let (to_x, to_y) = (x + column, y + row);
            if (0..size.0 as i32).contains(&to_x) && (0..size.1 as i32).contains(&to_y) {
                with(to_y as usize * size.0 as usize + to_x as usize, (row as usize * placement.width as usize) + column as usize);
            }
        }
    }
}

/// Red, green, blue and how much is seen, from 0 to 1.
type Ink = [f32; 4];

fn ink(rgb: [u8; 3], seen: f32) -> Ink {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
    [r, g, b, seen]
}

/// Puts `ink`, where `cover` says, on top of a pixel, which has blue first and is darkened by how much shows through.
fn put(pixel: &mut [u8], [r, g, b, a]: Ink, cover: u8) {
    let a = a * f32::from(cover) / 255.0;
    for (to, from) in pixel.iter_mut().zip([b, g, r, 1.0]) {
        *to = (from * a * 255.0 + f32::from(*to) * (1.0 - a)).round() as u8;
    }
}

/// What the letters are filled with, at each place.
fn filling(text: &Text, size: Size) -> impl Fn(usize) -> Ink {
    let (first, gradient) = (ink(text.rgb, text.seen), text.gradient);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (y, x) = gradient.map_or(0.0, |g| g.degrees).to_radians().sin_cos();
    // From corner to corner, whichever way it goes.
    let long = ((w * x).abs() + (h * y).abs()).max(1.0);
    move |n| {
        let Some(gradient) = gradient else { return first };
        let (column, row) = ((n % size.0 as usize) as f32 + 0.5, (n / size.0 as usize) as f32 + 0.5);
        let along = (((column - w / 2.0) * x + (row - h / 2.0) * y) / long + 0.5).clamp(0.0, 1.0);
        let last = ink(gradient.paint.rgb, gradient.paint.seen);
        std::array::from_fn(|c| first[c] + (last[c] - first[c]) * along)
    }
}

/// `text` as a picture just large enough for it, or as large as its frame.
pub fn text(gpu: &Gpu, text: &Text) -> Result<Picture> {
    let letters = &mut *letters();
    let (all, size) = lay_out(letters, text);
    let Letters { fonts, drawn } = letters;
    let mut pixels = vec![0; size.0 as usize * size.1 as usize * 4];
    if let Some(back) = text.back {
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|p| put(p, ink(back.rgb, back.seen), 255));
    }
    if let Some(outline) = text.outline {
        let mut around = Cover::new(size);
        for letter in &all {
            let Some(path) = drawn.get_outline_commands(fonts, letter.key) else { continue };
            // In a font, up is more.
            let place = Transform::new(1.0, 0.0, 0.0, -1.0, letter.key.x_bin.as_float(), letter.key.y_bin.as_float());
            let path: Vec<Command> = path.iter().map(|c| c.transform(&place)).collect();
            let (much, placement) = Mask::new(&path[..]).style(Stroke::new(outline.wide).join(Join::Round).cap(Cap::Round)).render();
            around.add(letter.x + placement.left, letter.y + placement.top, placement, &much);
        }
        let paint = ink(outline.paint.rgb, outline.paint.seen);
        pixels.as_chunks_mut::<4>().0.iter_mut().zip(&around.much).filter(|(_, much)| **much > 0).for_each(|(p, much)| put(p, paint, *much));
    }
    let (mut inside, mut own) = (Cover::new(size), Vec::new());
    for letter in &all {
        let Some(seen) = drawn.get_image(fonts, letter.key) else { continue };
        let (x, y) = (letter.x + seen.placement.left, letter.y - seen.placement.top);
        if seen.content == SwashContent::Color {
            own.push((x, y, seen.clone()));
        } else {
            inside.add(x, y, seen.placement, &seen.data);
        }
    }
    let fill = filling(text, size);
    pixels.as_chunks_mut::<4>().0.iter_mut().zip(&inside.much).enumerate().filter(|(_, (_, much))| **much > 0).for_each(|(n, (p, much))| put(p, fill(n), *much));
    // Those with colours of their own, as faces have.
    for (x, y, seen) in own {
        each(size, x, y, seen.placement, |to, from| {
            let [r, g, b, a] = [0, 1, 2, 3].map(|c| seen.data[from * 4 + c]);
            put(&mut pixels[to * 4..][..4], ink([r, g, b], text.seen), a);
        });
    }
    Picture::from_pixels(gpu, size, &pixels, false)
}

/// The names of the fonts there are, in order.
/// The file of a font that is installed, and which of those in it is meant. `sans-serif` is the usual one.
pub fn font_file(name: &str, bold: bool) -> Option<(Vec<u8>, u32)> {
    let fonts = &letters().fonts;
    fonts.db().with_face_data(font(fonts, name, bold, false)?.id, |data, index| (data.to_vec(), index))
}

/// A picture that is a part of the program, at most `most` on a side, red first.
pub fn unpack(picture: &[u8], most: u32) -> Option<(Size, Vec<u8>)> {
    let picture = image::load_from_memory(picture).ok()?.thumbnail(most, most).into_rgba8();
    Some((picture.dimensions(), picture.into_raw()))
}

pub fn fonts() -> Vec<String> {
    let letters = letters();
    letters.fonts.db().faces().filter_map(|f| f.families.first()).map(|(name, _)| name.clone()).collect::<BTreeSet<_>>().into_iter().collect()
}

#[cfg(test)]
#[path = "../tests/draw.rs"]
mod tests;
