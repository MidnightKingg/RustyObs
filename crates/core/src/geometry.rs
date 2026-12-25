//! Where things are on the canvas: boxes that may be turned, the handles that size them, and snapping.

use serde::{Deserialize, Serialize};

pub type Point = (f32, f32);

/// The smallest a side gets when it is dragged.
const LEAST: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn centre(&self) -> Point {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn around(centre: Point, w: f32, h: f32) -> Self {
        Self { x: centre.0 - w / 2.0, y: centre.1 - h / 2.0, w, h }
    }

    /// The largest box of the shape `w` by `h` in the middle of this one.
    pub fn fitting(&self, w: f32, h: f32) -> Self {
        let scale = (self.w / w.max(1.0)).min(self.h / h.max(1.0));
        Self::around(self.centre(), w * scale, h * scale)
    }
}

/// A box turned clockwise around its middle, in degrees.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Turned {
    pub rect: Rect,
    pub degrees: f32,
}

impl From<Turned> for [Point; 4] {
    fn from(of: Turned) -> Self {
        of.corners()
    }
}

impl Turned {
    /// The directions of its width and of its height.
    fn axes(&self) -> (Point, Point) {
        let (sin, cos) = self.degrees.to_radians().sin_cos();
        ((cos, sin), (-sin, cos))
    }

    /// The point that is `u` and `v` of the way along its sides, from 0 to 1.
    pub fn at(&self, u: f32, v: f32) -> Point {
        let ((ux, uy), (vx, vy)) = self.axes();
        let (cx, cy) = self.rect.centre();
        let (a, b) = ((u - 0.5) * self.rect.w, (v - 0.5) * self.rect.h);
        (cx + ux * a + vx * b, cy + uy * a + vy * b)
    }

    /// How far along its sides a point is: the other way round.
    pub fn along(&self, p: Point) -> Point {
        let ((ux, uy), (vx, vy)) = self.axes();
        let (cx, cy) = self.rect.centre();
        let (dx, dy) = (p.0 - cx, p.1 - cy);
        ((dx * ux + dy * uy) / self.rect.w + 0.5, (dx * vx + dy * vy) / self.rect.h + 0.5)
    }

    /// Top left, top right, bottom right, bottom left.
    pub fn corners(&self) -> [Point; 4] {
        [self.at(0.0, 0.0), self.at(1.0, 0.0), self.at(1.0, 1.0), self.at(0.0, 1.0)]
    }

    pub fn contains(&self, p: Point) -> bool {
        let ((ux, uy), (vx, vy)) = self.axes();
        let (cx, cy) = self.rect.centre();
        let (dx, dy) = (p.0 - cx, p.1 - cy);
        (dx * ux + dy * uy).abs() <= self.rect.w / 2.0 && (dx * vx + dy * vy).abs() <= self.rect.h / 2.0
    }

    /// The upright box around it.
    pub fn bounds(&self) -> Rect {
        // How far it reaches from its middle, which is the same to either side.
        let ((ux, uy), (vx, vy)) = self.axes();
        let across = (ux * self.rect.w).abs() + (vx * self.rect.h).abs();
        let down = (uy * self.rect.w).abs() + (vy * self.rect.h).abs();
        Rect::around(self.rect.centre(), across, down)
    }

    /// With `handle` pulled to `to`, while the side or corner across from it stays where it is.
    pub fn pulled(&self, handle: Handle, to: Point, keep_shape: bool) -> Rect {
        let (hx, hy) = (f32::from(handle.0), f32::from(handle.1));
        let anchor = self.at(0.5 - hx / 2.0, 0.5 - hy / 2.0);
        let ((ux, uy), (vx, vy)) = self.axes();
        let (dx, dy) = (to.0 - anchor.0, to.1 - anchor.1);
        let (mut w, mut h) = (self.rect.w, self.rect.h);
        if hx != 0.0 {
            w = ((dx * ux + dy * uy) * hx).max(LEAST);
        }
        if hy != 0.0 {
            h = ((dx * vx + dy * vy) * hy).max(LEAST);
        }
        if keep_shape {
            let (across, down) = (w / self.rect.w, h / self.rect.h);
            let scale = if hx == 0.0 { down } else if hy == 0.0 { across } else { across.max(down) };
            (w, h) = (self.rect.w * scale, self.rect.h * scale);
        }
        let (a, b) = (hx * w / 2.0, hy * h / 2.0);
        Rect::around((anchor.0 + ux * a + vx * b, anchor.1 + uy * a + vy * b), w, h)
    }
}

/// Which side or corner: -1, 0 or 1 across and down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Handle(pub i8, pub i8);

impl Handle {
    pub const ALL: [Self; 8] = [Self(-1, -1), Self(0, -1), Self(1, -1), Self(1, 0), Self(1, 1), Self(0, 1), Self(-1, 1), Self(-1, 0)];

    pub fn on(self, of: &Turned) -> Point {
        of.at(0.5 + f32::from(self.0) / 2.0, 0.5 + f32::from(self.1) / 2.0)
    }
}

/// Edges to snap to on one axis: those of the canvas, its middle, and those of the other boxes.
pub fn guides(canvas: f32, edges: bool, centre: bool, others: impl Iterator<Item = (f32, f32)>) -> Vec<f32> {
    let own = [(edges, 0.0), (centre, canvas / 2.0), (edges, canvas)];
    own.into_iter().filter(|(on, _)| *on).map(|(_, at)| at).chain(others.flat_map(|(from, long)| [from, from + long])).collect()
}

/// How far to move something whose edges are `edges` so that the nearest of them lies on a guide, and that
/// guide. Nothing if none is within `reach`.
pub fn snap(edges: &[f32], guides: &[f32], reach: f32) -> Option<(f32, f32)> {
    let mut nearest: Option<(f32, f32)> = None;
    for &guide in guides {
        for edge in edges {
            let by = guide - edge;
            if by.abs() <= nearest.map_or(reach, |(best, _)| best.abs()) {
                nearest = Some((by, guide));
            }
        }
    }
    nearest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Point, b: Point) {
        assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01, "{a:?} is not {b:?}");
    }

    #[test]
    fn a_picture_fits_in_the_middle_of_its_box() {
        let canvas = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(canvas.fitting(3840.0, 2160.0), canvas);
        assert_eq!(canvas.fitting(1000.0, 1000.0), Rect::new(420.0, 0.0, 1080.0, 1080.0));
    }

    #[test]
    fn a_quarter_turn_moves_the_corners_round() {
        let turned = Turned { rect: Rect::new(100.0, 100.0, 200.0, 100.0), degrees: 90.0 };
        near(turned.corners()[0], (250.0, 50.0));
        near(turned.corners()[1], (250.0, 250.0));
        assert!(turned.contains((200.0, 60.0)) && !turned.contains((110.0, 150.0)));
        let bounds = turned.bounds();
        near((bounds.w, bounds.h), (100.0, 200.0));
    }

    #[test]
    fn the_corner_across_stays_whatever_the_angle() {
        for degrees in [0.0, 30.0, 90.0, 200.0] {
            let old = Turned { rect: Rect::new(100.0, 50.0, 320.0, 180.0), degrees };
            for handle in Handle::ALL {
                let across = Handle(-handle.0, -handle.1);
                let from = handle.on(&old);
                let new = Turned { rect: old.pulled(handle, (from.0 + 37.0, from.1 - 21.0), true), degrees };
                near(across.on(&new), across.on(&old));
                if handle.0 != 0 && handle.1 != 0 {
                    assert!((new.rect.w / new.rect.h - 16.0 / 9.0).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn a_box_never_turns_inside_out() {
        let old = Turned { rect: Rect::new(0.0, 0.0, 100.0, 100.0), degrees: 0.0 };
        let new = old.pulled(Handle(1, 1), (-500.0, -500.0), false);
        assert_eq!((new.w, new.h), (LEAST, LEAST));
    }

    #[test]
    fn the_nearest_guide_wins() {
        let guides = guides(1920.0, true, true, [(300.0, 100.0)].into_iter());
        assert_eq!(snap(&[6.0, 206.0], &guides, 10.0), Some((-6.0, 0.0)));
        assert_eq!(snap(&[296.0, 955.0], &guides, 10.0), Some((4.0, 300.0)));
        assert_eq!(snap(&[500.0], &guides, 10.0), None);
    }
}
