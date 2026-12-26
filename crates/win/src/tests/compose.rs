use super::*;

fn pixel(pixels: &[u8], wide: usize, x: usize, y: usize) -> [u8; 3] {
    let at = (y * wide + x) * 4;
    [pixels[at + 2], pixels[at + 1], pixels[at]]
}

fn upright(x: f32, y: f32, w: f32, h: f32) -> Turned {
    Turned { rect: Rect::new(x, y, w, h), degrees: 0.0 }
}

#[test]
fn layers_cover_each_other_in_order() {
    let gpu = Gpu::new().unwrap();
    let (composer, canvas) = (Composer::new(&gpu).unwrap(), gpu.canvas((200, 100)).unwrap());
    // Red on the left half of it, and half of it shows through.
    let half: Vec<u8> = (0..16).flat_map(|n| if n % 4 < 2 { [0, 0, 128, 128] } else { [128, 0, 0, 128] }).collect();
    let picture = Picture::from_pixels(&gpu, (4, 4), &half, false).unwrap();
    let layers = [
        (Fill::Color([0, 200, 0]), upright(0.0, 0.0, 200.0, 200.0), 1.0),
        (Fill::Picture(&picture, Rect::new(0.0, 0.0, 0.5, 1.0)), upright(200.0, 0.0, 200.0, 200.0), 1.0),
        (Fill::Color([255; 3]), Turned { rect: Rect::new(80.0, 20.0, 40.0, 160.0), degrees: 90.0 }, 0.5),
    ];
    // The scene is twice as large as the canvas.
    composer.paint(&canvas, (400, 200), layers.into_iter()).unwrap();
    let pixels = gpu.read(&canvas).unwrap();
    let at = |x, y| pixel(&pixels, 200, x, y);
    // Graphics cards round in their own ways.
    let is = |x, y, rgb: [u8; 3]| at(x, y).iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 1);
    assert!(is(5, 5, [0, 200, 0]) && is(150, 50, [128, 0, 0]), "cropped to its left half, half black");
    assert!(is(50, 20, [0, 200, 0]) && is(50, 50, [128, 228, 128]) && is(12, 50, [128, 228, 128]), "on its side");
}

#[test]
fn a_fine_pattern_drawn_small_is_even() {
    let gpu = Gpu::new().unwrap();
    let (composer, canvas) = (Composer::new(&gpu).unwrap(), gpu.canvas((100, 100)).unwrap());
    let stripes: Vec<u8> = (0..800 * 800).flat_map(|n| if n % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
    composer.scale(&Picture::from_pixels(&gpu, (800, 800), &stripes, true).unwrap(), &canvas).unwrap();
    let pixels = gpu.read(&canvas).unwrap();
    assert!(pixels.chunks(4).all(|p| (120..=136).contains(&p[0])));
}

#[test]
fn the_encoders_get_the_right_colours() {
    let gpu = Gpu::new().unwrap();
    let (composer, canvas) = (Composer::new(&gpu).unwrap(), gpu.canvas((64, 32)).unwrap());
    // From BT.709: white, black, and the three colours.
    for (rgb, expected) in [([255; 3], [235, 128, 128]), ([0; 3], [16, 128, 128]), ([255, 0, 0], [63, 102, 240]), ([0, 255, 0], [173, 42, 26]), ([0, 0, 255], [32, 240, 118])] {
        composer.paint(&canvas, (64, 32), std::iter::once((Fill::Color(rgb), upright(0.0, 0.0, 64.0, 32.0), 1.0))).unwrap();
        let to = Nv12::new(&gpu, (64, 32)).unwrap();
        composer.convert(&canvas.picture, &to).unwrap();
        let mut bytes = vec![0; 64 * 48];
        to.read(&gpu, &mut bytes).unwrap();
        let yuv = [bytes[64 * 9 + 9], bytes[64 * 40 + 8], bytes[64 * 40 + 9]];
        for (got, wanted) in yuv.into_iter().zip(expected) {
            assert!(got.abs_diff(wanted) <= 1, "{rgb:?}: {yuv:?} is not {expected:?}");
        }
    }
}
