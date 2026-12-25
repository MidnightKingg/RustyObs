//! What encoders make of pictures: H.264, HEVC and AV1, taken apart into what files and streams carry.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    #[default]
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub const ALL: [Self; 3] = [Self::H264, Self::Hevc, Self::Av1];

    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "H.265 (HEVC)",
            Self::Av1 => "AV1",
        }
    }

    /// Its name in files and streams.
    pub fn mark(self) -> &'static [u8; 4] {
        match self {
            Self::H264 => b"avc1",
            Self::Hevc => b"hvc1",
            Self::Av1 => b"av01",
        }
    }
}

/// How hard an encoder tries: a better picture for the same bits takes it longer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    /// As the encoder does it by itself.
    #[default]
    Normal,
    High,
}

/// What a decoder has to know before the first picture.
#[derive(Clone, PartialEq, Debug)]
pub struct VideoFormat {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The record that files and streams both have for the decoder: `avcC`, `hvcC` or `av1C`.
    pub config: Vec<u8>,
    /// Bits a second it was asked for.
    pub bitrate: u32,
}

/// One encoded picture, as files and streams carry it.
#[derive(Default, Debug)]
pub struct Unpacked {
    pub data: Vec<u8>,
    /// Nothing before it is needed to decode it.
    pub key: bool,
    /// The record for the decoder, if the picture came with what it is made of.
    pub config: Option<Vec<u8>>,
}

pub fn unpack(codec: Codec, bytes: &[u8]) -> Unpacked {
    match codec {
        Codec::H264 | Codec::Hevc => units(codec == Codec::Hevc, bytes),
        Codec::Av1 => obus(bytes),
    }
}

fn units(hevc: bool, bytes: &[u8]) -> Unpacked {
    let mut out = Unpacked { data: Vec::with_capacity(bytes.len() + 16), ..Default::default() };
    // The parameter sets, in the order of their kinds.
    let mut sets = [None; 3];
    for unit in nal_units(bytes) {
        let Some(first) = unit.first() else { continue };
        let kind = if hevc { first >> 1 & 63 } else { first & 31 };
        match (hevc, kind) {
            (false, 7 | 8) => sets[usize::from(kind) - 7] = Some(unit),
            (true, 32..=34) => sets[usize::from(kind) - 32] = Some(unit),
            // Where a picture begins: files and streams say so themselves.
            (false, 9) | (true, 35) => {}
            _ => {
                out.key |= if hevc { (16..=21).contains(&kind) } else { kind == 5 };
                out.data.extend((unit.len() as u32).to_be_bytes());
                out.data.extend(unit);
            }
        }
    }
    out.config = match sets {
        [Some(sps), Some(pps), _] if !hevc && sps.len() > 3 => Some(avcc(sps, pps)),
        [Some(vps), Some(sps), Some(pps)] => hvcc([vps, sps, pps]),
        _ => None,
    };
    out
}

fn sized(out: &mut Vec<u8>, unit: &[u8]) {
    out.extend((unit.len() as u16).to_be_bytes());
    out.extend(unit);
}

/// The `AVCDecoderConfigurationRecord`.
fn avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut out = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    sized(&mut out, sps);
    out.push(1);
    sized(&mut out, pps);
    // High profile says more: 4:2:0, 8 bits, no further sets.
    if matches!(sps[1], 100 | 110 | 122 | 144) {
        out.extend([0xFC | 1, 0xF8, 0xF8, 0]);
    }
    out
}

/// The `HEVCDecoderConfigurationRecord`, for 4:2:0 with 8 bits.
fn hvcc(sets: [&[u8]; 3]) -> Option<Vec<u8>> {
    // Its profile and level are at the start of the second set, where a 3 follows each two zeros.
    let (mut plain, mut zeros) = (Vec::new(), 0);
    for byte in sets[1].iter().take(24) {
        if *byte == 3 && zeros == 2 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        plain.push(*byte);
    }
    let (nested, level) = (plain.get(2)? & 1, plain.get(3..15)?);
    let layers = (plain[2] >> 1 & 7) + 1;
    let mut out = vec![1];
    out.extend(level);
    // No parts of a picture to be decoded beside each other, 4:2:0, 8 bits, an uneven rate, and four
    // bytes for the length of each unit.
    out.extend([0xF0, 0, 0xFC, 0xFC | 1, 0xF8, 0xF8, 0, 0, layers << 3 | nested << 2 | 3, 3]);
    for (kind, unit) in (32..).zip(sets) {
        out.extend([0x80 | kind, 0, 1]);
        sized(&mut out, unit);
    }
    Some(out)
}

/// Splits AV1 into its units: the kind of each, all of it, and where in it what it says begins.
fn av1_units(mut data: &[u8]) -> Vec<(u8, &[u8], usize)> {
    let mut out = Vec::new();
    while let Some(first) = data.first() {
        let mut at = if first & 4 > 0 { 2 } else { 1 };
        let mut long = data.len().saturating_sub(at);
        if first & 2 > 0 {
            long = 0;
            for n in 0..8 {
                let Some(byte) = data.get(at) else { return out };
                at += 1;
                long |= usize::from(byte & 127) << (7 * n);
                if byte & 128 == 0 {
                    break;
                }
            }
        }
        let Some(unit) = at.checked_add(long).and_then(|end| data.get(..end)) else { return out };
        out.push((first >> 3 & 15, unit, at));
        data = &data[unit.len()..];
    }
    out
}

fn obus(bytes: &[u8]) -> Unpacked {
    let mut out = Unpacked { data: Vec::with_capacity(bytes.len()), ..Default::default() };
    let mut seen = false;
    for (kind, unit, at) in av1_units(bytes) {
        match kind {
            // Where a picture begins, and what only fills.
            2 | 15 => continue,
            1 => out.config = av1c(unit, &unit[at..]),
            // The first one: it does not show an earlier picture again, and is of the kind 0.
            3 | 6 if !std::mem::replace(&mut seen, true) => out.key = unit.get(at).is_some_and(|b| b & 0xE0 == 0),
            _ => {}
        }
        out.data.extend(unit);
    }
    out
}

/// Reads bits, the highest first. Past the end there are zeros.
struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn take(&mut self, count: usize) -> u32 {
        (0..count).fold(0, |value, _| {
            let bit = self.0.get(self.1 / 8).map_or(0, |b| b >> (7 - self.1 % 8) & 1);
            self.1 += 1;
            value << 1 | u32::from(bit)
        })
    }
}

/// The `AV1CodecConfigurationRecord` for a sequence header, for 4:2:0 with 8 bits.
fn av1c(unit: &[u8], header: &[u8]) -> Option<Vec<u8>> {
    let mut bits = Bits(header, 0);
    let profile = bits.take(3);
    let (_still, reduced) = (bits.take(1), bits.take(1));
    let mut tier = 0;
    let level;
    if reduced == 1 {
        level = bits.take(5);
    } else {
        if bits.take(1) == 1 {
            // How long a picture is shown.
            bits.take(64);
            if bits.take(1) == 1 {
                let zeros = (0..32).take_while(|_| bits.take(1) == 0).count();
                bits.take(zeros);
            }
            if bits.take(1) == 1 {
                // How long the numbers of the decoder's clock are.
                bits.take(5 + 32 + 5 + 5);
            }
        }
        // The first way to decode it is the one that counts.
        let (_delays, _count, _which) = (bits.take(1), bits.take(5), bits.take(12));
        level = bits.take(5);
        if level > 7 {
            tier = bits.take(1);
        }
    }
    if header.is_empty() {
        return None;
    }
    let mut out = vec![0x81, (profile << 5 | level) as u8, (tier << 7) as u8 | 0b1100, 0];
    out.extend(unit);
    Some(out)
}

/// Splits H.264 or HEVC with start codes into its NAL units.
pub fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends: Vec<usize> = starts.iter().skip(1).map(|s| s - 3).chain([data.len()]).collect();
    starts.into_iter().zip(ends).map(move |(from, to)| {
        // The zeros before the next start code are not part of it.
        let end = data[from..to].iter().rposition(|b| *b != 0).map_or(from, |last| from + last + 1);
        &data[from..end]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nal_units_are_found_after_short_and_long_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 0, 4];
        let units: Vec<&[u8]> = nal_units(&data).collect();
        assert_eq!(units, [&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 0, 4]]);
        assert_eq!(nal_units(&[1, 2, 3]).count(), 0);
    }

    #[test]
    fn h264_keeps_the_picture_and_puts_its_sets_aside() {
        let bytes = [0, 0, 1, 9, 16, 0, 0, 1, 0x67, 100, 0, 30, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 7, 7];
        let out = unpack(Codec::H264, &bytes);
        assert_eq!((out.data.as_slice(), out.key), (&[0, 0, 0, 3, 0x65, 7, 7][..], true));
        assert_eq!(out.config.unwrap(), [1, 100, 0, 30, 0xFF, 0xE1, 0, 5, 0x67, 100, 0, 30, 1, 1, 0, 2, 0x68, 2, 0xFD, 0xF8, 0xF8, 0]);
        let next = unpack(Codec::H264, &[0, 0, 1, 0x41, 5]);
        assert!(!next.key && next.config.is_none());
    }

    #[test]
    fn hevc_says_its_profile_and_level() {
        // The start of what x265 makes for the main profile, level 3.
        let sps = [0x42, 1, 1, 1, 0x60, 0, 0, 3, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x5A, 0xA0, 5];
        let bytes = [&[0, 0, 1, 0x40, 1, 12][..], &[0, 0, 1], &sps, &[0, 0, 1, 0x44, 1, 0xC1], &[0, 0, 1, 0x26, 1, 0xAF]].concat();
        let out = unpack(Codec::Hevc, &bytes);
        assert_eq!((out.data.as_slice(), out.key), (&[0, 0, 0, 3, 0x26, 1, 0xAF][..], true));
        let config = out.config.unwrap();
        assert_eq!(config[..13], [1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 0x5A], "main, level 3 is 90");
        assert_eq!(config[13..23], [0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0, 0x0F, 3]);
        assert_eq!(config[23..31], [0xA0, 0, 1, 0, 3, 0x40, 1, 12]);
    }

    #[test]
    fn av1_leaves_out_where_a_picture_begins() {
        // A mark, a sequence header of the main profile with level 8 (4.0) and the high tier, and a key picture.
        let header = [0, 0, 0, 0b0100_0100];
        let bytes = [&[0x12, 0, 0x0A, 4][..], &header, &[0x32, 2, 0x10, 9]].concat();
        let out = unpack(Codec::Av1, &bytes);
        assert_eq!((out.data.as_slice(), out.key), (&bytes[2..], true));
        assert_eq!(out.config.unwrap(), [&[0x81, 8, 0b1000_1100, 0, 0x0A, 4][..], &header].concat());
        assert!(!unpack(Codec::Av1, &[0x32, 2, 0x30, 9]).key);
        // Cut off, or not true: nothing to fall over.
        assert!(unpack(Codec::Av1, &[0x32, 200]).data.is_empty());
        assert!(unpack(Codec::Av1, &[0x36]).data.is_empty());
    }
}
