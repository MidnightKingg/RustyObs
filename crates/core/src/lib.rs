//! The parts of RustyObs that need no Windows.

pub mod amf;
pub mod flv;
pub mod geometry;
pub mod mix;
pub mod mp4;
pub mod project;
pub mod rtmp;

/// Sound is this many samples a second everywhere.
pub const RATE: u32 = 48_000;

/// Something an encoder made. Times are in units of the track: 90 000 a second for pictures, `RATE` for
/// sound.
#[derive(Clone, Debug)]
pub struct Packet {
    /// Pictures: NAL units, each after its length in four bytes. Sound: a raw AAC frame.
    pub data: std::sync::Arc<[u8]>,
    pub time: i64,
    /// Nothing before it is needed to decode it.
    pub key: bool,
}

/// How many units of a picture's time make a second.
pub const PICTURE_CLOCK: u32 = 90_000;

/// What a decoder has to know before the first picture.
#[derive(Clone, PartialEq, Debug)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The H.264 parameter sets, without start codes.
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// Bits a second it was asked for.
    pub bitrate: u32,
}

impl VideoFormat {
    /// The `AVCDecoderConfigurationRecord` that MP4 and FLV both carry.
    pub fn avcc(&self) -> Vec<u8> {
        let mut out = vec![1, self.sps[1], self.sps[2], self.sps[3], 0xFF, 0xE1];
        out.extend((self.sps.len() as u16).to_be_bytes());
        out.extend(&self.sps);
        out.push(1);
        out.extend((self.pps.len() as u16).to_be_bytes());
        out.extend(&self.pps);
        // High profile says more: 4:2:0, 8 bits, no further sets.
        if matches!(self.sps[1], 100 | 110 | 122 | 144) {
            out.extend([0xFC | 1, 0xF8, 0xF8, 0]);
        }
        out
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct AudioFormat {
    /// The `AudioSpecificConfig`.
    pub config: Vec<u8>,
    pub bitrate: u32,
}

/// Splits H.264 with start codes into its NAL units.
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
}
