//! How RustyObs looks: colours, letters, icons, and the few controls that the interface library does not
//! have.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::settings::Platform;
use egui::epaint::CornerRadiusF32;
use egui::{Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2};

/// The colours of a theme.
pub struct Tone {
    pub name: &'static str,
    /// Between the docks, and around the canvas.
    pub window: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    /// Below the panels: lists and fields.
    pub sunk: Color32,
    pub text: Color32,
    pub dim: Color32,
    /// Behind what is chosen.
    pub select: Color32,
    /// Around what has the focus or is chosen on the canvas.
    pub line: Color32,
    pub live: Color32,
    pub warn: Color32,
    pub good: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const TONES: [Tone; 4] = [
    Tone {
        name: "Dark",
        window: rgb(0x1A1C23),
        panel: rgb(0x262932),
        raised: rgb(0x3B3F4C),
        hover: rgb(0x4B5060),
        sunk: rgb(0x17191F),
        text: rgb(0xF2F3F6),
        dim: rgb(0xA6ABB8),
        select: rgb(0x2C52C2),
        line: rgb(0x6C92FF),
        live: rgb(0xCB2A44),
        warn: rgb(0xF2B134),
        good: rgb(0x2E9E55),
    },
    Tone {
        name: "Black",
        window: rgb(0x000000),
        panel: rgb(0x121317),
        raised: rgb(0x282B34),
        hover: rgb(0x3A3E4A),
        sunk: rgb(0x050507),
        text: rgb(0xF2F3F6),
        dim: rgb(0x9CA1AE),
        select: rgb(0x2C52C2),
        line: rgb(0x6C92FF),
        live: rgb(0xCB2A44),
        warn: rgb(0xF2B134),
        good: rgb(0x2E9E55),
    },
    // Machine enamel, and iron that glows.
    Tone {
        name: "Enamel",
        window: rgb(0x1F2E2C),
        panel: rgb(0x2A3C39),
        raised: rgb(0x38504B),
        hover: rgb(0x45615B),
        sunk: rgb(0x172321),
        text: rgb(0xECE6D6),
        dim: rgb(0x9DB0A6),
        select: rgb(0x3E7367),
        line: rgb(0x6FB8A2),
        live: rgb(0xC9562B),
        warn: rgb(0xF6AA44),
        good: rgb(0x3E8E6E),
    },
    Tone {
        name: "Light",
        window: rgb(0xCDD0D6),
        panel: rgb(0xEBEDF0),
        raised: rgb(0xD3D7DE),
        hover: rgb(0xBFC5D0),
        sunk: rgb(0xFFFFFF),
        text: rgb(0x16181D),
        dim: rgb(0x555B68),
        select: rgb(0xA9C1FF),
        line: rgb(0x2F5FE0),
        live: rgb(0xD23A52),
        warn: rgb(0x9A6200),
        good: rgb(0x57BE7D),
    },
];

static TONE: AtomicUsize = AtomicUsize::new(0);

/// The theme that is chosen.
pub fn tone() -> &'static Tone {
    &TONES[TONE.load(Ordering::Relaxed).min(TONES.len() - 1)]
}

pub fn numbers(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

/// The letters. Windows' own are what the user's other programs have.
pub fn letters(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let folder = std::path::Path::new(&windows).join("Fonts");
    // Only the last one is always there. The others have what it lacks, such as Cyrillic in a window's title.
    for file in ["segoeui.ttf", "seguisb.ttf", "msgothic.ttc", "malgun.ttf", "msyh.ttc", "seguisym.ttf"] {
        if let Ok(data) = std::fs::read(folder.join(file)) {
            fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(data)));
        }
    }
    fonts.font_data.insert("Barlow".into(), Arc::new(FontData::from_static(include_bytes!("../../../assets/fonts/Barlow-Medium.ttf"))));
    for (family, first) in [(FontFamily::Proportional, "segoeui.ttf"), (FontFamily::Monospace, "segoeui.ttf"), (FontFamily::Name("strong".into()), "seguisb.ttf")] {
        let order = [first, "Barlow", "segoeui.ttf", "msgothic.ttc", "malgun.ttf", "msyh.ttc", "seguisym.ttf"];
        let mut there: Vec<String> = Vec::new();
        for name in order {
            if fonts.font_data.contains_key(name) && !there.iter().any(|t| t == name) {
                there.push(name.into());
            }
        }
        fonts.families.insert(family, there);
    }
    ctx.set_fonts(fonts);
}

/// Puts the theme with this name on.
pub fn dress(ctx: &egui::Context, theme: &str) {
    TONE.store(TONES.iter().position(|t| t.name == theme).unwrap_or(0), Ordering::Relaxed);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(style);
}

fn style(style: &mut egui::Style) {
    let t = tone();
    style.text_styles = [
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Heading, strong(15.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    let s = &mut style.spacing;
    s.item_spacing = vec2(6.0, 5.0);
    s.button_padding = vec2(10.0, 3.0);
    s.interact_size = vec2(36.0, 24.0);
    s.menu_margin = Margin::same(5);
    s.slider_rail_height = 4.0;
    s.combo_width = 80.0;
    s.scroll = egui::style::ScrollStyle::thin();
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.5;
    let v = &mut style.visuals;
    v.dark_mode = t.window.r() < 128;
    v.weak_text_color = Some(t.dim);
    v.panel_fill = t.window;
    v.window_fill = t.panel;
    v.window_stroke = Stroke::new(1.0, t.hover);
    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(4);
    v.extreme_bg_color = t.sunk;
    v.faint_bg_color = t.panel;
    v.hyperlink_color = t.line;
    v.warn_fg_color = t.warn;
    v.error_fg_color = t.warn;
    v.selection.bg_fill = t.select;
    v.selection.stroke = Stroke::new(1.0, t.text);
    v.text_cursor.stroke = Stroke::new(1.5, t.line);
    for (widget, fill, edge) in [
        (&mut v.widgets.noninteractive, t.panel, t.raised),
        (&mut v.widgets.inactive, t.raised, Color32::TRANSPARENT),
        (&mut v.widgets.hovered, t.hover, Color32::TRANSPARENT),
        (&mut v.widgets.active, t.hover, t.line),
        (&mut v.widgets.open, t.hover, Color32::TRANSPARENT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, edge);
        widget.fg_stroke = Stroke::new(1.0, t.text);
        widget.corner_radius = CornerRadius::same(4);
        widget.expansion = 0.0;
    }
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
    Game,
    Webcam,
    Picture,
    Text,
    Color,
    Settings,
    More,
    Folder,
    Warning,
    Close,
    Up,
    Down,
    Filters,
    Fit,
    Pause,
    Play,
    Application,
    Media,
    Slides,
    Browser,
    Scene,
    Restart,
    Stop,
    Back,
    Forward,
    Split,
    Mark,
    Save,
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
        Icon::Fit => {
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                line(&[(3.5 * x, 5.5 * y), (7.0 * x, 5.5 * y), (7.0 * x, 2.5 * y)]);
            }
            frame(-3.5, -2.0, 7.0, 4.0);
        }
        Icon::Game => {
            _ = painter.rect_stroke(Rect::from_min_size(p(-7.5, -4.5), vec2(15.0, 9.5)), CornerRadiusF32::same(4.5), stroke, StrokeKind::Middle);
            line(&[(-5.0, 0.25), (-1.0, 0.25)]);
            line(&[(-3.0, -1.75), (-3.0, 2.25)]);
            painter.circle_filled(p(2.0, 1.6), 1.1, color);
            painter.circle_filled(p(4.4, -1.1), 1.1, color);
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
        Icon::More => (-1..=1).for_each(|n| _ = painter.circle_filled(p(n as f32 * 5.0, 0.0), 1.5, color)),
        Icon::Folder => closed(&[(-7.0, 5.5), (-7.0, -5.0), (-2.5, -5.0), (-0.5, -3.0), (7.0, -3.0), (7.0, 5.5)]),
        Icon::Warning => {
            closed(&[(0.0, -6.5), (7.0, 6.0), (-7.0, 6.0)]);
            line(&[(0.0, -2.0), (0.0, 2.0)]);
            filled(&[(-0.9, 3.4), (0.9, 3.4), (0.9, 5.0), (-0.9, 5.0)]);
        }
        Icon::Close => {
            line(&[(-3.8, -3.8), (3.8, 3.8)]);
            line(&[(3.8, -3.8), (-3.8, 3.8)]);
        }
        Icon::Up => line(&[(-5.0, 2.5), (0.0, -2.5), (5.0, 2.5)]),
        Icon::Down => line(&[(-5.0, -2.5), (0.0, 2.5), (5.0, -2.5)]),
        Icon::Filters => {
            for (y, knob) in [(-4.5, 2.5), (0.0, -2.5), (4.5, 1.0)] {
                line(&[(-6.5, y), (6.5, y)]);
                painter.circle_filled(p(knob, y), 2.2, color);
            }
        }
        Icon::Pause => {
            filled(&[(-4.5, -5.5), (-1.5, -5.5), (-1.5, 5.5), (-4.5, 5.5)]);
            filled(&[(1.5, -5.5), (4.5, -5.5), (4.5, 5.5), (1.5, 5.5)]);
        }
        Icon::Play => filled(&[(-4.0, -6.0), (6.0, 0.0), (-4.0, 6.0)]),
        Icon::Application => {
            for (x, y) in [(-6.0, -6.0), (1.0, -6.0), (-6.0, 1.0), (1.0, 1.0)] {
                frame(x, y, 5.0, 5.0);
            }
        }
        Icon::Media => {
            frame(-7.0, -5.5, 14.0, 11.0);
            filled(&[(-2.2, -3.0), (3.2, 0.0), (-2.2, 3.0)]);
        }
        Icon::Slides => {
            frame(-7.0, -3.5, 11.0, 9.5);
            line(&[(-4.0, -6.0), (7.0, -6.0), (7.0, 3.0)]);
        }
        Icon::Browser => {
            painter.circle_stroke(c, 6.5, stroke);
            line(&[(-6.5, 0.0), (6.5, 0.0)]);
            for side in [-1.0, 1.0] {
                let edge = |n: i32| p(side * 3.0 * (std::f32::consts::PI * n as f32 / 12.0).sin(), -6.5 + 13.0 * n as f32 / 12.0);
                painter.line((0..=12).map(edge).collect(), stroke);
            }
        }
        Icon::Scene => {
            frame(-7.0, -5.5, 14.0, 11.0);
            frame(-4.0, -2.5, 6.0, 5.0);
        }
        Icon::Restart => {
            filled(&[(6.0, -5.5), (6.0, 5.5), (-2.5, 0.0)]);
            filled(&[(-6.0, -5.5), (-3.5, -5.5), (-3.5, 5.5), (-6.0, 5.5)]);
        }
        Icon::Back => [1.0, 7.0].iter().for_each(|x| filled(&[(*x, -5.0), (*x, 5.0), (x - 6.5, 0.0)])),
        Icon::Forward => [-1.0, -7.0].iter().for_each(|x| filled(&[(*x, -5.0), (x + 6.5, 0.0), (*x, 5.0)])),
        Icon::Stop => filled(&[(-5.0, -5.0), (5.0, -5.0), (5.0, 5.0), (-5.0, 5.0)]),
        Icon::Split => {
            closed(&[(-7.0, -4.5), (-3.0, -4.5), (-3.0, 4.5), (-7.0, 4.5)]);
            closed(&[(3.0, -4.5), (7.0, -4.5), (7.0, 4.5), (3.0, 4.5)]);
            [-6.5, -1.5, 3.5].iter().for_each(|y| line(&[(0.0, *y), (0.0, y + 3.0)]));
        }
        Icon::Mark => closed(&[(-4.0, -6.5), (4.0, -6.5), (4.0, 6.0), (0.0, 2.5), (-4.0, 6.0)]),
        Icon::Save => {
            line(&[(0.0, -6.5), (0.0, 1.5)]);
            line(&[(-3.5, -2.0), (0.0, 1.5), (3.5, -2.0)]);
            line(&[(-6.5, 2.0), (-6.5, 6.0), (6.5, 6.0), (6.5, 2.0)]);
        }
    }
}

/// The mark, as in `assets/logo.svg`, in a square on `ground`.
pub fn mark(painter: &Painter, rect: Rect, ground: Color32) {
    const RUST: Color32 = rgb(0xC9562B);
    let scale = rect.width() / 256.0;
    let p = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
    painter.add(Shape::convex_polygon(vec![p(120.0, 140.0), p(160.0, 128.0), p(210.0, 212.0), p(163.0, 212.0)], RUST, Stroke::NONE));
    let nut = (0..6).map(|n| (n as f32 * 60.0).to_radians()).map(|a| p(138.0 + 70.0 * a.cos(), 106.0 + 70.0 * a.sin())).collect();
    painter.add(Shape::convex_polygon(nut, RUST, Stroke::NONE));
    painter.circle_filled(p(138.0, 106.0), 36.0 * scale, ground);
    painter.rect_filled(Rect::from_min_max(p(52.0, 45.0), p(90.0, 212.0)), CornerRadiusF32::same(6.0 * scale), rgb(0xECE6D6));
    painter.circle_filled(p(138.0, 106.0), 18.0 * scale, rgb(0xF6AA44));
}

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

/// A button that is only an icon. `tip` says what it does, also to screen readers.
pub fn icon_button(ui: &mut Ui, what: Icon, tip: &str) -> Response {
    icon_toggle(ui, what, tip, tone().dim)
}

pub fn icon_toggle(ui: &mut Ui, what: Icon, tip: &str, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    if ui.is_rect_visible(rect) {
        let hot = enabled && (response.hovered() || response.has_focus());
        if hot {
            ui.painter().rect_filled(rect, CornerRadius::same(4), tone().raised);
        }
        let color = if !enabled { color.gamma_multiply(0.4) } else if hot && color == tone().dim { tone().text } else { color };
        icon(ui.painter(), rect, what, color);
    }
    response.on_hover_text(tip)
}

/// A button as wide as there is room. `fill`: what it is on, if that is not a button's usual colour.
pub fn wide_button(ui: &mut Ui, width: f32, text: &str, fill: Option<Color32>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let hot = enabled && response.hovered();
    let ink = if !enabled { tone().dim } else if fill.is_some() { Color32::WHITE } else { tone().text };
    let ground = match fill {
        _ if !enabled => tone().raised.gamma_multiply(0.6),
        Some(fill) => if hot { fill.lerp_to_gamma(Color32::WHITE, 0.12) } else { fill },
        None => if hot { tone().hover } else { tone().raised },
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), ground);
    if response.has_focus() {
        painter.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5, tone().line), StrokeKind::Inside);
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(13.0), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 8.0);
    let galley = painter.layout_job(job);
    painter.galley(Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).min, galley, ink);
    response
}

/// What is typed there does not stay in memory to be undone, once the user is elsewhere.
pub fn forget(ui: &Ui, typed: &Response) {
    if !typed.has_focus() {
        ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(typed.id));
    }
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
    ui.painter().rect_filled(rect, CornerRadiusF32::same(radius), if *on { tone().select } else { tone().sunk });
    let edge = if response.has_focus() { tone().line } else { tone().hover };
    ui.painter().rect_stroke(rect, CornerRadiusF32::same(radius), Stroke::new(1.0, edge), StrokeKind::Inside);
    let knob = pos2(egui::lerp(rect.left() + radius..=rect.right() - radius, along), rect.center().y);
    ui.painter().circle_filled(knob, radius - 4.0, if *on { Color32::WHITE } else { tone().dim });
    response
}

/// `text`, cut off with an ellipsis where it does not fit.
pub fn short_text(painter: &Painter, at: Pos2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    painter.galley(Align2::LEFT_CENTER.anchor_size(at, galley.size()).min, galley, color);
}
