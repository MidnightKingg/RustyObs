//! What filters do to pictures, and the way from one scene to the next, on the graphics card.

use std::collections::VecDeque;

use rusty_core::cube::Cube;
use rusty_core::filter::{Kind, Mask};
use rusty_core::project::Size;
use rusty_core::transition::{Shape, Way};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_UNORM;
use windows::core::{Error, HRESULT, Result};

use crate::clock::SECOND;
use crate::compose::Composer;
use crate::draw;
use crate::gpu::{Canvas, Constants, Gpu, Picture, Stage, bytes, compile};

const SHADERS: &str = include_str!("filter.hlsl");
/// The largest file that is read as a colour table.
const LARGEST: u64 = 100 << 20;
/// How much memory pictures that are shown later may take, for each filter that does so.
const KEPT: u64 = 1 << 30;

/// As the shader has it.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Set {
    a: [f32; 4],
    b: [f32; 4],
    colors: [[f32; 4]; 4],
    kind: i32,
    how: i32,
    made: [f32; 2],
}

pub(crate) struct Filters {
    change: ID3D11PixelShader,
    cross: ID3D11PixelShader,
    around: ID3D11SamplerState,
    set: Constants<Set>,
}

/// A colour table on the graphics card.
#[derive(Clone)]
pub struct Table {
    view: ID3D11ShaderResourceView,
    edge: usize,
}

/// What a filter needs from a file.
#[derive(Clone)]
pub enum Extra {
    Picture(Picture),
    Table(Table),
}

unsafe impl Send for Extra {}
unsafe impl Sync for Extra {}

/// What a filter keeps from one picture to the next.
#[derive(Default)]
pub struct Slot {
    canvas: Option<Canvas>,
    /// Pictures that are shown later, and since when they are there.
    past: VecDeque<(i64, Canvas)>,
}

impl Filters {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let pixel = |name| {
            let code = compile(SHADERS, name, Stage::Pixel)?;
            let mut shader = None;
            unsafe { gpu.device().CreatePixelShader(bytes(&code), None, Some(&mut shader))? };
            shader.ok_or_else(Error::empty)
        };
        let wrap = D3D11_TEXTURE_ADDRESS_WRAP;
        let desc = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: wrap, AddressV: wrap, AddressW: wrap, ..Default::default() };
        let mut around = None;
        unsafe { gpu.device().CreateSamplerState(&desc, Some(&mut around))? };
        Ok(Self { change: pixel("change")?, cross: pixel("cross_over")?, around: around.ok_or_else(Error::empty)?, set: Constants::new(gpu, 1)? })
    }
}

fn wrong(why: String) -> Error {
    Error::new(HRESULT(E_FAIL.0), why)
}

impl Extra {
    /// Reads the file of a filter. Nothing if it needs none, or none is chosen yet.
    pub fn read(gpu: &Gpu, kind: &Kind) -> Option<Result<Self>> {
        let file = kind.file().filter(|f| !f.as_os_str().is_empty())?;
        if let Kind::Mask { .. } = kind {
            return Some(draw::picture(gpu, file).map(Self::Picture));
        }
        let table = || {
            let cube = if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("cube")) {
                if std::fs::metadata(file)?.len() > LARGEST {
                    return Err(wrong("the file is too large for a color table".into()));
                }
                Cube::parse(&String::from_utf8_lossy(&std::fs::read(file)?))
            } else {
                let (size, pixels) = draw::decode(file, false)?;
                Cube::from_picture(size, &pixels)
            };
            Table::new(gpu, &cube.map_err(wrong)?)
        };
        Some(table().map(Self::Table))
    }
}

impl Table {
    fn new(gpu: &Gpu, cube: &Cube) -> Result<Self> {
        let colors: Vec<u16> = cube.colors.iter().flat_map(|[r, g, b]| [*r, *g, *b, 1.0]).map(|c| (c * 65_535.0).round() as u16).collect();
        let edge = cube.edge as u32;
        let desc = D3D11_TEXTURE3D_DESC { Width: edge, Height: edge, Depth: edge, MipLevels: 1, Format: DXGI_FORMAT_R16G16B16A16_UNORM, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default() };
        let first = D3D11_SUBRESOURCE_DATA { pSysMem: colors.as_ptr().cast(), SysMemPitch: edge * 8, SysMemSlicePitch: edge * edge * 8 };
        let (mut texture, mut view) = (None, None);
        unsafe {
            gpu.device().CreateTexture3D(&desc, Some(&first), Some(&mut texture))?;
            gpu.device().CreateShaderResourceView(&texture.ok_or_else(Error::empty)?, None, Some(&mut view))?;
        }
        Ok(Self { view: view.ok_or_else(Error::empty)?, edge: cube.edge })
    }
}

fn rgb(color: [u8; 3]) -> [f32; 3] {
    color.map(|c| f32::from(c) / 255.0)
}

/// Contrast around the middle, brightness, saturation, the turn of the hue, and two colours, in one table.
fn table_of(contrast: f32, brightness: f32, saturation: f32, hue: f32, multiply: [u8; 3], add: [u8; 3]) -> [[f32; 4]; 4] {
    const GREY: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let steep = if contrast < 0.0 { 1.0 / (1.0 - contrast) } else { contrast + 1.0 };
    let rise = 0.5 - 0.5 * steep + brightness;
    let (sin, cos) = hue.to_radians().sin_cos();
    let third = 1.0 / 3.0;
    let (even, odd) = (third * (1.0 - cos), third.sqrt() * sin);
    // Around the line on which the greys are.
    let turned = [[cos + even, even - odd, even + odd], [even + odd, cos + even, even - odd], [even - odd, even + odd, cos + even]];
    let vivid = |to: usize, from: usize| GREY[from] * -saturation + if to == from { 1.0 + saturation } else { 0.0 };
    let (multiply, add) = (rgb(multiply), rgb(add));
    let mut table = [[0.0; 4]; 4];
    for (to, row) in table.iter_mut().take(3).enumerate() {
        for (from, cell) in row.iter_mut().take(3).enumerate() {
            *cell = (0..3).map(|by| turned[to][by] * vivid(by, from)).sum::<f32>() * steep * multiply[to];
        }
        // It rises all colours alike, and what is alike stays so when it is turned.
        row[3] = rise * multiply[to] + add[to];
    }
    table[3][3] = 1.0;
    table
}

impl Set {
    /// How the shader is told to do this to a picture of this size, and how large what comes out is.
    fn new(kind: &Kind, size: Size, extra: Option<&Extra>, time: i64) -> Option<(Self, Size)> {
        let (wide, high) = (size.0 as f32, size.1 as f32);
        let mut set = Self::default();
        let mut made = size;
        set.kind = match *kind {
            Kind::Crop { left, top, right, bottom } => {
                let left_of = |long: f32, from: f32, to: f32| (long - from.round() - to.round()).clamp(1.0, 16_384.0) as u32;
                made = (left_of(wide, left, right), left_of(high, top, bottom));
                set.a = [left.round(), top.round(), 0.0, 0.0];
                0
            }
            Kind::Color { gamma, contrast, brightness, saturation, hue, opacity, multiply, add } => {
                set.a = [if gamma < 0.0 { 1.0 - gamma } else { 1.0 / (gamma + 1.0) }, opacity, 0.0, 0.0];
                set.colors = table_of(contrast, brightness, saturation, hue, multiply, add);
                1
            }
            Kind::ChromaKey { rgb: key, similarity, smoothness, spill } => {
                let [r, g, b] = rgb(key);
                set.a = [-0.100644 * r - 0.338572 * g + 0.439216 * b, 0.439216 * r - 0.398942 * g - 0.040274 * b, similarity / 1000.0, smoothness / 1000.0];
                set.b[0] = spill / 1000.0;
                2
            }
            Kind::ColorKey { rgb: key, similarity, smoothness } => {
                let [r, g, b] = rgb(key);
                (set.a, set.b) = ([similarity / 1000.0, smoothness / 1000.0, 0.0, 0.0], [r, g, b, 0.0]);
                3
            }
            Kind::LumaKey { least, most, soft_least, soft_most } => {
                set.a = [least, most, soft_least, soft_most];
                4
            }
            Kind::Sharpen { amount } => {
                set.a[0] = amount;
                5
            }
            Kind::Scroll { across, down, repeat } => {
                let seconds = time as f64 / SECOND as f64;
                let part = |speed: f32, long: f32| {
                    let along = f64::from(speed) * seconds / f64::from(long);
                    // Without repeating, it comes in on one side and goes out on the other.
                    (if repeat { along.rem_euclid(1.0) } else { (along + 1.0).rem_euclid(2.0) - 1.0 }) as f32
                };
                (set.a[0], set.a[1], set.how) = (part(across, wide), part(down, high), repeat.into());
                6
            }
            Kind::Mask { how, rgb: tint, opacity, stretch, .. } => {
                let Some(Extra::Picture(mask)) = extra else { return None };
                let (across, down) = (wide / mask.size.0 as f32, high / mask.size.1 as f32);
                let scale = across.min(down);
                (set.a[0], set.a[1]) = if stretch { (1.0, 1.0) } else { (across / scale, down / scale) };
                let [r, g, b] = rgb(tint);
                set.b = [r, g, b, opacity];
                set.how = Mask::ALL.iter().position(|(m, _)| *m == how)? as i32;
                7
            }
            Kind::Lut { amount, .. } => {
                let Some(Extra::Table(table)) = extra else { return None };
                set.a = [amount, table.edge as f32, 0.0, 0.0];
                8
            }
            Kind::Scale { width, height, .. } => {
                made = (width.max(1.0) as u32, height.max(1.0) as u32);
                9
            }
            _ => return None,
        };
        set.made = [made.0 as f32, made.1 as f32];
        Some((set, made))
    }
}

impl Composer {
    /// `from` with this done to it. The picture is kept in `slot`, and is another one after the next call.
    pub fn filter(&self, from: &Picture, kind: &Kind, extra: Option<&Extra>, time: i64, slot: &mut Slot) -> Result<Picture> {
        if let Kind::Delay { millis } = kind {
            // Two less: a picture is not always due to the very moment.
            return self.delay(from, i64::from(*millis as i32 - 2) * (SECOND / 1000), time, slot);
        }
        let Some((set, size)) = Set::new(kind, from.size, extra, time) else { return Ok(from.clone()) };
        let to = self.sheet(&mut slot.canvas, size)?;
        if let Kind::Scale { pixels: false, .. } = kind {
            self.scale(from, &to)?;
            return Ok(to.picture);
        }
        let _turn = self.gpu.turn();
        let context = self.gpu.context();
        self.filters.set.set(context, &set)?;
        unsafe {
            match extra {
                Some(Extra::Picture(p)) => context.PSSetShaderResources(1, Some(&[Some(p.view.clone())])),
                Some(Extra::Table(t)) => context.PSSetShaderResources(2, Some(&[Some(t.view.clone())])),
                None => {}
            }
            context.PSSetSamplers(1, Some(&[Some(self.filters.around.clone())]));
        }
        self.cover(&self.filters.change, from, &to)?;
        self.done();
        Ok(to.picture)
    }

    /// The sheet in `slot`, a new one if there is none of this size.
    fn sheet(&self, slot: &mut Option<Canvas>, size: Size) -> Result<Canvas> {
        if slot.as_ref().is_none_or(|c| c.picture.size != size) {
            *slot = Some(self.gpu.sheet(size)?);
        }
        slot.clone().ok_or_else(Error::empty)
    }

    /// The picture as it was so long ago, or the oldest there is.
    fn delay(&self, from: &Picture, long: i64, time: i64, slot: &mut Slot) -> Result<Picture> {
        if slot.past.front().is_some_and(|(_, c)| c.picture.size != from.size) || slot.past.back().is_some_and(|(t, _)| *t > time) {
            slot.past.clear();
        }
        // The one before the first that is too young.
        let mut spare = None;
        while slot.past.get(1).is_some_and(|(t, _)| *t <= time - long) || slot.past.len() as u64 * u64::from(from.size.0) * u64::from(from.size.1) * 4 > KEPT {
            spare = slot.past.pop_front().map(|(_, c)| c);
        }
        if slot.past.back().is_none_or(|(t, _)| *t < time) {
            let new = self.sheet(&mut spare, from.size)?;
            self.scale(from, &new)?;
            slot.past.push_back((time, new));
        }
        while slot.past.get(1).is_some_and(|(t, _)| *t <= time - long) {
            slot.past.pop_front();
        }
        Ok(slot.past.front().map_or_else(|| from.clone(), |(_, c)| c.picture.clone()))
    }

    /// Draws on `on` what is seen when the way from one picture to the other is `along` of 1. All three are
    /// of the same size.
    pub fn cross(&self, way: &Way, along: f32, from: &Picture, to: &Picture, on: &Canvas) -> Result<()> {
        let mut set = Set { a: [along, 0.0, 0.0, 0.0], ..Set::default() };
        match way {
            Way::Cut | Way::Fade | Way::Stinger { .. } => {}
            Way::Slide { to } | Way::Swipe { to, .. } => {
                (set.b[0], set.b[1]) = to.direction();
                set.kind = if let Way::Slide { .. } = way { 1 } else { 2 };
                set.how = i32::from(matches!(way, Way::Swipe { inwards: true, .. }));
            }
            Way::Color { rgb: color, at } => {
                let [r, g, b] = rgb(*color);
                (set.kind, set.a[1], set.b) = (3, *at, [r, g, b, 1.0]);
            }
            Way::Luma { shape, soft, invert } => {
                set.how = Shape::ALL.iter().position(|(s, _)| s == shape).unwrap_or(0) as i32;
                (set.kind, set.a[1], set.a[2]) = (4, *soft, f32::from(u8::from(*invert)));
            }
        }
        let _turn = self.gpu.turn();
        let context = self.gpu.context();
        self.filters.set.set(context, &set)?;
        unsafe { context.PSSetShaderResources(1, Some(&[Some(to.view.clone())])) };
        self.cover(&self.filters.cross, from, on)?;
        self.done();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rusty_core::transition::Side;

    use super::*;

    struct Lab {
        gpu: Gpu,
        composer: Composer,
    }

    impl Lab {
        fn new() -> Self {
            let gpu = Gpu::new().unwrap();
            Self { composer: Composer::new(&gpu).unwrap(), gpu }
        }

        /// A picture of these colours, red first, each a pixel, in rows of `wide`.
        fn picture(&self, wide: u32, colors: &[[u8; 4]]) -> Picture {
            let pixels: Vec<u8> = colors.iter().flat_map(|[r, g, b, a]| [*b, *g, *r, *a]).collect();
            Picture::from_pixels(&self.gpu, (wide, colors.len() as u32 / wide), &pixels, false).unwrap()
        }

        fn read(&self, picture: Picture) -> Vec<[u8; 4]> {
            self.gpu.read_texture(&picture.texture, |data, pitch, desc| data.chunks(pitch).take(desc.Height as usize).flat_map(|row| row[..desc.Width as usize * 4].chunks(4)).map(|p| [p[2], p[1], p[0], p[3]]).collect()).unwrap()
        }

        fn after(&self, from: &Picture, kind: &Kind, extra: Option<&Extra>) -> Vec<[u8; 4]> {
            self.read(self.composer.filter(from, kind, extra, 0, &mut Slot::default()).unwrap())
        }
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const GREY: [u8; 4] = [128, 128, 128, 255];
    const NONE: [u8; 4] = [0; 4];

    fn near(one: [u8; 4], two: [u8; 4]) -> bool {
        one.iter().zip(two).all(|(a, b)| a.abs_diff(b) <= 2)
    }

    #[test]
    fn what_does_nothing_changes_nothing() {
        let lab = Lab::new();
        let colors = [RED, GREEN, GREY, [100, 50, 0, 100], [1, 2, 3, 255], [0, 0, 0, 255]];
        let picture = lab.picture(3, &colors);
        for kind in Kind::for_pictures() {
            // The keys are for green, and these are meant to do something at once.
            if matches!(kind, Kind::ChromaKey { .. } | Kind::ColorKey { .. } | Kind::Sharpen { .. } | Kind::Scale { .. }) {
                continue;
            }
            let out = lab.after(&picture, &kind, None);
            assert!(out.iter().zip(colors).all(|(a, b)| near(*a, b)), "{}: {out:?}", kind.label());
        }
    }

    #[test]
    fn cut_off_and_added_pixels() {
        let lab = Lab::new();
        let picture = lab.picture(3, &[RED, GREEN, GREY, GREEN, GREY, RED]);
        assert_eq!(lab.after(&picture, &Kind::Crop { left: 1.0, top: 0.0, right: 0.0, bottom: 1.0 }, None), [GREEN, GREY]);
        assert_eq!(lab.after(&picture, &Kind::Crop { left: 2.0, top: -1.0, right: -1.0, bottom: 1.0 }, None), [NONE, NONE, GREY, NONE]);
        let all = Kind::Crop { left: 900.0, top: 900.0, right: 900.0, bottom: 900.0 };
        assert_eq!(lab.after(&picture, &all, None).len(), 1);
        let large = Kind::Scale { width: 6.0, height: 2.0, pixels: true };
        assert_eq!(lab.after(&picture, &large, None)[..6], [RED, RED, GREEN, GREEN, GREY, GREY]);
    }

    #[test]
    fn colors_are_corrected() {
        let lab = Lab::new();
        let color = |change: fn(&mut Kind), from: [u8; 4]| {
            let mut kind = Kind::for_pictures()[2].clone();
            change(&mut kind);
            lab.after(&lab.picture(1, &[from]), &kind, None)[0]
        };
        assert!(near(color(|k| *k.dials()[1].value = 1.0, [160, 128, 96, 255]), [192, 128, 64, 255]), "contrast");
        assert!(near(color(|k| *k.dials()[2].value = 0.25, GREY), [192, 192, 192, 255]), "brightness");
        assert!(near(color(|k| *k.dials()[3].value = -1.0, GREEN), [182, 182, 182, 255]), "no saturation");
        assert!(near(color(|k| *k.dials()[4].value = 120.0, RED), GREEN), "a third of the way around");
        assert!(near(color(|k| *k.dials()[5].value = 0.5, RED), [128, 0, 0, 128]), "opacity");
        assert!(near(color(|k| *k.dials()[0].value = 1.0, [64, 64, 64, 255]), [128, 128, 128, 255]), "gamma");
        assert!(near(color(|k| if let Kind::Color { multiply, add, .. } = k { (*multiply, *add) = ([0, 255, 255], [0, 0, 51]) }, GREY), [0, 128, 179, 255]), "colours");
    }

    #[test]
    fn keys_take_out_what_they_are_set_to() {
        let lab = Lab::new();
        let skin = [200, 150, 120, 255];
        let screen = lab.picture(8, &[[10, 220, 20, 255]; 64]);
        let person = lab.picture(8, &[skin; 64]);
        for kind in [Kind::for_pictures()[1].clone(), Kind::ColorKey { rgb: [0, 255, 0], similarity: 250.0, smoothness: 50.0 }] {
            assert_eq!(lab.after(&screen, &kind, None)[27][3], 0, "{}", kind.label());
            assert!(near(lab.after(&person, &kind, None)[27], skin), "{}", kind.label());
        }
        let bright = Kind::LumaKey { least: 0.4, most: 1.0, soft_least: 0.0, soft_most: 0.0 };
        assert_eq!(lab.after(&lab.picture(2, &[GREY, [20, 20, 20, 255]]), &bright, None), [GREY, NONE]);
    }

    #[test]
    fn a_mask_and_a_table_come_from_files() {
        let lab = Lab::new();
        let picture = lab.picture(2, &[GREY, GREY]);
        let mask = |how, rgb| Kind::Mask { file: "x".into(), how, rgb, opacity: 1.0, stretch: true };
        let half = Extra::Picture(lab.picture(2, &[[255; 4], NONE]));
        assert_eq!(lab.after(&picture, &mask(Mask::Alpha, [255; 3]), Some(&half)), [GREY, NONE]);
        assert_eq!(lab.after(&picture, &mask(Mask::Light, [255; 3]), Some(&half)), [GREY, NONE]);
        assert_eq!(lab.after(&picture, &mask(Mask::Multiply, [255, 0, 0]), Some(&half)), [[128, 0, 0, 255], GREY]);
        assert_eq!(lab.after(&picture, &mask(Mask::Add, [255, 0, 0]), Some(&half)), [[255, 128, 128, 255], GREY]);
        assert_eq!(lab.after(&picture, &mask(Mask::Subtract, [255, 0, 0]), Some(&half)), [[0, 128, 128, 255], GREY]);
        // One that turns everything around.
        let file = std::env::temp_dir().join(format!("umbercast-{}.cube", std::process::id()));
        let lines = (0..8).map(|n| format!("{} {} {}\n", 1 - (n & 1), 1 - (n >> 1 & 1), 1 - (n >> 2))).collect::<String>();
        std::fs::write(&file, format!("LUT_3D_SIZE 2\n{lines}")).unwrap();
        let kind = Kind::Lut { file: file.clone(), amount: 1.0 };
        let table = Extra::read(&lab.gpu, &kind).unwrap().unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(near(lab.after(&lab.picture(1, &[[255, 64, 0, 255]]), &kind, Some(&table))[0], [0, 191, 255, 255]));
        assert!(Extra::read(&lab.gpu, &kind).unwrap().is_err());
        assert!(Extra::read(&lab.gpu, &Kind::Lut { file: Default::default(), amount: 1.0 }).is_none());
    }

    #[test]
    fn a_picture_is_shown_later_and_moves_on() {
        let lab = Lab::new();
        let mut slot = Slot::default();
        let delay = Kind::Delay { millis: 50.0 };
        let frame = SECOND / 60;
        let shown: Vec<u8> = (0..10).map(|n| lab.read(lab.composer.filter(&lab.picture(1, &[[n * 10, 0, 0, 255]]), &delay, None, i64::from(n) * frame, &mut slot).unwrap())[0][0]).collect();
        // 50 ms are three pictures.
        assert_eq!(shown, [0, 0, 0, 0, 10, 20, 30, 40, 50, 60]);
        assert!(slot.past.len() <= 5);
        let scroll = Kind::Scroll { across: 1.0, down: 0.0, repeat: true };
        let picture = lab.picture(2, &[RED, GREEN]);
        assert_eq!(lab.read(lab.composer.filter(&picture, &scroll, None, SECOND, &mut Slot::default()).unwrap()), [GREEN, RED]);
    }

    #[test]
    fn every_transition_begins_with_the_old_scene_and_ends_with_the_new_one() {
        let lab = Lab::new();
        let (old, new) = (lab.picture(16, &[RED; 144]), lab.picture(16, &[GREEN; 144]));
        let at = |way: &Way, along: f32| {
            let canvas = lab.gpu.canvas((16, 9)).unwrap();
            lab.composer.cross(way, along, &old, &new, &canvas).unwrap();
            lab.read(canvas.picture)
        };
        let mut ways = vec![Way::Fade, Way::Color { rgb: [0, 0, 255], at: 0.5 }];
        for (to, _) in Side::ALL {
            ways.extend([Way::Slide { to }, Way::Swipe { to, inwards: false }, Way::Swipe { to, inwards: true }]);
        }
        for (shape, _) in Shape::ALL {
            ways.extend([(0.0, false), (0.3, true)].map(|(soft, invert)| Way::Luma { shape, soft, invert }));
        }
        for way in &ways {
            assert!(at(way, 0.0).iter().all(|p| *p == RED) && at(way, 1.0).iter().all(|p| *p == GREEN), "{way:?}");
            let half = at(way, 0.5);
            assert!(half.iter().any(|p| *p != RED) && half.iter().any(|p| *p != GREEN), "{way:?}");
        }
        assert_eq!(at(&ways[1], 0.5)[0], [0, 0, 255, 255]);
        // To the left: the new one comes from the right.
        let slide = at(&Way::Slide { to: Side::Left }, 0.5);
        assert_eq!((slide[0], slide[15]), (RED, GREEN));
    }
}
