use super::*;

#[test]
fn triangles_show_their_part_of_the_picture_inside_the_clip() {
    let gpu = Gpu::new().unwrap();
    // Red on the left, half a blue on the right.
    let picture = Picture::from_rgba(&gpu, (2, 1), &[0, 0, 0, 0, 0, 0, 128, 128]).unwrap();
    picture.patch(&gpu, (0, 0), (1, 1), &[255, 0, 0, 255]);
    picture.patch(&gpu, (2, 0), (1, 1), &[9; 4]);
    let corner = |x: f32, y: f32, u: f32| [x.to_le_bytes(), y.to_le_bytes(), u.to_le_bytes(), 0.5f32.to_le_bytes(), [255; 4]].concat();
    let corners = [corner(0.0, 0.0, 0.25), corner(10.0, 0.0, 0.25), corner(0.0, 20.0, 0.75), corner(10.0, 20.0, 0.75)].concat();
    let canvas = gpu.canvas((20, 40)).unwrap();
    let piece = Piece { corners: &corners, indices: &[0, 1, 2, 1, 2, 3], picture: &picture, clip: [0, 0, 10, 40] };
    // Twice, with a scale of 2: the second set of corners is found too.
    let small = Piece { corners: &corners, indices: &[0, 1, 2], picture: &picture, clip: [5, 5, 5, 9] };
    Brush::new(&gpu).unwrap().paint(&canvas, [0.0, 1.0, 0.0, 1.0], 2.0, &[small, piece]).unwrap();
    let pixels = gpu.read(&canvas).unwrap();
    let at = |x: usize, y: usize| <[u8; 3]>::try_from(&pixels[(y * 20 + x) * 4..][..3]).unwrap();
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6);
    assert!(near(at(2, 0), [0, 0, 255]) && near(at(2, 39), [128, 127, 0]), "{:?} {:?}", at(2, 0), at(2, 39));
    assert_eq!(at(15, 1), [0, 255, 0], "outside the clip");
}
