//! How RTMP carries pictures and AAC: the bodies of FLV tags. Newer codecs as "enhanced RTMP" has them.

use crate::amf::{self, Value};
use crate::codec::Carried;
use crate::{AudioFormat, Codec, RATE, VideoFormat};

/// What the decoder has to know. Nothing if it needs nothing.
pub fn video_header(format: &VideoFormat) -> Option<Vec<u8>> {
    let mut out = match format.codec.carried()? {
        Carried::Old(7) => vec![0x17, 0, 0, 0, 0],
        Carried::Old(_) => return None,
        // A key picture, and what comes is for the decoder.
        Carried::New(name) => [&[0x90], &name[..]].concat(),
    };
    out.extend(&format.config);
    Some(out)
}

pub fn video(codec: Codec, data: &[u8], key: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 5);
    let kind = if key { 0x10 } else { 0x20 };
    match codec.carried() {
        Some(Carried::Old(7)) | None => out.extend([kind | 7, 1, 0, 0, 0]),
        Some(Carried::Old(id)) => out.push(kind | id),
        // 3: shown when it is decoded, so there is no time between the two to be told. H.266 has one, at the
        // start of its data, and the others never do.
        Some(Carried::New(name)) => {
            out.push(0x80 | kind | if codec == Codec::Hevc { 3 } else { 1 });
            out.extend(name);
        }
    }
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
            number("videocodecid", match video.codec.carried() {
                Some(Carried::New(name)) => u32::from_be_bytes(*name).into(),
                Some(Carried::Old(id)) => id.into(),
                None => 0.0,
            }),
            number("videodatarate", f64::from(video.bitrate) / 1000.0),
            number("audiocodecid", 10.0),
            number("audiodatarate", f64::from(audio.bitrate) / 1000.0),
            number("audiosamplerate", RATE.into()),
            number("audiosamplesize", 16.0),
            number("audiochannels", 2.0),
            ("stereo".to_owned(), Value::Bool(true)),
            ("encoder".to_owned(), Value::text(concat!("Umbercast ", env!("CARGO_PKG_VERSION")))),
        ]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_codecs_say_their_name() {
        let format = VideoFormat { codec: Codec::Av1, width: 2, height: 2, fps: 30, config: vec![0x81], bitrate: 0 };
        assert_eq!(video_header(&format).unwrap(), [0x90, b'a', b'v', b'0', b'1', 0x81]);
        assert_eq!(video_header(&VideoFormat { codec: Codec::Sorenson, ..format }), None);
        assert_eq!(video(Codec::Sorenson, &[7], true), [0x12, 7]);
        assert_eq!(video(Codec::Vvc, &[0, 0, 33, 7], true), [0x91, b'v', b'v', b'c', b'1', 0, 0, 33, 7]);
        assert_eq!(video(Codec::Av1, &[7], false), [0xA1, b'a', b'v', b'0', b'1', 7]);
        assert_eq!(video(Codec::Hevc, &[7], true), [0x93, b'h', b'v', b'c', b'1', 7]);
        assert_eq!(video(Codec::H264, &[7], true), [0x17, 1, 0, 0, 0, 7]);
    }
}
