//! The parts of RustyObs that need no Windows.

pub mod amf;
pub mod flv;
pub mod geometry;
pub mod mix;
pub mod mp4;
pub mod project;
pub mod rtmp;
pub mod video;

pub use video::{Codec, Effort, VideoFormat};

/// Sound is this many samples a second everywhere.
pub const RATE: u32 = 48_000;

/// Something an encoder made. Times are in units of the track: 90 000 a second for pictures, `RATE` for
/// sound.
#[derive(Clone, Debug)]
pub struct Packet {
    /// Pictures: NAL units, each after its length in four bytes, or the units of AV1. Sound: a raw AAC frame.
    pub data: std::sync::Arc<[u8]>,
    pub time: i64,
    /// Nothing before it is needed to decode it.
    pub key: bool,
}

/// How many units of a picture's time make a second.
pub const PICTURE_CLOCK: u32 = 90_000;

#[derive(Clone, PartialEq, Debug)]
pub struct AudioFormat {
    /// The `AudioSpecificConfig`.
    pub config: Vec<u8>,
    pub bitrate: u32,
}
