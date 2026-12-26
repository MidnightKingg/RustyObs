//! How Umbercast looks: colours, letters, icons, and the few controls that the interface library does not
//! have. The program and its setup both look like this.

pub mod window;

use std::cell::Cell;
use std::ops::RangeInclusive;
use std::sync::Arc;

use egui::epaint::{CornerRadiusF32, Shadow};
use egui::{Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Margin, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

/// Where those who like Umbercast can leave a tip.
pub const TIP: &str = "https://streamelements.com/midnightkingg/tip";

/// The orange of the mark.
pub const RUST: Color32 = rgb(0xC9562B);

/// How everything looks: the colours, and how round, how far apart and how large things are.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    /// Between the panels, and around the canvas.
    #[serde(with = "hex")]
    pub window: Color32,
    #[serde(with = "hex")]
    pub panel: Color32,
    #[serde(with = "hex")]
    pub raised: Color32,
    #[serde(with = "hex")]
    pub hover: Color32,
    /// Below the panels: lists and fields.
    #[serde(with = "hex")]
    pub sunk: Color32,
    #[serde(with = "hex")]
    pub text: Color32,
    #[serde(with = "hex")]
    pub dim: Color32,
    /// Behind what is chosen, and of the button that is meant.
    #[serde(with = "hex")]
    pub select: Color32,
    /// Around what has the focus or is chosen.
    #[serde(with = "hex")]
    pub line: Color32,
    #[serde(with = "hex")]
    pub live: Color32,
    #[serde(with = "hex")]
    pub warn: Color32,
    #[serde(with = "hex")]
    pub good: Color32,
    /// How round the panels are, in points. What is in them is a little less so.
    pub round: f32,
    /// How far apart things are; 1 is as usual.
    pub space: f32,
    /// How large the letters are, in points; 13 is as usual.
    pub letters: f32,
}

/// Colours in files are what people know from elsewhere: `#C9562B`.
mod hex {
    use egui::Color32;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(color: &Color32, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Color32, D::Error> {
        let text = String::deserialize(from)?;
        let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        digits.and_then(|d| u32::from_str_radix(d, 16).ok()).map(super::rgb).ok_or_else(|| D::Error::custom("a colour is written as #RRGGBB"))
    }
}

pub const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const ROUND: RangeInclusive<f32> = 0.0..=20.0;
pub const SPACE: RangeInclusive<f32> = 0.6..=1.6;
pub const LETTERS: RangeInclusive<f32> = 11.0..=16.0;

const fn made(colors: [u32; 12], round: f32, space: f32) -> Tone {
    let [window, panel, raised, hover, sunk, text, dim, select, line, live, warn, good] = colors;
    Tone {
        window: rgb(window),
        panel: rgb(panel),
        raised: rgb(raised),
        hover: rgb(hover),
        sunk: rgb(sunk),
        text: rgb(text),
        dim: rgb(dim),
        select: rgb(select),
        line: rgb(line),
        live: rgb(live),
        warn: rgb(warn),
        good: rgb(good),
        round,
        space,
        letters: 13.0,
    }
}

/// The one that is on at first.
const GRAPHITE: Tone = made([0x151618, 0x212326, 0x303338, 0x3E4248, 0x191B1D, 0xF0F0EE, 0xA7A9AD, 0x0C6B62, 0x35C2B1, 0xD02F49, 0xF2B134, 0x3FB56B], 4.0, 0.9);

/// Those that come with the program: name, letters, and the rest.
const THEMES: [(&str, &str, Tone); 8] = [
    ("Graphite", if cfg!(windows) { "Bahnschrift" } else { USUAL }, GRAPHITE),
    // The colours of the mark, in the dark.
    ("Umbercast", USUAL, made([0x141B1A, 0x1F2A28, 0x2C3B38, 0x3A4D49, 0x172120, 0xECE6D6, 0x9DB0A6, 0xA9461F, 0xE9814F, 0xD02F49, 0xF6AA44, 0x4FA885], 10.0, 1.0)),
    // Machine enamel, and iron that glows.
    ("Enamel", USUAL, made([0x1F2E2C, 0x2A3C39, 0x38504B, 0x45615B, 0x21302D, 0xECE6D6, 0xA9BBB1, 0x2F6B5D, 0x6FB8A2, 0xC4342F, 0xF6AA44, 0x5DB894], 6.0, 1.0)),
    ("Midnight", USUAL, made([0x0F101A, 0x1A1C2E, 0x292C46, 0x383C5E, 0x131522, 0xEEF0FA, 0xA5AACB, 0x5847C0, 0xA08FFF, 0xD22C52, 0xFFC061, 0x45B98A], 14.0, 1.1)),
    ("Plum", USUAL, made([0x1A1017, 0x291A25, 0x3D2938, 0x523A4B, 0x20141D, 0xF5E9EE, 0xC4A9B7, 0x9C2F66, 0xF07DB1, 0xCF3030, 0xFFB454, 0x57B98B], 16.0, 1.1)),
    ("Black", USUAL, made([0x000000, 0x0F1011, 0x232527, 0x33363A, 0x060606, 0xF4F4F2, 0xA3A5A9, 0x7A4B00, 0xF6AA44, 0xD02F49, 0xFFD166, 0x3FB56B], 8.0, 1.0)),
    ("Light", USUAL, made([0xD8D2C4, 0xF5F1E8, 0xE3DCCD, 0xD3CAB7, 0xFFFDF8, 0x1F2E2C, 0x56645E, 0xF2BFA2, 0xB5461F, 0xC42840, 0x865200, 0x247A58], 10.0, 1.0)),
    ("High Contrast", USUAL, made([0x000000, 0x181818, 0x303030, 0x484848, 0x000000, 0xFFFFFF, 0xE2E2E2, 0x0B4FB3, 0xFFE600, 0xD80027, 0xFFD000, 0x2BD96B], 2.0, 1.1)),
];

/// A look with a name: one that comes with the program, or one of the user's own.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub name: String,
    /// One of `fonts`.
    pub font: String,
    pub tone: Tone,
}

impl Default for Theme {
    fn default() -> Self {
        Self::all().remove(0)
    }
}

impl Theme {
    /// Those that come with the program.
    pub fn all() -> Vec<Self> {
        THEMES.iter().map(|(name, font, tone)| Self { name: (*name).into(), font: (*font).into(), tone: *tone }).collect()
    }

    /// Makes what was edited by hand, or comes from somebody else, right.
    pub fn mended(mut self) -> Self {
        let usual = Tone::default();
        for (value, range, usual) in [(&mut self.tone.round, ROUND, usual.round), (&mut self.tone.space, SPACE, usual.space), (&mut self.tone.letters, LETTERS, usual.letters)] {
            *value = if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { usual };
        }
        self
    }
}

impl Default for Tone {
    fn default() -> Self {
        GRAPHITE
    }
}

impl Tone {
    /// Its colours, with what they are called.
    pub fn colors(&mut self) -> [(&'static str, &mut Color32); 12] {
        [
            ("Window", &mut self.window),
            ("Panels", &mut self.panel),
            ("Buttons", &mut self.raised),
            ("Under the Mouse", &mut self.hover),
            ("Lists and Fields", &mut self.sunk),
            ("Text", &mut self.text),
            ("Quiet Text", &mut self.dim),
            ("Accent", &mut self.select),
            ("Outlines", &mut self.line),
            ("On Air", &mut self.live),
            ("Warnings", &mut self.warn),
            ("All Is Well", &mut self.good),
        ]
    }
}

thread_local! {
    /// Of the thread that draws windows.
    static TONE: Cell<Tone> = const { Cell::new(GRAPHITE) };
}

/// How everything looks now.
pub fn tone() -> Tone {
    TONE.get()
}

/// How round lists, buttons and fields are.
pub fn corners() -> CornerRadius {
    CornerRadius::same((tone().round * 0.6).round() as u8)
}

/// How round panels and windows are.
pub fn panel_corners() -> CornerRadius {
    CornerRadius::same(tone().round.round() as u8)
}

/// How much two colours differ: <https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio>.
pub fn contrast(one: Color32, two: Color32) -> f32 {
    let light = |c: Color32| {
        let c = egui::Rgba::from(c);
        0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
    };
    let (one, two) = (light(one), light(two));
    one.max(two) / one.min(two)
}

/// What can be read on a ground, whichever colour the user gave it.
pub fn ink_on(ground: Color32) -> Color32 {
    let (light, dark) = (Color32::WHITE, rgb(0x14181A));
    if contrast(light, ground) >= 4.0 || contrast(light, ground) > contrast(dark, ground) { light } else { dark }
}

/// Letters of this size, if those of the theme are as usual.
fn sized(size: f32, family: FontFamily) -> FontId {
    FontId::new((size * tone().letters / 13.0 * 2.0).round() / 2.0, family)
}

pub fn plain(size: f32) -> FontId {
    sized(size, FontFamily::Proportional)
}

pub fn numbers(size: f32) -> FontId {
    sized(size, FontFamily::Monospace)
}

pub fn strong(size: f32) -> FontId {
    sized(size, FontFamily::Name("strong".into()))
}

/// The system's own letters, which are what the user's other programs have.
const USUAL: &str = if cfg!(windows) { "Segoe UI" } else { "System" };
/// What is there to choose from: their name, and what `read` knows the usual and the strong ones by. Barlow comes with the
/// program.
#[cfg(windows)]
const FONTS: &[(&str, &str, &str)] = &[
    (USUAL, "segoeui.ttf", "seguisb.ttf"),
    ("Barlow", "Barlow", "Barlow"),
    ("Bahnschrift", "bahnschrift.ttf", "bahnschrift.ttf"),
    ("Arial", "arial.ttf", "arialbd.ttf"),
    ("Calibri", "calibri.ttf", "calibrib.ttf"),
    ("Candara", "candara.ttf", "candarab.ttf"),
    ("Consolas", "consola.ttf", "consolab.ttf"),
    ("Corbel", "corbel.ttf", "corbelb.ttf"),
    ("Georgia", "georgia.ttf", "georgiab.ttf"),
    ("Tahoma", "tahoma.ttf", "tahomabd.ttf"),
    ("Trebuchet MS", "trebuc.ttf", "trebucbd.ttf"),
    ("Verdana", "verdana.ttf", "verdanab.ttf"),
];
#[cfg(target_os = "macos")]
const FONTS: &[(&str, &str, &str)] = &[
    (USUAL, "sans-serif", "sans-serif bold"),
    ("Barlow", "Barlow", "Barlow"),
    ("Arial", "Arial", "Arial bold"),
    ("Georgia", "Georgia", "Georgia bold"),
    ("Helvetica Neue", "Helvetica Neue", "Helvetica Neue bold"),
    ("Menlo", "Menlo", "Menlo bold"),
    ("Trebuchet MS", "Trebuchet MS", "Trebuchet MS bold"),
    ("Verdana", "Verdana", "Verdana bold"),
];
#[cfg(target_os = "linux")]
const FONTS: &[(&str, &str, &str)] = &[
    (USUAL, "sans-serif", "sans-serif bold"),
    ("Barlow", "Barlow", "Barlow"),
    ("DejaVu Sans", "DejaVu Sans", "DejaVu Sans bold"),
    ("Liberation Sans", "Liberation Sans", "Liberation Sans bold"),
    ("Noto Sans", "Noto Sans", "Noto Sans bold"),
    ("Ubuntu", "Ubuntu", "Ubuntu bold"),
];
/// Those that have what the others lack, such as Cyrillic in a window's title.
const OTHERS: &[&str] = if cfg!(windows) { &["segoeui.ttf", "msgothic.ttc", "malgun.ttf", "msyh.ttc", "seguisym.ttf"] } else if cfg!(target_os = "macos") { &["sans-serif", "Hiragino Sans GB", "Apple SD Gothic Neo", "Apple Symbols", "Arial Unicode MS"] } else { &["sans-serif", "Noto Sans CJK SC", "Noto Sans Symbols", "Noto Sans Symbols 2", "DejaVu Sans"] };

#[cfg(windows)]
fn font_file(file: &str) -> std::path::PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::Path::new(&windows).join("Fonts").join(file)
}

#[cfg(windows)]
fn read(file: &str) -> Option<FontData> {
    std::fs::read(font_file(file)).ok().map(FontData::from_owned)
}

#[cfg(not(windows))]
fn read(name: &str) -> Option<FontData> {
    let (data, index) = umbercast_win::draw::font_file(name.trim_end_matches(" bold"), name.ends_with(" bold"))?;
    Some(FontData { index, ..FontData::from_owned(data) })
}

/// The letters that this computer has.
pub fn fonts() -> Vec<&'static str> {
    #[cfg(windows)]
    let there = |(_, file, _): &(&str, &str, &str)| font_file(file).is_file();
    #[cfg(not(windows))]
    let there = {
        let all = umbercast_win::draw::fonts();
        move |(name, ..): &(&str, &str, &str)| *name == USUAL || all.iter().any(|one| one == name)
    };
    FONTS.iter().filter(|font| font.0 == "Barlow" || there(font)).map(|(name, ..)| *name).collect()
}

/// The letters. A theme can be from another computer, which has others: then the usual ones are taken.
fn letters(ctx: &egui::Context, font: &str) {
    let there = fonts();
    let (_, usual, bold) = FONTS.iter().find(|(name, ..)| *name == font && there.contains(name)).unwrap_or(&FONTS[0]);
    let mut fonts = FontDefinitions::empty();
    for name in OTHERS.iter().chain([usual, bold]) {
        if !fonts.font_data.contains_key(*name) && let Some(data) = read(name) {
            fonts.font_data.insert((*name).into(), Arc::new(data));
        }
    }
    // Only this one is always there.
    fonts.font_data.insert("Barlow".into(), Arc::new(FontData::from_static(include_bytes!("../../../assets/fonts/Barlow-Medium.ttf"))));
    // What is measured is in columns that should not move, and the figures of these all have the same width.
    let figures = if ["Candara", "Corbel", "Georgia"].contains(&font) { FONTS[0].1 } else { usual };
    for (family, first) in [(FontFamily::Proportional, *usual), (FontFamily::Monospace, figures), (FontFamily::Name("strong".into()), *bold)] {
        let order = [first, "Barlow"].into_iter().chain(OTHERS.iter().copied());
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

/// Puts a theme on. `motion`: how long things take to get from one place to another, in seconds.
pub fn dress(ctx: &egui::Context, theme: &Theme, motion: f32) {
    TONE.set(theme.tone);
    let worn = Id::unique("letters");
    if ctx.data(|d| d.get_temp::<String>(worn)).as_ref() != Some(&theme.font) {
        letters(ctx, &theme.font);
        ctx.data_mut(|d| d.insert_temp(worn, theme.font.clone()));
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| style(s, motion));
}

fn style(style: &mut egui::Style, motion: f32) {
    let t = tone();
    style.text_styles = [
        (TextStyle::Body, plain(13.0)),
        (TextStyle::Button, plain(13.0)),
        (TextStyle::Small, plain(12.0)),
        (TextStyle::Heading, strong(15.0)),
        (TextStyle::Monospace, numbers(13.0)),
    ]
    .into();
    style.animation_time = motion;
    if motion <= 0.0 {
        style.scroll_animation = egui::style::ScrollAnimation::none();
    } else {
        style.scroll_animation = Default::default();
    }
    let s = &mut style.spacing;
    s.item_spacing = vec2(6.0, 5.0) * t.space;
    s.button_padding = vec2(10.0 * t.space, 3.0);
    s.interact_size = vec2(36.0, 24.0);
    s.menu_margin = Margin::same(6);
    s.slider_rail_height = 4.0;
    s.combo_width = 80.0;
    s.scroll = egui::style::ScrollStyle::thin();
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.5;
    let v = &mut style.visuals;
    v.dark_mode = is_dark(t.window);
    v.weak_text_color = Some(t.dim);
    v.panel_fill = t.window;
    v.window_fill = t.panel;
    v.window_stroke = Stroke::new(1.0, t.hover);
    v.window_corner_radius = panel_corners();
    v.menu_corner_radius = panel_corners();
    let shade = Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(if v.dark_mode { 110 } else { 50 }) };
    (v.window_shadow, v.popup_shadow) = (shade, shade);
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
        widget.corner_radius = corners();
        widget.expansion = 0.0;
    }
}

pub fn is_dark(color: Color32) -> bool {
    contrast(color, Color32::WHITE) > contrast(color, Color32::BLACK)
}

/// From 0 to 1 while something becomes so, and back: quick at first, and slower where it arrives.
pub fn eased(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    ctx.animate_bool_with_easing(id, on, egui::emath::easing::cubic_out)
}

/// Follows `to` smoothly, wherever it was on the way. What was not shown just before is there at once.
pub fn glide(ctx: &egui::Context, id: Id, to: f32) -> f32 {
    let (time, now) = (ctx.global_style().animation_time, ctx.cumulative_frame_nr());
    let was = ctx.data(|d| d.get_temp::<(f32, u64)>(id)).filter(|(_, seen)| now <= seen + 1);
    let mut at = was.map_or(to, |(at, _)| at);
    if time > 0.0 && (at - to).abs() > 0.3 {
        // After that time, 5 % of the way are left.
        at += (to - at) * (1.0 - (-3.0 * ctx.input(|i| i.stable_dt).min(0.05) / time).exp());
        ctx.request_repaint();
    } else {
        at = to;
    }
    ctx.data_mut(|d| d.insert_temp(id, (at, now)));
    at
}

/// From 0 to 1 since this is shown.
pub fn arrived(ctx: &egui::Context, id: Id) -> f32 {
    let (long, now, frame) = (f64::from(ctx.global_style().animation_time), ctx.input(|i| i.time), ctx.cumulative_frame_nr());
    let begun = ctx.data(|d| d.get_temp::<(f64, u64)>(id)).filter(|(_, seen)| frame <= seen + 1).map_or(now, |(begun, _)| begun);
    ctx.data_mut(|d| d.insert_temp(id, (begun, frame)));
    if long <= 0.0 || now >= begun + long {
        return 1.0;
    }
    ctx.request_repaint();
    egui::emath::easing::cubic_out(((now - begun) / long) as f32)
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
    Heart,
    /// Waves in the air.
    Air,
    Record,
    Delay,
    /// Two pictures beside each other.
    Studio,
    Exit,
    Layout,
    Keys,
    Grip,
    Check,
    Copy,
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
        Icon::Air => {
            painter.circle_filled(c, 2.0, color);
            for side in [0.0, 180.0] {
                arc(0.0, 0.0, 4.4, side - 48.0, side + 48.0);
                arc(0.0, 0.0, 7.4, side - 48.0, side + 48.0);
            }
        }
        Icon::Record => {
            painter.circle_stroke(c, 6.2, stroke);
            painter.circle_filled(c, 3.4, color);
        }
        Icon::Delay => {
            painter.circle_stroke(c, 6.2, stroke);
            line(&[(0.0, -3.5), (0.0, 0.3), (2.8, 1.8)]);
        }
        Icon::Studio => {
            frame(-7.5, -4.0, 6.2, 8.0);
            frame(1.3, -4.0, 6.2, 8.0);
        }
        Icon::Exit => {
            line(&[(1.0, -6.0), (-6.0, -6.0), (-6.0, 6.0), (1.0, 6.0)]);
            line(&[(-2.0, 0.0), (7.0, 0.0)]);
            line(&[(4.0, -3.0), (7.0, 0.0), (4.0, 3.0)]);
        }
        Icon::Layout => {
            frame(-7.0, -6.0, 14.0, 12.0);
            line(&[(-2.5, -6.0), (-2.5, 6.0)]);
            line(&[(-2.5, 2.0), (7.0, 2.0)]);
        }
        Icon::Keys => {
            frame(-7.5, -4.5, 15.0, 9.0);
            (-1..=1).for_each(|n| _ = painter.circle_filled(p(n as f32 * 3.6, -1.5), 0.9, color));
            line(&[(-3.0, 1.8), (3.0, 1.8)]);
        }
        Icon::Grip => (0..6).for_each(|n| _ = painter.circle_filled(p((n % 2) as f32 * 4.0 - 2.0, (n / 2) as f32 * 4.0 - 4.0), 1.1, color)),
        Icon::Check => line(&[(-5.0, 0.5), (-1.5, 4.0), (5.0, -4.0)]),
        Icon::Copy => {
            frame(-6.0, -3.0, 8.5, 9.0);
            line(&[(-3.0, -6.0), (6.0, -6.0), (6.0, 3.0)]);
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
        Icon::Heart => {
            let edge = (0..24).map(|n| (n as f32 * 15.0).to_radians()).map(|t| (6.6 * t.sin().powi(3), 2.1 * (2.0 * t).cos() + 0.8 * (3.0 * t).cos() + 0.4 * (4.0 * t).cos() - 5.4 * t.cos()));
            closed(&edge.collect::<Vec<_>>());
        }
        Icon::Save => {
            line(&[(0.0, -6.5), (0.0, 1.5)]);
            line(&[(-3.5, -2.0), (0.0, 1.5), (3.5, -2.0)]);
            line(&[(-6.5, 2.0), (-6.5, 6.0), (6.5, 6.0), (6.5, 2.0)]);
        }
    }
}

/// The mark, as in `assets/logo.svg`, in a square.
pub fn mark(painter: &Painter, rect: Rect) {
    let scale = rect.width() / 256.0;
    let p = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
    // The first goes on below the second, so that nothing shines through between them.
    let left = vec![p(72.0, 45.0), p(72.0, 157.5), p(106.5, 192.0), p(132.0, 192.0)];
    let right = vec![p(184.0, 45.0), p(184.0, 157.5), p(149.5, 192.0), p(128.0, 192.0)];
    painter.add(Shape::line(left, Stroke::new(40.0 * scale, rgb(0xECE6D6))));
    painter.add(Shape::line(right, Stroke::new(40.0 * scale, RUST)));
    painter.circle_filled(p(128.0, 100.0), 22.0 * scale, rgb(0xF6AA44));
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
        let warm = eased(ui.ctx(), response.id, enabled && (response.hovered() || response.has_focus()));
        ui.painter().rect_filled(rect, corners(), tone().hover.gamma_multiply(warm));
        focus_ring(ui, rect, &response);
        let color = if !enabled { color.gamma_multiply(0.4) } else if color == tone().dim { color.lerp_to_gamma(tone().text, warm) } else { color };
        // It gives way a little under the finger.
        icon(ui.painter(), if response.is_pointer_button_down_on() { rect.translate(vec2(0.0, 1.0)) } else { rect }, what, color);
    }
    response.on_hover_text(tip)
}

/// Around what the keyboard is at.
pub fn focus_ring(ui: &Ui, rect: Rect, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(rect, corners(), Stroke::new(1.5, tone().line), StrokeKind::Inside);
    }
}

/// A button as wide as there is room. `fill`: what it is on, if that is not a button's usual colour.
pub fn wide_button(ui: &mut Ui, width: f32, text: &str, fill: Option<Color32>) -> Response {
    pill(ui, vec2(width, 26.0), None, text, text, fill)
}

/// How wide a `pill` with this in it wants to be.
pub fn pill_width(ui: &Ui, icon: bool, text: &str) -> f32 {
    let words = if text.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(text.into(), strong(13.0), Color32::WHITE).size().x };
    let between = if icon && !text.is_empty() { 7.0 } else { 0.0 };
    words + between + if icon { 16.0 } else { 0.0 } + if text.is_empty() { 14.0 } else { 26.0 }
}

/// A button with an icon, words, or both. `name` is what it does, for those who cannot see it.
pub fn pill(ui: &mut Ui, size: Vec2, what: Option<Icon>, text: &str, name: &str, fill: Option<Color32>) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let warm = eased(ui.ctx(), response.id, enabled && response.hovered());
    let lit = eased(ui.ctx(), response.id.with("lit"), fill.is_some());
    // The colour that it had stays until it has faded.
    let color = fill.unwrap_or_else(|| ui.data(|d| d.get_temp(response.id)).unwrap_or(tone().raised));
    ui.data_mut(|d| d.insert_temp(response.id, color));
    let ground = tone().raised.lerp_to_gamma(tone().hover, warm).lerp_to_gamma(color.lerp_to_gamma(ink_on(color), 0.12 * warm), lit);
    let ink = if !enabled { tone().dim } else { tone().text.lerp_to_gamma(ink_on(color), lit) };
    let painter = ui.painter();
    let rect = if enabled && response.is_pointer_button_down_on() { rect.shrink2(vec2(1.0, 0.5)) } else { rect };
    painter.rect_filled(rect, corners(), if enabled { ground } else { tone().raised.gamma_multiply(0.6) });
    focus_ring(ui, rect, &response);
    let beside = if what.is_some() { if text.is_empty() { 16.0 } else { 23.0 } } else { 0.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), if what.is_some() { strong(13.0) } else { plain(13.0) }, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 8.0 - beside).max(0.0));
    let galley = painter.layout_job(job);
    let from = rect.center().x - (galley.size().x + beside) / 2.0;
    if let Some(what) = what {
        icon(painter, Rect::from_center_size(pos2(from + 8.0, rect.center().y), Vec2::splat(16.0)), what, ink);
    }
    painter.galley(pos2(from + beside, rect.center().y - galley.size().y / 2.0), galley, ink);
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
    flip(ui, rect, &mut response, on, name);
    response
}

/// The same with what it is for beside it, as wide as there is room. The words can be clicked too.
pub fn toggle(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let words = ui.painter().layout(text.into(), plain(13.0), tone().text, (ui.available_width() - 50.0).max(40.0));
    let (rect, mut response) = ui.allocate_exact_size(vec2(ui.available_width(), (words.size().y + 10.0).max(28.0)), Sense::click());
    let warm = eased(ui.ctx(), response.id.with("hot"), response.hovered() && ui.is_enabled());
    ui.painter().rect_filled(rect.expand2(vec2(4.0, 0.0)), corners(), tone().raised.gamma_multiply(0.5 * warm));
    flip(ui, Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(32.0, 18.0)), &mut response, on, text);
    ui.painter().galley_with_override_text_color(pos2(rect.left() + 42.0, rect.center().y - words.size().y / 2.0), words, if ui.is_enabled() { tone().text } else { tone().dim });
    response
}

fn flip(ui: &Ui, rect: Rect, response: &mut Response, on: &mut bool, name: &str) {
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let (enabled, state) = (ui.is_enabled(), *on);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, state, name));
    let along = eased(ui.ctx(), response.id, *on);
    let radius = rect.height() / 2.0;
    let seen = if enabled { 1.0 } else { 0.4 };
    ui.painter().rect_filled(rect, CornerRadiusF32::same(radius), tone().sunk.lerp_to_gamma(tone().select, along).gamma_multiply(seen));
    let edge = if response.has_focus() { tone().line } else { tone().dim.gamma_multiply(0.6) };
    ui.painter().rect_stroke(rect, CornerRadiusF32::same(radius), Stroke::new(if response.has_focus() { 1.5 } else { 1.0 }, edge.gamma_multiply(seen)), StrokeKind::Inside);
    let knob = pos2(egui::lerp(rect.left() + radius..=rect.right() - radius, along), rect.center().y);
    ui.painter().circle_filled(knob, radius - 4.0, tone().dim.lerp_to_gamma(ink_on(tone().select), along).gamma_multiply(seen));
}

/// `text`, cut off with an ellipsis where it does not fit.
pub fn short_text(painter: &Painter, at: Pos2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    painter.galley(Align2::LEFT_CENTER.anchor_size(at, galley.size()).min, galley, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_theme_can_be_read() {
        for Theme { name, tone: t, font } in Theme::all() {
            for (what, ink, ground, least) in [
                ("text", t.text, t.panel, 7.0),
                ("text on the window", t.text, t.window, 7.0),
                ("text on a button", t.text, t.raised, 4.5),
                ("text on what is chosen", t.text, t.select, 4.5),
                ("quiet text", t.dim, t.panel, 4.5),
                ("quiet text on the window", t.dim, t.window, 4.0),
                ("a warning", t.warn, t.panel, 4.5),
                ("an outline", t.line, t.panel, 3.0),
                ("what is well", t.good, t.panel, 3.0),
                ("on air", ink_on(t.live), t.live, 4.5),
                ("the button that is meant", ink_on(t.select), t.select, 4.5),
            ] {
                assert!(contrast(ink, ground) >= least, "{name}, {what}: {:.2}", contrast(ink, ground));
            }
            assert!(FONTS.iter().any(|(one, ..)| *one == font), "{name}: {font}");
        }
    }

    #[test]
    fn a_theme_comes_back_from_its_file_and_a_wrong_one_is_mended() {
        let mut mine = Theme { name: "Mine".into(), ..Theme::default() };
        mine.tone.select = rgb(0x123456);
        let text = serde_json::to_string(&mine).unwrap();
        assert!(text.contains(r##""select":"#123456""##), "{text}");
        assert_eq!(serde_json::from_str::<Theme>(&text).unwrap(), mine);
        let odd = serde_json::from_str::<Theme>(r##"{"name": "Odd", "tone": {"text": "#ffffff", "round": 900, "letters": -4}}"##).unwrap().mended();
        assert_eq!((odd.tone.text, odd.tone.round, odd.tone.letters, odd.tone.panel), (Color32::WHITE, 20.0, 11.0, GRAPHITE.panel));
        assert!(serde_json::from_str::<Theme>(r##"{"tone": {"text": "#ggffff"}}"##).is_err());
    }

    #[test]
    fn what_glides_arrives_and_without_motion_it_is_there_at_once() {
        let ctx = egui::Context::default();
        let mut at = Vec::new();
        for (n, motion) in [0.2, 0.0].into_iter().enumerate() {
            at.clear();
            ctx.all_styles_mut(|s| s.animation_time = motion);
            for frame in 0..60 {
                let input = egui::RawInput { time: Some((n * 60 + frame) as f64 / 60.0), ..Default::default() };
                ctx.run_ui(input, |ui| at.push(glide(ui.ctx(), Id::unique(n), if frame == 0 { 0.0 } else { 100.0 }))).textures_delta.clear();
            }
            assert_eq!((at[0], at[59]), (0.0, 100.0));
            assert_eq!(at[1] < 60.0, motion > 0.0, "{at:?}");
            assert!(at.is_sorted(), "{at:?}");
        }
    }
}
