//! How RTMP carries H.264 and AAC: the bodies of FLV tags.

use crate::amf::{self, Value};
use crate::{AudioFormat, RATE, VideoFormat};

pub fn video_header(format: &VideoFormat) -> Vec<u8> {
    let mut out = vec![0x17, 0, 0, 0, 0];
    out.extend(format.avcc());
    out
}

pub fn video(data: &[u8], key: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 5);
    out.extend([if key { 0x17 } else { 0x27 }, 1, 0, 0, 0]);
    out.extend(data);
    out
}

pub fn audio_header(format: &AudioFormat) -> Vec<u8> {
    let mut out = vec![0xAF, 0];
    out.extend(&format.config);
    out
}

pub fn audio(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 2);
    out.extend([0xAF, 1]);
    out.extend(data);
    out
}

/// What the platform is told about the stream before it.
pub fn describe(video: &VideoFormat, audio: &AudioFormat) -> Vec<u8> {
    let number = |name: &str, value: f64| (name.to_owned(), Value::Number(value));
    amf::write_all(&[
        Value::text("@setDataFrame"),
        Value::text("onMetaData"),
        Value::Object(vec![
            number("width", video.width.into()),
            number("height", video.height.into()),
            number("framerate", video.fps.into()),
            number("videocodecid", 7.0),
            number("videodatarate", f64::from(video.bitrate) / 1000.0),
            number("audiocodecid", 10.0),
            number("audiodatarate", f64::from(audio.bitrate) / 1000.0),
            number("audiosamplerate", RATE.into()),
            number("audiosamplesize", 16.0),
            number("audiochannels", 2.0),
            ("stereo".to_owned(), Value::Bool(true)),
            ("encoder".to_owned(), Value::text(concat!("RustyObs ", env!("CARGO_PKG_VERSION")))),
        ]),
    ])
}
