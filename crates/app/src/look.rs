//! How RustyObs looks: machine enamel, and rust where something runs. Colours, type, icons, and the few
//! controls that the interface library does not have.

use std::sync::Arc;

use egui::epaint::CornerRadiusF32;
use egui::{Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2};

pub const ENAMEL: Color32 = Color32::from_rgb(0x1F, 0x2E, 0x2C);
pub const PANEL: Color32 = Color32::from_rgb(0x2A, 0x3C, 0x39);
pub const RAISED: Color32 = Color32::from_rgb(0x38, 0x50, 0x4B);
pub const HOVER: Color32 = Color32::from_rgb(0x45, 0x61, 0x5B);
/// Below the panels: fields, and the room around the canvas.
pub const SUNK: Color32 = Color32::from_rgb(0x17, 0x23, 0x21);
pub const BONE: Color32 = Color32::from_rgb(0xEC, 0xE6, 0xD6);
pub const LICHEN: Color32 = Color32::from_rgb(0x9D, 0xB0, 0xA6);
pub const RUST: Color32 = Color32::from_rgb(0xC9, 0x56, 0x2B);
pub const EMBER: Color32 = Color32::from_rgb(0xDB, 0x69, 0x3B);
pub const GLOW: Color32 = Color32::from_rgb(0xF6, 0xAA, 0x44);
pub const PATINA: Color32 = Color32::from_rgb(0x6F, 0xB8, 0xA2);

pub fn numbers(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("numbers".into()))
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn dress(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    let all: [(&str, &[u8]); 4] = [
        ("regular", include_bytes!("../../../assets/fonts/Barlow-Regular.ttf")),
        ("medium", include_bytes!("../../../assets/fonts/Barlow-Medium.ttf")),
        ("strong", include_bytes!("../../../assets/fonts/Barlow-SemiBold.ttf")),
        ("numbers", include_bytes!("../../../assets/fonts/BarlowCondensed-Medium.ttf")),
    ];
    for (name, data) in all {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(data)));
    }
    // What Barlow lacks, such as Cyrillic or Greek in a window's title, Windows has.
    let mut others = Vec::new();
    for file in ["segoeui.ttf", "msgothic.ttc", "malgun.ttf", "msyh.ttc", "seguisym.ttf"] {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        if let Ok(data) = std::fs::read(std::path::Path::new(&windows).join("Fonts").join(file)) {
            fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(data)));
            others.push(file.to_owned());
        }
    }
    for (family, first) in [
        (FontFamily::Proportional, "medium"),
        (FontFamily::Monospace, "numbers"),
        (FontFamily::Name("regular".into()), "regular"),
        (FontFamily::Name("strong".into()), "strong"),
        (FontFamily::Name("numbers".into()), "numbers"),
    ] {
        fonts.families.insert(family, std::iter::once(first.to_owned()).chain(others.iter().cloned()).collect());
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(style);
}

fn style(style: &mut egui::Style) {
    style.text_styles = [
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(12.5, FontFamily::Name("regular".into()))),
        (TextStyle::Heading, strong(16.0)),
        (TextStyle::Monospace, numbers(15.0)),
    ]
    .into();
    style.drag_value_text_style = TextStyle::Monospace;
    let s = &mut style.spacing;
    s.item_spacing = vec2(8.0, 6.0);
    s.button_padding = vec2(10.0, 4.0);
    s.interact_size = vec2(36.0, 26.0);
    s.menu_margin = Margin::same(6);
    s.slider_rail_height = 4.0;
    s.combo_width = 80.0;
    s.scroll = egui::style::ScrollStyle::thin();
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.5;
    let v = &mut style.visuals;
    v.dark_mode = true;
    v.weak_text_color = Some(LICHEN);
    v.panel_fill = ENAMEL;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0, HOVER);
    v.window_corner_radius = CornerRadius::same(5);
    v.menu_corner_radius = CornerRadius::same(5);
    v.extreme_bg_color = SUNK;
    v.faint_bg_color = PANEL;
    v.hyperlink_color = PATINA;
    v.warn_fg_color = GLOW;
    v.error_fg_color = GLOW;
    v.selection.bg_fill = Color32::from_rgb(0x3E, 0x73, 0x67);
    v.selection.stroke = Stroke::new(1.0, BONE);
    v.text_cursor.stroke = Stroke::new(1.5, PATINA);
    for (widget, fill, edge) in [
        (&mut v.widgets.noninteractive, PANEL, Color32::from_rgb(0x36, 0x4B, 0x47)),
        (&mut v.widgets.inactive, RAISED, Color32::TRANSPARENT),
        (&mut v.widgets.hovered, HOVER, Color32::TRANSPARENT),
        (&mut v.widgets.active, HOVER, PATINA),
        (&mut v.widgets.open, HOVER, Color32::TRANSPARENT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, edge);
        widget.fg_stroke = Stroke::new(1.0, BONE);
        widget.corner_radius = CornerRadius::same(4);
        widget.expansion = 0.0;
    }
}

/// A plate that a part of the window is on.
pub fn plate() -> Frame {
    Frame::new().fill(PANEL).corner_radius(CornerRadius::same(5)).inner_margin(Margin::same(10))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Add,
    Remove,
    Seen,
    Hidden,
    Locked,
    Open,
    Heard,
    Silent,
    Microphone,
    Display,
    Window,
    Webcam,
    Picture,
    Text,
    Color,
    Settings,
    Undo,
    Redo,
    More,
    Folder,
    Warning,
}

/// Draws an icon in the middle of `rect`, 16 units large.
pub fn icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let p = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    let stroke = Stroke::new(1.5, color);
    let line = |points: &[(f32, f32)]| _ = painter.line(points.iter().map(|(x, y)| p(*x, *y)).collect(), stroke);
    let closed = |points: &[(f32, f32)]| _ = painter.add(Shape::closed_line(points.iter().map(|(x, y)| p(*x, *y)).collect(), stroke));
    let filled = |points: &[(f32, f32)]| _ = painter.add(Shape::convex_polygon(points.iter().map(|(x, y)| p(*x, *y)).collect(), color, Stroke::NONE));
    let frame = |x: f32, y: f32, w: f32, h: f32| _ = painter.rect_stroke(Rect::from_min_size(p(x, y), vec2(w, h)), CornerRadiusF32::same(1.5), stroke, StrokeKind::Middle);
    let arc = |x: f32, y: f32, r: f32, from: f32, to: f32| {
        let points = (0..=12).map(|n| (from + (to - from) * n as f32 / 12.0).to_radians()).map(|a| p(x + r * a.cos(), y + r * a.sin())).collect();
        _ = painter.line(points, stroke);
    };
    let eye = || {
        for side in [-1.0, 1.0] {
            let lid = |n: i32| p(-7.0 + 14.0 * n as f32 / 12.0, side * 4.6 * (std::f32::consts::PI * n as f32 / 12.0).sin());
            painter.line((0..=12).map(lid).collect(), stroke);
        }
    };
    match icon {
        Icon::Add => {
            line(&[(-5.5, 0.0), (5.5, 0.0)]);
            line(&[(0.0, -5.5), (0.0, 5.5)]);
        }
        Icon::Remove => {
            line(&[(-6.0, -4.0), (6.0, -4.0)]);
            line(&[(-2.0, -4.0), (-2.0, -6.0), (2.0, -6.0), (2.0, -4.0)]);
            line(&[(-4.5, -4.0), (-3.8, 6.0), (3.8, 6.0), (4.5, -4.0)]);
        }
        Icon::Seen => {
            eye();
            painter.circle_filled(c, 2.0, color);
        }
        Icon::Hidden => {
            eye();
            line(&[(-5.5, 5.5), (5.5, -5.5)]);
        }
        Icon::Locked | Icon::Open => {
            frame(-5.0, -0.5, 10.0, 7.0);
            if icon == Icon::Locked { arc(0.0, -1.5, 3.0, 180.0, 360.0) } else { arc(0.0, -3.5, 3.0, 180.0, 330.0) }
        }
        Icon::Heard | Icon::Silent => {
            closed(&[(-7.0, -2.0), (-4.5, -2.0), (-1.0, -5.0), (-1.0, 5.0), (-4.5, 2.0), (-7.0, 2.0)]);
            if icon == Icon::Heard {
                arc(0.5, 0.0, 3.0, -50.0, 50.0);
                arc(0.5, 0.0, 6.0, -50.0, 50.0);
            } else {
                line(&[(2.0, -2.5), (7.0, 2.5)]);
                line(&[(7.0, -2.5), (2.0, 2.5)]);
            }
        }
        Icon::Microphone => {
            painter.rect_stroke(Rect::from_min_size(p(-2.5, -7.0), vec2(5.0, 8.5)), CornerRadiusF32::same(2.5), stroke, StrokeKind::Middle);
            arc(0.0, -1.0, 5.0, 0.0, 180.0);
            line(&[(0.0, 4.0), (0.0, 7.0)]);
        }
        Icon::Display => {
            frame(-7.0, -6.0, 14.0, 9.5);
            line(&[(0.0, 3.5), (0.0, 6.5)]);
            line(&[(-3.5, 6.5), (3.5, 6.5)]);
        }
        Icon::Window => {
            frame(-7.0, -6.0, 14.0, 12.0);
            line(&[(-7.0, -2.5), (7.0, -2.5)]);
        }
        Icon::Webcam => {
            painter.circle_stroke(p(0.0, -1.5), 5.0, stroke);
            painter.circle_filled(p(0.0, -1.5), 1.8, color);
            line(&[(-4.5, 6.5), (4.5, 6.5)]);
        }
        Icon::Picture => {
            frame(-7.0, -6.0, 14.0, 12.0);
            line(&[(-6.0, 4.0), (-2.0, -1.0), (1.0, 2.5), (3.0, 0.5), (6.0, 4.0)]);
            painter.circle_filled(p(3.5, -2.8), 1.3, color);
        }
        Icon::Text => {
            line(&[(-5.5, -3.5), (-5.5, -6.0), (5.5, -6.0), (5.5, -3.5)]);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
            line(&[(-2.5, 6.0), (2.5, 6.0)]);
        }
        Icon::Color => {
            line(&[(-4.2, 1.0), (0.0, -7.0), (4.2, 1.0)]);
            arc(0.0, 2.2, 4.4, -16.0, 196.0);
        }
        Icon::Settings => {
            // A nut, as in the logo.
            closed(&[(7.0, 0.0), (3.5, 6.1), (-3.5, 6.1), (-7.0, 0.0), (-3.5, -6.1), (3.5, -6.1)]);
            painter.circle_stroke(c, 2.6, stroke);
        }
        Icon::Undo | Icon::Redo => {
            let m = if icon == Icon::Undo { 1.0 } else { -1.0 };
            line(&[(-3.0 * m, -6.0), (-6.5 * m, -2.5), (-3.0 * m, 1.0)]);
            line(&[(-6.5 * m, -2.5), (3.0 * m, -2.5)]);
            if icon == Icon::Undo { arc(3.0, 1.2, 3.7, -90.0, 90.0) } else { arc(-3.0, 1.2, 3.7, 90.0, 270.0) }
        }
        Icon::More => (-1..=1).for_each(|n| _ = painter.circle_filled(p(n as f32 * 5.0, 0.0), 1.5, color)),
        Icon::Folder => closed(&[(-7.0, 5.5), (-7.0, -5.0), (-2.5, -5.0), (-0.5, -3.0), (7.0, -3.0), (7.0, 5.5)]),
        Icon::Warning => {
            closed(&[(0.0, -6.5), (7.0, 6.0), (-7.0, 6.0)]);
            line(&[(0.0, -2.0), (0.0, 2.0)]);
            filled(&[(-0.9, 3.4), (0.9, 3.4), (0.9, 5.0), (-0.9, 5.0)]);
        }
    }
}

/// The mark, as in `assets/logo.svg`, in a square.
pub fn mark(painter: &Painter, rect: Rect) {
    let scale = rect.width() / 256.0;
    let p = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
    painter.add(Shape::convex_polygon(vec![p(120.0, 140.0), p(160.0, 128.0), p(210.0, 212.0), p(163.0, 212.0)], RUST, Stroke::NONE));
    let nut = (0..6).map(|n| (n as f32 * 60.0).to_radians()).map(|a| p(138.0 + 70.0 * a.cos(), 106.0 + 70.0 * a.sin())).collect();
    painter.add(Shape::convex_polygon(nut, RUST, Stroke::NONE));
    painter.circle_filled(p(138.0, 106.0), 36.0 * scale, ENAMEL);
    painter.rect_filled(Rect::from_min_max(p(52.0, 45.0), p(90.0, 212.0)), CornerRadiusF32::same(6.0 * scale), BONE);
    painter.circle_filled(p(138.0, 106.0), 18.0 * scale, GLOW);
}

/// A button that is only an icon. `tip` says what it does, also to screen readers.
pub fn icon_button(ui: &mut Ui, what: Icon, tip: &str) -> Response {
    icon_toggle(ui, what, tip, LICHEN)
}

pub fn icon_toggle(ui: &mut Ui, what: Icon, tip: &str, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    if ui.is_rect_visible(rect) {
        let hot = enabled && (response.hovered() || response.has_focus());
        if hot {
            ui.painter().rect_filled(rect, CornerRadius::same(4), RAISED);
        }
        let color = if !enabled { color.gamma_multiply(0.4) } else if hot && color == LICHEN { BONE } else { color };
        icon(ui.painter(), rect, what, color);
    }
    response.on_hover_text(tip)
}

/// The two large buttons. One that is `on` is rust all over; one that `leads` is too, but calmer.
pub fn large_button(ui: &mut Ui, width: f32, text: &str, on: bool, leads: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 44.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let hot = enabled && response.hovered();
    let (fill, ink) = match (enabled, on || leads, hot) {
        (false, ..) => (RAISED.gamma_multiply(0.6), LICHEN),
        (_, true, false) => (RUST, Color32::WHITE),
        (_, true, true) => (EMBER, Color32::WHITE),
        (_, false, false) => (RAISED, BONE),
        (_, false, true) => (HOVER, BONE),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(5), fill);
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), CornerRadius::same(7), Stroke::new(1.5, PATINA), StrokeKind::Middle);
    }
    let galley = painter.layout_no_wrap(text.into(), strong(16.0), ink);
    let mark = if on || !leads { 18.0 } else { 0.0 };
    let from = rect.center() - vec2((galley.size().x + mark) / 2.0, galley.size().y / 2.0);
    if on {
        painter.rect_filled(Rect::from_center_size(pos2(from.x + 5.0, rect.center().y), Vec2::splat(10.0)), CornerRadius::same(1), ink);
    } else if !leads {
        painter.circle_filled(pos2(from.x + 5.0, rect.center().y), 5.5, if enabled { EMBER } else { ink });
    }
    painter.galley(from + vec2(mark, 0.0), galley, ink);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A switch.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(32.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let (enabled, state) = (ui.is_enabled(), *on);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, state, name));
    let along = ui.ctx().animate_bool(response.id, *on);
    let radius = rect.height() / 2.0;
    ui.painter().rect_filled(rect, CornerRadiusF32::same(radius), if *on { PATINA.gamma_multiply(0.8) } else { SUNK });
    let edge = if response.has_focus() { PATINA } else { HOVER };
    ui.painter().rect_stroke(rect, CornerRadiusF32::same(radius), Stroke::new(1.0, edge), StrokeKind::Inside);
    let knob = pos2(egui::lerp(rect.left() + radius..=rect.right() - radius, along), rect.center().y);
    ui.painter().circle_filled(knob, radius - 4.0, if *on { Color32::WHITE } else { LICHEN });
    response
}

/// `text`, cut off with an ellipsis where it does not fit.
pub fn short_text(painter: &Painter, at: Pos2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    painter.galley(Align2::LEFT_CENTER.anchor_size(at, galley.size()).min, galley, color);
}
