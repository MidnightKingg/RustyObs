//! How RTMP carries pictures and AAC: the bodies of FLV tags. HEVC and AV1 as "enhanced RTMP" has them.

use crate::amf::{self, Value};
use crate::{AudioFormat, Codec, RATE, VideoFormat};

pub fn video_header(format: &VideoFormat) -> Vec<u8> {
    let mut out = match format.codec {
        Codec::H264 => vec![0x17, 0, 0, 0, 0],
        // A key picture, and what comes is for the decoder.
        codec => [&[0x90], &codec.mark()[..]].concat(),
    };
    out.extend(&format.config);
    out
}

pub fn video(codec: Codec, data: &[u8], key: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 5);
    let kind = if key { 0x10 } else { 0x20 };
    match codec {
        Codec::H264 => out.extend([kind | 7, 1, 0, 0, 0]),
        // 3: shown when it is decoded, so there is no time between the two to be told. AV1 has none anyway.
        _ => {
            out.push(0x80 | kind | if codec == Codec::Hevc { 3 } else { 1 });
            out.extend(codec.mark());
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
            number("videocodecid", if video.codec == Codec::H264 { 7.0 } else { u32::from_be_bytes(*video.codec.mark()).into() }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_codecs_say_their_name() {
        let format = VideoFormat { codec: Codec::Av1, width: 2, height: 2, fps: 30, config: vec![0x81], bitrate: 0 };
        assert_eq!(video_header(&format), [0x90, b'a', b'v', b'0', b'1', 0x81]);
        assert_eq!(video(Codec::Av1, &[7], false), [0xA1, b'a', b'v', b'0', b'1', 7]);
        assert_eq!(video(Codec::Hevc, &[7], true), [0x93, b'h', b'v', b'c', b'1', 7]);
        assert_eq!(video(Codec::H264, &[7], true), [0x17, 1, 0, 0, 0, 7]);
    }
}
