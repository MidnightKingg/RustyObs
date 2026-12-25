//! What is done to a picture or a sound before it is used.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::project::Id;

/// What a picture in a file does to the picture below it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mask {
    /// Where the file's picture is see-through, so is the other.
    #[default]
    Alpha,
    /// Where it is dark, the other is see-through.
    Light,
    Multiply,
    Add,
    Subtract,
}

impl Mask {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::Alpha, "Alpha Mask (Alpha Channel)"),
        (Self::Light, "Alpha Mask (Color Channel)"),
        (Self::Multiply, "Blend (Multiply)"),
        (Self::Add, "Blend (Addition)"),
        (Self::Subtract, "Blend (Subtraction)"),
    ];
}

/// What a filter does. The numbers mean what they mean in OBS, so that its scenes look the same here.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    /// Pixels that are cut off on each side, or added where the number is below zero.
    Crop { left: f32, top: f32, right: f32, bottom: f32 },
    Color { gamma: f32, contrast: f32, brightness: f32, saturation: f32, hue: f32, opacity: f32, multiply: [u8; 3], add: [u8; 3] },
    ChromaKey { rgb: [u8; 3], similarity: f32, smoothness: f32, spill: f32 },
    ColorKey { rgb: [u8; 3], similarity: f32, smoothness: f32 },
    LumaKey { least: f32, most: f32, soft_least: f32, soft_most: f32 },
    Sharpen { amount: f32 },
    /// Pixels a second.
    Scroll { across: f32, down: f32, repeat: bool },
    Mask { file: PathBuf, how: Mask, rgb: [u8; 3], opacity: f32, stretch: bool },
    Lut { file: PathBuf, amount: f32 },
    Delay { millis: f32 },
    /// `pixels`: each stays a square instead of flowing into the next.
    Scale { width: f32, height: f32, pixels: bool },
    Gain { db: f32 },
    Denoise,
    Gate { open: f32, close: f32, attack: f32, hold: f32, release: f32 },
    Expander { ratio: f32, threshold: f32, attack: f32, release: f32, gain: f32 },
    /// `beside`: another sound that decides instead of this one, as speech does over music.
    Compressor { ratio: f32, threshold: f32, attack: f32, release: f32, gain: f32, beside: Option<Id> },
    Limiter { threshold: f32, release: f32 },
    Equalizer { low: f32, mid: f32, high: f32 },
    Invert,
}

/// A number of a filter that the user can set.
pub struct Dial<'a> {
    pub name: &'static str,
    pub value: &'a mut f32,
    pub least: f32,
    pub most: f32,
    pub unit: &'static str,
}

impl Kind {
    /// One of each for a picture, with what suits most.
    pub fn for_pictures() -> [Self; 11] {
        [
            Self::Lut { file: PathBuf::new(), amount: 1.0 },
            Self::ChromaKey { rgb: [0, 255, 0], similarity: 400.0, smoothness: 80.0, spill: 100.0 },
            Self::Color { gamma: 0.0, contrast: 0.0, brightness: 0.0, saturation: 0.0, hue: 0.0, opacity: 1.0, multiply: [255; 3], add: [0; 3] },
            Self::ColorKey { rgb: [0, 255, 0], similarity: 80.0, smoothness: 50.0 },
            Self::Crop { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 },
            Self::Mask { file: PathBuf::new(), how: Mask::Alpha, rgb: [255; 3], opacity: 1.0, stretch: false },
            Self::LumaKey { least: 0.0, most: 1.0, soft_least: 0.0, soft_most: 0.0 },
            Self::Delay { millis: 100.0 },
            Self::Scale { width: 1920.0, height: 1080.0, pixels: false },
            Self::Scroll { across: 100.0, down: 0.0, repeat: true },
            Self::Sharpen { amount: 0.08 },
        ]
    }

    /// One of each for a sound.
    pub fn for_sounds() -> [Self; 8] {
        [
            Self::Equalizer { low: 0.0, mid: 0.0, high: 0.0 },
            Self::Compressor { ratio: 10.0, threshold: -18.0, attack: 6.0, release: 60.0, gain: 0.0, beside: None },
            Self::Expander { ratio: 2.0, threshold: -40.0, attack: 10.0, release: 50.0, gain: 0.0 },
            Self::Gain { db: 0.0 },
            Self::Invert,
            Self::Limiter { threshold: -6.0, release: 60.0 },
            Self::Gate { open: -26.0, close: -32.0, attack: 25.0, hold: 200.0, release: 150.0 },
            Self::Denoise,
        ]
    }

    pub fn is_sound(&self) -> bool {
        Self::for_sounds().iter().any(|k| k.label() == self.label())
    }

    /// As it is before anything is set.
    pub fn usual(&self) -> Self {
        Self::for_pictures().into_iter().chain(Self::for_sounds()).find(|k| k.label() == self.label()).unwrap_or_else(|| self.clone())
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Crop { .. } => "Crop/Pad",
            Self::Color { .. } => "Color Correction",
            Self::ChromaKey { .. } => "Chroma Key",
            Self::ColorKey { .. } => "Color Key",
            Self::LumaKey { .. } => "Luma Key",
            Self::Sharpen { .. } => "Sharpen",
            Self::Scroll { .. } => "Scroll",
            Self::Mask { .. } => "Image Mask/Blend",
            Self::Lut { .. } => "Apply LUT",
            Self::Delay { .. } => "Render Delay",
            Self::Scale { .. } => "Scaling",
            Self::Gain { .. } => "Gain",
            Self::Denoise => "Noise Suppression",
            Self::Gate { .. } => "Noise Gate",
            Self::Expander { .. } => "Expander",
            Self::Compressor { .. } => "Compressor",
            Self::Limiter { .. } => "Limiter",
            Self::Equalizer { .. } => "3-Band Equalizer",
            Self::Invert => "Invert Polarity",
        }
    }

    /// The file it needs, if it needs one.
    pub fn file(&self) -> Option<&PathBuf> {
        match self {
            Self::Mask { file, .. } | Self::Lut { file, .. } => Some(file),
            _ => None,
        }
    }

    pub fn file_mut(&mut self) -> Option<&mut PathBuf> {
        match self {
            Self::Mask { file, .. } | Self::Lut { file, .. } => Some(file),
            _ => None,
        }
    }

    /// Its numbers, in the order they are shown.
    pub fn dials(&mut self) -> Vec<Dial<'_>> {
        let dial = |name, value, least, most, unit| Dial { name, value, least, most, unit };
        let db = |name, value, least, most| dial(name, value, least, most, " dB");
        let ms = |name, value, least, most| dial(name, value, least, most, " ms");
        match self {
            Self::Crop { left, top, right, bottom } => [("Left", left), ("Top", top), ("Right", right), ("Bottom", bottom)].map(|(name, value)| dial(name, value, -4096.0, 4096.0, " px")).into(),
            Self::Color { gamma, contrast, brightness, saturation, hue, opacity, .. } => vec![
                dial("Gamma", gamma, -3.0, 3.0, ""),
                dial("Contrast", contrast, -4.0, 4.0, ""),
                dial("Brightness", brightness, -1.0, 1.0, ""),
                dial("Saturation", saturation, -1.0, 5.0, ""),
                dial("Hue Shift", hue, -180.0, 180.0, "°"),
                dial("Opacity", opacity, 0.0, 1.0, ""),
            ],
            Self::ChromaKey { similarity, smoothness, spill, .. } => {
                vec![dial("Similarity", similarity, 1.0, 1000.0, ""), dial("Smoothness", smoothness, 1.0, 1000.0, ""), dial("Key Color Spill Reduction", spill, 1.0, 1000.0, "")]
            }
            Self::ColorKey { similarity, smoothness, .. } => vec![dial("Similarity", similarity, 1.0, 1000.0, ""), dial("Smoothness", smoothness, 1.0, 1000.0, "")],
            Self::LumaKey { least, most, soft_least, soft_most } => {
                [("Luma Min", least), ("Luma Min Smooth", soft_least), ("Luma Max", most), ("Luma Max Smooth", soft_most)].map(|(name, value)| dial(name, value, 0.0, 1.0, "")).into()
            }
            Self::Sharpen { amount } => vec![dial("Sharpness", amount, 0.0, 1.0, "")],
            Self::Scroll { across, down, .. } => vec![dial("Horizontal Speed", across, -2000.0, 2000.0, " px/s"), dial("Vertical Speed", down, -2000.0, 2000.0, " px/s")],
            Self::Mask { opacity, .. } => vec![dial("Opacity", opacity, 0.0, 1.0, "")],
            Self::Lut { amount, .. } => vec![dial("Amount", amount, 0.0, 1.0, "")],
            Self::Delay { millis } => vec![ms("Delay", millis, 0.0, 500.0)],
            Self::Scale { width, height, .. } => vec![dial("Width", width, 2.0, 7680.0, " px"), dial("Height", height, 2.0, 4320.0, " px")],
            Self::Gain { db: gain } => vec![db("Gain", gain, -30.0, 30.0)],
            Self::Gate { open, close, attack, hold, release } => vec![
                db("Close Threshold", close, -96.0, 0.0),
                db("Open Threshold", open, -96.0, 0.0),
                ms("Attack Time", attack, 0.0, 10_000.0),
                ms("Hold Time", hold, 0.0, 10_000.0),
                ms("Release Time", release, 0.0, 10_000.0),
            ],
            Self::Expander { ratio, threshold, attack, release, gain } => vec![
                dial("Ratio", ratio, 1.0, 20.0, ":1"),
                db("Threshold", threshold, -60.0, 0.0),
                ms("Attack", attack, 1.0, 100.0),
                ms("Release", release, 1.0, 1000.0),
                db("Output Gain", gain, -32.0, 32.0),
            ],
            Self::Compressor { ratio, threshold, attack, release, gain, .. } => vec![
                dial("Ratio", ratio, 1.0, 32.0, ":1"),
                db("Threshold", threshold, -60.0, 0.0),
                ms("Attack", attack, 1.0, 500.0),
                ms("Release", release, 1.0, 1000.0),
                db("Output Gain", gain, -32.0, 32.0),
            ],
            Self::Limiter { threshold, release } => vec![db("Threshold", threshold, -60.0, 0.0), ms("Release", release, 1.0, 1000.0)],
            Self::Equalizer { low, mid, high } => vec![db("High", high, -20.0, 20.0), db("Mid", mid, -20.0, 20.0), db("Low", low, -20.0, 20.0)],
            Self::Denoise | Self::Invert => Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Filter {
    pub id: Id,
    pub name: String,
    pub on: bool,
    pub kind: Kind,
}

impl Filter {
    /// Makes numbers right that were edited by hand.
    pub fn mend(&mut self) {
        let mut usual = self.kind.usual();
        for (dial, usual) in self.kind.dials().into_iter().zip(usual.dials()) {
            *dial.value = if dial.value.is_finite() { dial.value.clamp(dial.least, dial.most) } else { *usual.value };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_is_offered_once_and_starts_within_its_limits() {
        let mut all: Vec<Kind> = Kind::for_pictures().into_iter().chain(Kind::for_sounds()).collect();
        let names: std::collections::HashSet<&str> = all.iter().map(Kind::label).collect();
        assert_eq!(names.len(), all.len());
        assert_eq!(all.iter().filter(|k| k.is_sound()).count(), 8);
        for kind in &mut all {
            let json = serde_json::to_vec(kind).unwrap();
            assert_eq!(serde_json::from_slice::<Kind>(&json).unwrap(), *kind);
            assert!(kind.dials().iter().all(|d| (d.least..=d.most).contains(d.value)));
        }
    }

    #[test]
    fn numbers_edited_by_hand_are_made_right() {
        let mut filter = Filter { id: 1, name: String::new(), on: true, kind: Kind::Limiter { threshold: 99.0, release: f32::NAN } };
        filter.mend();
        assert_eq!(filter.kind, Kind::Limiter { threshold: 0.0, release: 60.0 });
    }
}
