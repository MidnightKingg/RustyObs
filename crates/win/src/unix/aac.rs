//! AAC, by the encoder of FFmpeg.

use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::thread;

use umbercast_core::mix::Frame;
use umbercast_core::{AudioFormat, Packet, RATE};

use crate::ffmpeg::{self, Run};
use crate::{Result, wrong};

/// How many samples a packet holds.
pub const PACKET: i64 = 1024;

/// How many blocks may wait for FFmpeg before it is given up: three seconds of those that the mixer makes.
const WAITING: usize = 300;

pub struct Aac {
    /// Dropped, it is stopped.
    _run: Run,
    todo: SyncSender<Vec<Frame>>,
    format: AudioFormat,
    made: Receiver<Packet>,
}

impl Aac {
    /// `bitrate`: 96, 128, 160 or 192 thousand; the nearest is taken.
    pub fn new(bitrate: u32) -> Result<Self> {
        let bitrate = [96_000, 128_000, 160_000, 192_000u32].into_iter().min_by_key(|b| b.abs_diff(bitrate)).unwrap_or(160_000);
        let ffmpeg = ffmpeg::get().ok_or_else(ffmpeg::missing)?;
        // Without a look at what comes: that would wait for seconds of it.
        let args = format!("-probesize 32 -analyzeduration 0 -f f32le -ar {RATE} -ac 2 -blocksize 3840 -i pipe:0 -c:a aac -profile:a aac_low -b:a {bitrate} -flush_packets 1 -f adts pipe:1");
        let mut run = ffmpeg.run(&args.split(' ').map(str::to_owned).collect::<Vec<_>>(), true)?;
        let mut from = run.output.take().ok_or_else(|| wrong("FFmpeg gives no sound"))?;
        let mut to = run.input.take().ok_or_else(|| wrong("FFmpeg takes no sound"))?;
        let (todo, blocks) = sync_channel::<Vec<Frame>>(WAITING);
        thread::spawn(move || blocks.iter().all(|block| to.write_all(bytemuck::cast_slice(&block)).is_ok()));
        let (tell, made) = channel();
        thread::spawn(move || {
            // The first is what the encoder needs to begin with: the sound itself starts with the second.
            for n in -1.. {
                let Some(data) = packet(&mut from) else { break };
                if n >= 0 && tell.send(Packet { data: data.into(), time: n * PACKET, key: true }).is_err() {
                    break;
                }
            }
        });
        // 48 kHz stereo AAC-LC, which is all that is asked for: always the same two bytes.
        Ok(Self { _run: run, todo, format: AudioFormat { name: String::new(), config: vec![0x11, 0x90], bitrate }, made })
    }

    pub fn format(&self) -> AudioFormat {
        self.format.clone()
    }

    /// Takes `block`, and gives the packets that are done: those of the last moment come with one of the next calls. Their
    /// times count from the first sample ever given.
    pub fn encode(&mut self, block: &[Frame]) -> Result<Vec<Packet>> {
        self.todo.try_send(block.to_vec()).map_err(|_| wrong("FFmpeg takes no more sound"))?;
        Ok(self.made.try_iter().collect())
    }
}

/// The next packet, without the head that says how long it is. Nothing at the end.
fn packet(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut head = [0; 7];
    from.read_exact(&mut head).ok()?;
    let long = usize::from(head[3] & 3) << 11 | usize::from(head[4]) << 3 | usize::from(head[5]) >> 5;
    // One without the two bytes of a sum: FFmpeg writes none.
    if head[0] != 0xFF || head[1] & 0xF1 != 0xF1 || long <= head.len() {
        return None;
    }
    let mut data = vec![0; long - head.len()];
    from.read_exact(&mut data).ok()?;
    Some(data)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_second_of_sound_is_as_large_as_asked() {
        let mut aac = Aac::new(150_000).unwrap();
        assert_eq!(aac.format().bitrate, 160_000);
        let (mut packets, begun) = (Vec::new(), Instant::now());
        for block in 0..100 {
            // Not a pure tone: that needs almost nothing.
            let block: Vec<Frame> = (0..480u32).map(|n| [((block * 480 + n).wrapping_mul(2_654_435_761) as f32 / u32::MAX as f32 - 0.5) * 0.5; 2]).collect();
            packets.extend(aac.encode(&block).unwrap());
        }
        // FFmpeg keeps the last ones until more comes: how many depends on its version.
        while packets.len() < 42 && begun.elapsed() < Duration::from_secs(10) {
            packets.extend(aac.encode(&[]).unwrap());
            thread::sleep(Duration::from_millis(5));
        }
        assert!((42..=47).contains(&packets.len()), "{}", packets.len());
        assert!(packets[0].time == 0 && packets.windows(2).all(|p| p[1].time - p[0].time == 1024));
        let bytes: usize = packets.iter().map(|p| p.data.len()).sum();
        assert!((16_000..24_000).contains(&bytes), "{bytes}");
    }

    #[test]
    fn the_head_of_a_packet_says_how_long_it_is() {
        let head = [0xFF, 0xF1, 0x4C, 0x80, 0x01, 0x3F, 0xFC];
        assert_eq!(packet(&mut [&head[..], &[7, 8]].concat().as_slice()), Some(vec![7, 8]));
        assert_eq!(packet(&mut &head[..]), None, "cut off");
        assert_eq!(packet(&mut &[0; 20][..]), None, "something else");
    }
}
