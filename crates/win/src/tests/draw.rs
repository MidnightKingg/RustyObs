use super::*;
use crate::compose::{Composer, Fill};
use umbercast_core::geometry::{Rect, Turned};
use umbercast_core::source::{Frame, Gradient, Letters, Outline, Paint};

#[test]
fn a_weight_with_a_name_of_its_own_is_found() {
    let wide = |font: &str, bold: bool| text_size(&Text { text: "Wide letters".into(), font: font.into(), bold, ..Text::default() }).unwrap().0;
    // Their own tables give 2048 units to a letter of Arial, and 1854 and 434 above and below its line; for DejaVu Sans
    // these are 2048, 1901 and 483.
    let (usual, heavier, (known, part)) = if cfg!(windows) {
        ("Segoe UI", ["Segoe UI Semibold", "Segoe UI Black"], ("Arial", 2288.0))
    } else if cfg!(target_os = "macos") {
        ("sans-serif", ["Helvetica Neue Bold"; 2], ("Arial", 2288.0))
    } else {
        ("sans-serif", ["Noto Sans Bold"; 2], ("DejaVu Sans", 2384.0))
    };
    let all = [wide(usual, false), wide(heavier[0], false), wide(heavier[1], false)];
    assert!(all[0] < all[1] && (all[1] < all[2] || cfg!(unix)), "{all:?}");
    assert!(wide(usual, true) > all[0]);
    assert!((letters_of(known).unwrap() - 2048.0 / part).abs() < 0.001 && letters_of(heavier[0]).is_some());
    assert_eq!((letters_of("No such font"), wide("No such font", false)), (None, all[0]));
}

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
fn letters_have_an_outline_a_gradient_and_a_ground() {
    let gpu = Gpu::new().unwrap();
    let plain = Text { text: "HI\nI".into(), size: 60.0, bold: true, ..Text::default() };
    // Blue first, and row by row.
    let pixels = |text: &Text| {
        let picture = super::text(&gpu, text).unwrap();
        assert_eq!(picture.size, text_size(text).unwrap());
        let all: Vec<Vec<[u8; 4]>> = gpu.pixels(&picture).unwrap().chunks(picture.size.0 as usize * 4).map(|row| row.chunks(4).map(|p| [p[2], p[1], p[0], p[3]]).collect()).collect();
        (all, picture.size)
    };
    let full = |seen: f32, rgb: [u8; 3]| Paint { rgb, seen };
    let (before, size) = pixels(&plain);
    let (around, larger) = pixels(&Text { outline: Some(Outline { wide: 8.0, paint: full(1.0, [255, 0, 0]) }), ..plain.clone() });
    assert_eq!(larger, (size.0 + 8, size.1 + 8));
    let count = |all: &[Vec<[u8; 4]>], what: [u8; 4]| all.iter().flatten().filter(|p| **p == what).count();
    assert!(count(&around, [255, 0, 0, 255]) > 500 && count(&around, [255; 4]) == count(&before, [255; 4]), "the letters are on top of it, as thick as before");
    let (ground, _) = pixels(&Text { back: Some(full(0.5, [0, 0, 255])), ..plain.clone() });
    assert!(ground[0][0][2].abs_diff(128) < 2 && ground[0][0][3].abs_diff(128) < 2 && ground[0][0][0] == 0);
    let (fading, _) = pixels(&Text { rgb: [255, 0, 0], gradient: Some(Gradient { paint: full(1.0, [0, 0, 255]), degrees: 90.0 }), ..plain.clone() });
    let letter = |row: &[[u8; 4]]| row.iter().copied().find(|p| p[3] == 255);
    let (high, low) = (fading.iter().find_map(|r| letter(r)).unwrap(), fading.iter().rev().find_map(|r| letter(r)).unwrap());
    assert!(high[0] > 190 && high[2] < 64 && low[0] < 64 && low[2] > 190, "{high:?} {low:?}");
    // The short line below is at the right end, or in the middle.
    let begins = |across| {
        let (all, size) = pixels(&Text { across, ..plain.clone() });
        let low = &all[size.1 as usize * 3 / 4];
        (low.iter().position(|p| p[3] > 200).unwrap() as f32 / size.0 as f32, low.iter().rposition(|p| p[3] > 200).unwrap() as f32 / size.0 as f32)
    };
    let (left, middle, right) = (begins(Align::Start), begins(Align::Middle), begins(Align::End));
    assert!(left.0 < 0.15 && (middle.0 + middle.1 - 1.0).abs() < 0.12 && right.1 > 0.85, "{left:?} {middle:?} {right:?}");
    let framed = |wrap| Text { text: "one two three four".into(), frame: Some(Frame { size: (200, 300), wrap }), across: Align::End, down: Align::End, ..plain.clone() };
    let ((cut, one), (wrapped, two)) = (pixels(&framed(false)), pixels(&framed(true)));
    let rows = |all: &[Vec<[u8; 4]>]| all.iter().filter(|r| r.iter().any(|p| p[3] > 128)).count();
    assert!((one, two) == ((200, 300), (200, 300)) && rows(&wrapped) > rows(&cut) * 2 && !cut[..200].iter().flatten().any(|p| p[3] > 0));
    assert_eq!(text_size(&Text { letters: Letters::Upper, ..Text { text: "hi\ni".into(), ..plain.clone() } }).unwrap(), size);
}

#[test]
fn a_picture_is_saved_and_read_again() {
    let gpu = Gpu::new().unwrap();
    let file = std::env::temp_dir().join(format!("umbercast-win-save-{}.png", std::process::id()));
    // Red, and a green of which half shows through: darkened by as much.
    let pixels = [0, 0, 255, 255, 0, 128, 0, 128];
    for (opaque, read) in [(false, pixels), (true, [0, 0, 255, 255, 0, 128, 0, 255])] {
        save(&gpu, &Picture::from_pixels(&gpu, (2, 1), &pixels, opaque).unwrap(), &file).unwrap();
        assert_eq!(decode(&file, false).unwrap(), ((2, 1), read.to_vec()), "{opaque}");
    }
    // In memory: larger, and as the other kind of file.
    let whole = Picture::from_pixels(&gpu, (2, 2), &[0, 0, 255, 255].repeat(4), true).unwrap();
    for (jpeg, begins) in [(false, &b"\x89PNG"[..]), (true, b"\xFF\xD8\xFF")] {
        let bytes = bytes(&gpu, &whole, (16, 8), jpeg).unwrap();
        assert!(bytes.starts_with(begins));
        std::fs::write(&file, bytes).unwrap();
        let (size, pixels) = decode(&file, false).unwrap();
        assert_eq!(size, (16, 8));
        assert!(pixels.chunks(4).all(|p| p[0] < 5 && p[1] < 5 && p[2] > 250), "{:?}", &pixels[..4]);
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_picture_that_is_none_says_so() {
    let gpu = Gpu::new().unwrap();
    let file = std::env::temp_dir().join(format!("umbercast-win-{}.png", std::process::id()));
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
    let file = std::env::temp_dir().join(format!("umbercast-win-photo-{}.tif", std::process::id()));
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
    assert!(fonts().iter().any(|f| f == if cfg!(windows) { "Segoe UI" } else if cfg!(target_os = "macos") { "Helvetica Neue" } else { "DejaVu Sans" }));
}
