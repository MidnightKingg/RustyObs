//! How the program looks, with what only it has: the marks of the platforms, and names in a chat.

pub use rusty_look::*;

use crate::settings::Platform;
use egui::epaint::CornerRadiusF32;
use egui::{Color32, CornerRadius, Painter, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};

/// What stands for a platform. They are drawn here: its own logo belongs to each.
pub fn platform_mark(painter: &Painter, rect: Rect, platform: Platform, seen: f32) {
    let c = rect.center();
    let p = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    let area = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(p(x, y), vec2(w, h));
    let ink = |color: Color32| color.gamma_multiply(seen);
    match platform {
        // What is said.
        Platform::Twitch => {
            let ground = ink(rgb(0x8F4BF0));
            painter.rect_filled(area(-7.0, -7.0, 14.0, 11.0), CornerRadiusF32::same(2.5), ground);
            painter.add(Shape::convex_polygon(vec![p(-4.0, 3.5), p(1.0, 3.5), p(-4.0, 7.5)], ground, Stroke::NONE));
            for x in [-2.8, 1.4] {
                painter.rect_filled(area(x, -4.2, 1.6, 4.8), CornerRadiusF32::ZERO, ink(Color32::WHITE));
            }
        }
        // What is played.
        Platform::YouTube => {
            painter.rect_filled(area(-7.5, -5.5, 15.0, 11.0), CornerRadiusF32::same(3.0), ink(rgb(0xE8202A)));
            painter.add(Shape::convex_polygon(vec![p(-2.0, -3.0), p(3.2, 0.0), p(-2.0, 3.0)], ink(Color32::WHITE), Stroke::NONE));
        }
        // Its first letter.
        Platform::Kick => {
            painter.rect_filled(area(-7.0, -7.0, 14.0, 14.0), CornerRadiusF32::same(2.5), ink(rgb(0x4BD21A)));
            let letter = Stroke::new(2.4, ink(rgb(0x0B1206)));
            for (from, to) in [((-3.0, -4.6), (-3.0, 4.6)), ((-2.4, 0.4), (3.0, -4.4)), ((-1.0, -0.6), (3.2, 4.4))] {
                painter.line_segment([p(from.0, from.1), p(to.0, to.1)], letter);
            }
        }
        Platform::Other => icon(painter, rect, Icon::Browser, ink(tone().dim)),
    }
}

/// The mark of a platform that can be switched on and off.
pub fn platform_toggle(ui: &mut Ui, platform: Platform, on: &mut bool, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let (enabled, state) = (ui.is_enabled(), *on);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, state, name));
    if state || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, CornerRadius::same(4), if response.hovered() { tone().hover } else { tone().raised });
    }
    platform_mark(ui.painter(), rect, platform, if state { 1.0 } else { 0.35 });
    response.on_hover_text(name)
}

/// How much two colours differ: <https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio>.
fn contrast(one: Color32, two: Color32) -> f32 {
    let light = |c: Color32| {
        let c = egui::Rgba::from(c);
        0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
    };
    let (one, two) = (light(one), light(two));
    one.max(two) / one.min(two)
}

/// The colour of somebody's name in a chat: the one they chose, or one that they always get, but always so that it
/// can be read on `ground`.
pub fn name_color(chosen: Option<[u8; 3]>, name: &str, ground: Color32) -> Color32 {
    const USUAL: [u32; 8] = [0xE05656, 0xE0894A, 0xC9A227, 0x5FB35A, 0x3FB6A8, 0x4A9BE0, 0x8C7BEA, 0xD166B8];
    let own = || rgb(USUAL[name.bytes().fold(7usize, |all, b| all.wrapping_mul(31).wrapping_add(b.into())) % USUAL.len()]);
    let color = chosen.map_or_else(own, |[r, g, b]| Color32::from_rgb(r, g, b));
    (0..=10).map(|n| color.lerp_to_gamma(tone().text, n as f32 / 10.0)).find(|c| contrast(*c, ground) >= 4.5).unwrap_or(tone().text)
}
