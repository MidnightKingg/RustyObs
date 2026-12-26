//! The parts of Umbercast that need no Windows.

pub mod amf;
pub mod back;
pub mod codec;
pub mod cube;
pub mod effects;
pub mod filter;
pub mod flv;
pub mod geometry;
pub mod group;
pub mod import;
pub mod keys;
pub mod lua;
pub mod mix;
pub mod mkv;
pub mod mp4;
pub mod naming;
pub mod obs;
pub mod pack;
pub mod project;
pub mod rtmp;
pub mod source;
pub mod transition;
pub mod video;
pub mod webm;
pub mod ws;

pub use codec::{Codec, Container, Effort, Quality};
pub use video::VideoFormat;

/// Sound is this many samples a second everywhere.
pub const RATE: u32 = 48_000;

/// A recording can have this many tracks of sound beside each other.
pub const TRACKS: usize = 6;

/// Something an encoder made. Times are in units of the track: 90 000 a second for pictures, `RATE` for
/// sound.
#[derive(Clone, Debug)]
pub struct Packet {
    /// Pictures: NAL units, each after its length in four bytes, the units of AV1, or what else the codec has.
    /// H.266 has the time before it by which it is shown later, in three bytes, as FLV does. Sound: a raw AAC
    /// frame.
    pub data: std::sync::Arc<[u8]>,
    pub time: i64,
    /// Nothing before it is needed to decode it.
    pub key: bool,
}

/// How many units of a picture's time make a second.
pub const PICTURE_CLOCK: u32 = 90_000;

#[derive(Clone, PartialEq, Debug)]
pub struct AudioFormat {
    /// What players call the track; empty for nothing.
    pub name: String,
    /// The `AudioSpecificConfig`.
    pub config: Vec<u8>,
    pub bitrate: u32,
}
