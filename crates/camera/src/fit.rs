//! Makes a picture as large as a program wants it, and lays it out as that program reads it.

pub type Size = (u32, u32);

/// The largest size of this shape that a picture can have.
pub fn fitted((w, h): Size) -> Size {
    let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let scale = (1920.0 / w.max(h)).min((1920.0 * 1080.0 / (w * h)).sqrt()).min(1.0);
    // A hair more: 1080 rows could be 1079.99.
    let even = |side: f64| ((side * scale + 0.01) as u32 / 2 * 2).clamp(16, 1920);
    (even(w), even(h))
}

/// How the bytes of a picture lie. All have the brightness of each pixel, and a colour for several.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    /// Brightness, then both colours by turns.
    Nv12,
    /// Brightness, then one colour, then the other.
    I420,
    /// Brightness and colours by turns, and twice as many colours.
    Yuy2,
}

impl Layout {
    pub const ALL: [Self; 3] = [Self::Nv12, Self::I420, Self::Yuy2];

    pub fn bits(self) -> u32 {
        if self == Self::Yuy2 { 16 } else { 12 }
    }

    pub fn bytes(self, (w, h): Size) -> usize {
        w as usize * h as usize * self.bits() as usize / 8
    }

    /// Lays out a picture that is NV12. Both have to be as long as a picture of this size.
    pub fn lay(self, size: Size, from: &[u8], out: &mut [u8]) {
        let (wide, pixels) = (size.0 as usize, size.0 as usize * size.1 as usize);
        if from.len() != Self::Nv12.bytes(size) || out.len() != self.bytes(size) || wide == 0 {
            return;
        }
        let (light, colors) = from.split_at(pixels);
        match self {
            Self::Nv12 => out.copy_from_slice(from),
            Self::I420 => {
                let (first, rest) = out.split_at_mut(pixels);
                first.copy_from_slice(light);
                let (blue, red) = rest.split_at_mut(pixels / 4);
                for ((two, blue), red) in colors.as_chunks::<2>().0.iter().zip(blue).zip(red) {
                    [*blue, *red] = *two;
                }
            }
            Self::Yuy2 => {
                let rows = light.chunks_exact(wide).zip(colors.chunks_exact(wide).flat_map(|row| [row, row]));
                for (out, (light, colors)) in out.chunks_exact_mut(wide * 2).zip(rows) {
                    for ((out, [a, b]), [blue, red]) in out.as_chunks_mut::<4>().0.iter_mut().zip(light.as_chunks::<2>().0).zip(colors.as_chunks::<2>().0) {
                        *out = [*a, *blue, *b, *red];
                    }
                }
            }
        }
    }
}

/// Where a picture goes in a larger or smaller one: in the middle, in its own shape, at even places.
fn middle((fw, fh): Size, (w, h): Size) -> (Size, Size) {
    let (fw, fh, wide, high) = (u64::from(fw.max(1)), u64::from(fh.max(1)), u64::from(w), u64::from(h));
    let (iw, ih) = if fw * high >= fh * wide { (wide, fh * wide / fw) } else { (fw * high / fh, high) };
    let even = |n: u64| (n as u32 / 2 * 2).max(2);
    let (iw, ih) = (even(iw).min(w), even(ih).min(h));
    (((w - iw) / 4 * 2, (h - ih) / 4 * 2), (iw, ih))
}

/// Which two pixels a new one is made from, and how much of the second one is in it, of 256.
fn steps(from: usize, to: usize) -> Vec<(usize, usize, u32)> {
    let last = from.saturating_sub(1);
    let place = |n: usize| {
        // Middle on middle.
        let at = (((2 * n + 1) * from * 128 / to.max(1)).saturating_sub(128)).min(last * 256);
        (at / 256, (at / 256 + 1).min(last), (at % 256) as u32)
    };
    (0..to).map(place).collect()
}

/// Scales `N` bytes per pixel into a part of `out`.
fn scale<const N: usize>(from: &[u8], (fw, fh): (usize, usize), out: &mut [u8], wide: usize, (x, y): (usize, usize), (w, h): (usize, usize)) {
    let (across, down) = (steps(fw, w), steps(fh, h));
    let row = |n: usize| from.get(n * fw * N..(n + 1) * fw * N).unwrap_or_default().as_chunks::<N>().0;
    for (out, (one, two, much)) in out.chunks_exact_mut(wide * N).skip(y).zip(down) {
        let (one, two) = (row(one), row(two));
        for (out, (left, right, part)) in out.as_chunks_mut::<N>().0.iter_mut().skip(x).zip(&across) {
            let (Some(a), Some(b), Some(c), Some(d)) = (one.get(*left), one.get(*right), two.get(*left), two.get(*right)) else { continue };
            for (n, out) in out.iter_mut().enumerate() {
                let above = u32::from(a[n]) * (256 - part) + u32::from(b[n]) * part;
                let below = u32::from(c[n]) * (256 - part) + u32::from(d[n]) * part;
                *out = ((above * (256 - much) + below * much + 32_768) >> 16) as u8;
            }
        }
    }
}

/// A picture of the size `to` that is all black, as NV12.
fn black(to: Size) -> Vec<u8> {
    let pixels = to.0 as usize * to.1 as usize;
    let mut out = vec![16; pixels];
    out.resize(Layout::Nv12.bytes(to), 128);
    out
}

/// Makes a picture as large as `to`, with black beside it if it has another shape.
pub fn fit(from: &[u8], size: Size, to: Size) -> Vec<u8> {
    let mut out = black(to);
    if from.len() != Layout::Nv12.bytes(size) {
        return out;
    }
    let (at, inner) = middle(size, to);
    let half = |(a, b): Size| (a as usize / 2, b as usize / 2);
    let whole = |(a, b): Size| (a as usize, b as usize);
    let (light, colors) = from.split_at(size.0 as usize * size.1 as usize);
    let (first, second) = out.split_at_mut(to.0 as usize * to.1 as usize);
    // shortcut: a picture that is made less than half as large loses fine lines, take the mean of all its pixels
    // when that is seen
    scale::<1>(light, whole(size), first, to.0 as usize, whole(at), whole(inner));
    scale::<2>(colors, half(size), second, to.0 as usize / 2, half(at), half(inner));
    out
}

/// Programs take a picture for BT.709, as Umbercast makes it, only if it is Full HD. All others are BT.601 to them:
/// this turns the first into the second, which has other shares of red, green and blue.
pub fn recolor(size: Size, picture: &mut [u8]) {
    if size != (1920, 1080) {
        to_601(size, picture);
    }
}

/// The same whatever its size.
pub fn to_601(size: Size, picture: &mut [u8]) {
    let wide = size.0 as usize;
    if picture.len() != Layout::Nv12.bytes(size) || wide == 0 {
        return;
    }
    let (light, colors) = picture.split_at_mut(wide * size.1 as usize);
    // In 65 536ths; brightness has 219 steps and colours have 224.
    for (rows, colors) in light.chunks_exact_mut(wide * 2).zip(colors.chunks_exact_mut(wide)) {
        let (one, two) = rows.split_at_mut(wide);
        for ((one, two), color) in one.as_chunks_mut::<2>().0.iter_mut().zip(two.as_chunks_mut::<2>().0).zip(colors.as_chunks_mut::<2>().0) {
            let (blue, red) = (i32::from(color[0]) - 128, i32::from(color[1]) - 128);
            let more = blue * 6508 + red * 12_563;
            for light in one.iter_mut().chain(two) {
                *light = (((i32::from(*light) << 16) + more + 32_768) >> 16).clamp(16, 235) as u8;
            }
            let color_of = |n: i32| (((n + 32_768) >> 16) + 128).clamp(16, 240) as u8;
            *color = [color_of(blue * 64_871 - red * 7252), color_of(red * 64_448 - blue * 4748)];
        }
    }
}

/// What is seen while Umbercast shows nothing: a circle with a line through it.
pub fn sign(size: Size) -> Vec<u8> {
    let mut out = black(size);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let ring = w.min(h) / 8.0;
    for (y, row) in out.chunks_exact_mut((size.0 as usize).max(1)).take(size.1 as usize).enumerate() {
        for (x, light) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - w / 2.0, y as f32 + 0.5 - h / 2.0);
            let far = dx.hypot(dy);
            let (on_ring, on_line) = ((far - ring).abs() < ring / 9.0, (dx + dy).abs() < ring / 6.5 && far < ring);
            *light = if on_ring || on_line { 120 } else { 32 };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All one brightness and colour.
    fn plain(size: Size, light: u8, color: [u8; 2]) -> Vec<u8> {
        let pixels = size.0 as usize * size.1 as usize;
        let mut out = vec![light; pixels];
        out.extend(color.iter().copied().cycle().take(pixels / 2));
        out
    }

    #[test]
    fn every_byte_goes_to_its_place() {
        // 4 by 2: the brightness counts up, the two colours are 100, 101 and 102, 103.
        let nv12 = [1, 2, 3, 4, 5, 6, 7, 8, 100, 101, 102, 103];
        let lay = |layout: Layout| {
            let mut out = vec![0; layout.bytes((4, 2))];
            layout.lay((4, 2), &nv12, &mut out);
            out
        };
        assert_eq!(lay(Layout::Nv12), nv12);
        assert_eq!(lay(Layout::I420), [1, 2, 3, 4, 5, 6, 7, 8, 100, 102, 101, 103]);
        assert_eq!(lay(Layout::Yuy2), [1, 100, 2, 101, 3, 102, 4, 103, 5, 100, 6, 101, 7, 102, 8, 103]);
        // Nothing happens where a length is wrong.
        Layout::Yuy2.lay((4, 2), &nv12[1..], &mut [0; 16]);
        Layout::I420.lay((4, 2), &nv12, &mut [0; 3]);
    }

    #[test]
    fn a_picture_fits_in_any_other() {
        assert_eq!(middle((1920, 1080), (640, 480)), ((0, 60), (640, 360)));
        assert_eq!(middle((1080, 1920), (1920, 1080)), ((656, 0), (606, 1080)));
        let sizes = [(1920, 1080), (1280, 720), (640, 480), (1080, 1920), (320, 240), (16, 16), (854, 480)];
        for from in sizes {
            let picture = plain(from, 90, [60, 200]);
            for to in sizes {
                let (out, (at, inner)) = (fit(&picture, from, to), middle(from, to));
                let light = |x: u32, y: u32| out[(y * to.0 + x) as usize];
                let color = |x: u32, y: u32| out[(to.0 * to.1 + y / 2 * to.0 + x / 2 * 2) as usize..][..2].to_vec();
                for (x, y) in [(at.0, at.1), (at.0 + inner.0 - 1, at.1 + inner.1 - 1), (to.0 / 2, to.1 / 2)] {
                    assert_eq!((light(x, y), color(x, y)), (90, vec![60, 200]), "{from:?} in {to:?} at {x}, {y}");
                }
                if at.0 > 0 || at.1 > 0 {
                    assert_eq!((light(0, 0), color(0, 0)), (16, vec![128, 128]), "{from:?} in {to:?}");
                }
            }
        }
        // The same size stays as it is, to the byte.
        let mixed: Vec<u8> = (0..16 * 16 * 3 / 2).map(|n| (n * 7) as u8).collect();
        assert_eq!(fit(&mixed, (16, 16), (16, 16)), mixed);
        assert_eq!(fit(&mixed[1..], (16, 16), (16, 16)), black((16, 16)));
    }

    /// The bytes of a colour, by the shares that a standard gives to red and blue.
    fn by([r, g, b]: [f64; 3], kr: f64, kb: f64) -> [f64; 3] {
        let y = kr * r + (1.0 - kr - kb) * g + kb * b;
        [16.0 + 219.0 * y, 128.0 + 224.0 * (b - y) / (2.0 * (1.0 - kb)), 128.0 + 224.0 * (r - y) / (2.0 * (1.0 - kr))]
    }

    #[test]
    fn colours_stay_what_they_are_in_the_other_standard() {
        for rgb in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0], [0.8, 0.4, 0.1], [0.2, 0.5, 0.9]] {
            let (is, wanted) = (by(rgb, 0.2126, 0.0722).map(|n| n.round() as u8), by(rgb, 0.299, 0.114));
            let mut picture = plain((640, 360), is[0], [is[1], is[2]]);
            recolor((640, 360), &mut picture);
            let got = [picture[0], picture[640 * 360], picture[640 * 360 + 1]];
            assert!(got.iter().zip(wanted).all(|(a, b)| (f64::from(*a) - b).abs() <= 1.6), "{rgb:?}: {got:?} and not {wanted:?}");
            let mut full = plain((1920, 1080), is[0], [is[1], is[2]]);
            recolor((1920, 1080), &mut full);
            assert_eq!(full[0], is[0]);
        }
    }

    #[test]
    fn the_sign_is_seen() {
        let sign = sign((640, 360));
        assert_eq!(sign.len(), 640 * 360 * 3 / 2);
        assert_eq!((sign[0], sign[180 * 640 + 320], sign[180 * 640 + 320 + 45]), (32, 120, 120));
    }
}
