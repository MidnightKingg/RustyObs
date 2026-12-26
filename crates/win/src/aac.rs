//! AAC, by the encoder that Windows has.

use umbercast_core::mix::Frame;
use umbercast_core::{AudioFormat, Packet, RATE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::Result;

use crate::clock::SECOND;
use crate::media;

/// How many samples a packet holds.
pub const PACKET: i64 = 1024;

pub struct Aac {
    transform: IMFTransform,
    format: AudioFormat,
    given: i64,
    made: i64,
}

unsafe impl Send for Aac {}

impl Aac {
    /// `bitrate`: 96, 128, 160 or 192 thousand; the nearest is taken.
    pub fn new(bitrate: u32) -> Result<Self> {
        media::start()?;
        let bitrate = [96_000, 128_000, 160_000, 192_000u32].into_iter().min_by_key(|b| b.abs_diff(bitrate)).unwrap_or(160_000);
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let kind = |what| -> Result<IMFMediaType> {
                let kind = MFCreateMediaType()?;
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                kind.SetGUID(&MF_MT_SUBTYPE, what)?;
                kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
                kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                Ok(kind)
            };
            transform.SetInputType(0, &kind(&MFAudioFormat_PCM)?, 0)?;
            let out = kind(&MFAudioFormat_AAC)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate / 8)?;
            transform.SetOutputType(0, &out, 0)?;
            // 48 kHz stereo AAC-LC, which is all that is asked for: always the same two bytes.
            let config = vec![0x11, 0x90];
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { transform, format: AudioFormat { name: String::new(), config, bitrate }, given: 0, made: 0 })
        }
    }

    pub fn format(&self) -> AudioFormat {
        self.format.clone()
    }

    /// The packets that `block` completes; their times count from the first sample ever given.
    pub fn encode(&mut self, block: &[Frame]) -> Result<Vec<Packet>> {
        let pcm: Vec<u8> = block.iter().flatten().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect();
        let time = |samples: i64| samples * SECOND / i64::from(RATE);
        let sample = media::sample(&pcm, time(self.given), time(block.len() as i64))?;
        self.given += block.len() as i64;
        unsafe { self.transform.ProcessInput(0, &sample, 0)? };
        let mut out = Vec::new();
        while let Some(sample) = media::output(&self.transform)? {
            let data = media::with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| (&*bytes).into())?;
            out.push(Packet { data, time: self.made * PACKET, key: true });
            self.made += 1;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_of_sound_is_as_large_as_asked() {
        let mut aac = Aac::new(150_000).unwrap();
        assert_eq!(aac.format().bitrate, 160_000);
        let mut packets = Vec::new();
        for block in 0..100 {
            // Not a pure tone: that needs almost nothing.
            let block: Vec<Frame> = (0..480u32).map(|n| [((block * 480 + n).wrapping_mul(2_654_435_761) as f32 / u32::MAX as f32 - 0.5) * 0.5; 2]).collect();
            packets.extend(aac.encode(&block).unwrap());
        }
        assert!((44..=47).contains(&packets.len()), "{}", packets.len());
        assert!(packets.windows(2).all(|p| p[1].time - p[0].time == 1024));
        let bytes: usize = packets.iter().map(|p| p.data.len()).sum();
        assert!((16_000..24_000).contains(&bytes), "{bytes}");
    }
}
