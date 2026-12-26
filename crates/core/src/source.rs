//! What each kind of source needs to know.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::project::Size;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Letters {
    #[default]
    AsTyped,
    Upper,
    Lower,
}

/// A colour, and how much of it is seen, from 0 to 1.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Paint {
    pub rgb: [u8; 3],
    pub seen: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Outline {
    /// In pixels.
    pub wide: f32,
    pub paint: Paint,
}

/// The second colour of the letters, and which way it goes: 0 to the right, 90 down.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Gradient {
    pub paint: Paint,
    pub degrees: f32,
}

/// A box for a text that does not grow with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub size: Size,
    /// Goes on in the next line instead of being cut off.
    pub wrap: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    pub text: String,
    /// What is in this file instead, also when it changes.
    pub file: Option<PathBuf>,
    pub font: String,
    /// In pixels of the canvas.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub rgb: [u8; 3],
    /// How much of the letters is seen, from 0 to 1.
    pub seen: f32,
    pub gradient: Option<Gradient>,
    pub outline: Option<Outline>,
    pub back: Option<Paint>,
    pub letters: Letters,
    pub across: Align,
    pub down: Align,
    pub frame: Option<Frame>,
    /// How large its picture was when its layers got their places: what is in a file can be longer since.
    pub sized: Option<Size>,
}

impl Default for Text {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            file: None,
            font: if cfg!(windows) { "Segoe UI" } else { "sans-serif" }.into(),
            size: 96.0,
            bold: false,
            italic: false,
            rgb: [255; 3],
            seen: 1.0,
            gradient: None,
            outline: None,
            back: None,
            letters: Letters::AsTyped,
            across: Align::Start,
            down: Align::Start,
            frame: None,
            sized: None,
        }
    }
}

impl Text {
    /// The longest text that is shown, also from a file.
    pub const LONGEST: usize = 20_000;

    /// The letters as they are drawn.
    pub fn spelled(&self) -> String {
        match self.letters {
            Letters::AsTyped => self.text.clone(),
            Letters::Upper => self.text.to_uppercase(),
            Letters::Lower => self.text.to_lowercase(),
        }
    }
}

/// Videos and sounds.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Media {
    /// Played one after another.
    pub files: Vec<PathBuf>,
    pub looped: bool,
    /// From the beginning each time it is seen again. If not, it goes on while nobody sees it.
    pub restart: bool,
    /// At the end, nothing is shown instead of the last picture.
    pub vanish: bool,
    /// How fast, in percent. The sound gets as much higher.
    pub speed: u32,
}

impl Media {
    pub const SPEEDS: std::ops::RangeInclusive<u32> = 25..=200;
}

impl Default for Media {
    fn default() -> Self {
        Self { files: Vec::new(), looped: false, restart: true, vanish: true, speed: 100 }
    }
}

/// Pictures one after another.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Slides {
    /// Pictures, and folders for all the pictures in them.
    pub files: Vec<PathBuf>,
    /// How long each is shown, and how long the way to the next one is, in milliseconds.
    pub every: u32,
    pub fade: u32,
    pub looped: bool,
    pub shuffled: bool,
    /// From the first one each time it is seen again.
    pub restart: bool,
}

impl Default for Slides {
    fn default() -> Self {
        Self { files: Vec::new(), every: 8000, fade: 700, looped: true, shuffled: false, restart: false }
    }
}

/// How large the pictures of a camera are, and how many of them it gives a second.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Mode {
    pub size: Size,
    pub fps: u32,
}

impl Mode {
    /// Which of `all` that a camera has is taken. If it does not have the size that is wanted, as when it is another camera
    /// now, it is the best: smooth first, then large, up to 1080p. Of equal ones it is the first.
    pub fn choose(all: &[Self], wanted: Option<Self>) -> Option<usize> {
        let same = wanted.and_then(|wanted| (0..all.len()).filter(|n| all[*n].size == wanted.size).min_by_key(|n| all[*n].fps.abs_diff(wanted.fps)));
        let good = |Self { size: (wide, high), fps }: Self| (fps >= 24, u64::from(wide.min(1920)) * u64::from(high.min(1080)), high <= 1080, fps.min(60));
        same.or_else(|| (0..all.len()).rev().max_by_key(|n| good(all[*n])))
    }
}

/// A web page.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Page {
    /// Its address, encrypted by Windows: whoever has that of an alert can use it.
    pub sealed: String,
    /// A page of one's own instead.
    pub file: Option<PathBuf>,
    pub size: Size,
    pub fps: u32,
    pub css: String,
    pub mute: bool,
    /// Closed while nobody sees it.
    pub close: bool,
    /// Loaded again each time viewers see it.
    pub refresh: bool,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            sealed: String::new(),
            file: None,
            size: (800, 600),
            fps: 30,
            css: "body { background-color: rgba(0, 0, 0, 0); margin: 0px auto; overflow: hidden; }".into(),
            mute: false,
            close: false,
            refresh: false,
        }
    }
}

fn part(value: &mut f32) {
    *value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 };
}

impl Text {
    pub(crate) fn mend(&mut self) {
        self.size = if self.size.is_finite() { self.size.clamp(4.0, 2000.0) } else { 96.0 };
        part(&mut self.seen);
        self.back.iter_mut().for_each(|b| part(&mut b.seen));
        if let Some(outline) = &mut self.outline {
            outline.wide = if outline.wide.is_finite() { outline.wide.clamp(1.0, 100.0) } else { 2.0 };
            part(&mut outline.paint.seen);
        }
        if let Some(gradient) = &mut self.gradient {
            gradient.degrees = if gradient.degrees.is_finite() { gradient.degrees.rem_euclid(360.0) } else { 90.0 };
            part(&mut gradient.paint.seen);
        }
        self.frame.iter_mut().for_each(|f| f.size = (f.size.0.clamp(8, 8000), f.size.1.clamp(8, 8000)));
    }
}

impl Media {
    pub(crate) fn mend(&mut self) {
        self.speed = self.speed.clamp(*Self::SPEEDS.start(), *Self::SPEEDS.end());
    }
}

impl Slides {
    pub(crate) fn mend(&mut self) {
        self.every = self.every.clamp(50, 3_600_000);
        self.fade = self.fade.min(self.every);
    }
}

impl Page {
    pub const LARGEST: u32 = 4096;

    pub(crate) fn mend(&mut self) {
        self.size = (self.size.0.clamp(16, Self::LARGEST), self.size.1.clamp(16, Self::LARGEST));
        self.fps = self.fps.clamp(1, 60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_gives_what_is_wanted_or_the_best_it_has() {
        let all = [((640, 480), 30), ((3840, 2160), 30), ((1920, 1080), 5), ((1920, 1080), 30), ((1920, 1080), 60), ((1920, 1080), 60), ((1280, 720), 60)].map(|(size, fps)| Mode { size, fps });
        let take = |wanted: Option<(Size, u32)>| Mode::choose(&all, wanted.map(|(size, fps)| Mode { size, fps }));
        assert_eq!(take(None), Some(4), "smooth and no larger than 1080p, and the first of two that are the same");
        assert_eq!(take(Some(((3840, 2160), 30))), Some(1));
        assert_eq!(take(Some(((1920, 1080), 25))), Some(3), "the closest rate");
        assert_eq!(take(Some(((1600, 1200), 30))), Some(4), "it does not have that size");
        assert_eq!(Mode::choose(&all[2..3], None), Some(0), "better slow than nothing");
        assert_eq!(Mode::choose(&[], None), None);
    }
}
