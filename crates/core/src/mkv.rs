//! Matroska: for files, and for giving pictures and sound to FFmpeg through a pipe.

use std::io::{self, Seek, SeekFrom, Write};

use crate::{AudioFormat, Codec, PICTURE_CLOCK, Packet, RATE, VideoFormat};

/// How much is gathered before it is written, in milliseconds, if no key picture comes before.
const PIECE: i64 = 5000;

pub struct Mkv<W> {
    out: W,
    at: u64,
    /// Written once the other track has got as far: a reader wants them in the order of their times.
    waiting: Vec<(i64, u64, Packet)>,
    reached: Vec<i64>,
    /// What is gathered: when it begins, and the packets as they are written.
    piece: Option<(i64, Vec<u8>)>,
    /// The last one is not whole: the disk is full.
    cut: bool,
    /// Where the pieces are that begin with a key picture.
    index: Vec<(i64, u64)>,
    /// Marks that players can jump to: when, and their names.
    pub chapters: Vec<(i64, String)>,
    /// The time of the last packet that is written, and of the last one in `piece`.
    end: i64,
    latest: i64,
    /// Where the length of all, the way to the index and the length in time are written at the end.
    segment: u64,
    seek: u64,
    duration: u64,
}

/// An element: its name, how long it is, and what `fill` puts in it.
fn put(out: &mut Vec<u8>, id: u32, fill: impl FnOnce(&mut Vec<u8>)) {
    let mut inside = Vec::new();
    fill(&mut inside);
    name(out, id);
    size(out, inside.len() as u64);
    out.extend(inside);
}

fn name(out: &mut Vec<u8>, id: u32) {
    let bytes = id.to_be_bytes();
    out.extend(&bytes[bytes.iter().position(|b| *b != 0).unwrap_or(3)..]);
}

/// Always eight bytes: the first says so.
fn size(out: &mut Vec<u8>, long: u64) {
    out.extend((long | 1 << 56).to_be_bytes());
}

fn number(out: &mut Vec<u8>, id: u32, value: u64) {
    put(out, id, |b| b.extend(value.to_be_bytes()));
}

fn text(out: &mut Vec<u8>, id: u32, value: &str) {
    put(out, id, |b| b.extend(value.as_bytes()));
}

/// The name of a codec, if it can be written as it comes from an encoder.
fn codec_id(codec: Codec) -> Option<&'static str> {
    Some(match codec {
        Codec::H264 => "V_MPEG4/ISO/AVC",
        Codec::Hevc => "V_MPEGH/ISO/HEVC",
        Codec::Av1 => "V_AV1",
        Codec::Vp9 => "V_VP9",
        Codec::Vp8 => "V_VP8",
        Codec::Raw => "V_UNCOMPRESSED",
        _ => return None,
    })
}

/// How much room there is at the start for the way to the index and the chapters.
const HOLE: usize = 128;

impl<W: Write> Mkv<W> {
    pub fn takes(codec: Codec) -> bool {
        codec_id(codec).is_some()
    }

    pub fn new(mut out: W, video: &VideoFormat, audio: &[AudioFormat]) -> io::Result<Self> {
        let id = codec_id(video.codec).ok_or_else(|| io::Error::other(format!("Matroska has no way for {} from here", video.codec.name())))?;
        let mut b = Vec::new();
        put(&mut b, 0x1A45_DFA3, |b| {
            text(b, 0x4282, "matroska");
            number(b, 0x4287, 4);
            number(b, 0x4285, 2);
        });
        name(&mut b, 0x1853_8067);
        let segment = b.len() as u64;
        // As long as it takes: what nobody ended can still be read.
        b.extend([1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        let seek = b.len() as u64;
        nothing(&mut b, HOLE);
        let mut duration = 0;
        put(&mut b, 0x1549_A966, |b| {
            // Times in milliseconds.
            number(b, 0x2A_D7B1, 1_000_000);
            text(b, 0x4D80, "Umbercast");
            text(b, 0x5741, "Umbercast");
            duration = b.len() as u64;
            nothing(b, 18);
        });
        // What `put` wrote before it: the name and the length.
        duration += seek + HOLE as u64 + 12;
        put(&mut b, 0x1654_AE6B, |b| {
            put(b, 0xAE, |b| {
                // What a decoder needs for these is said in another way here, and need not be.
                track(b, 1, 1, id, if matches!(video.codec, Codec::Vp8 | Codec::Vp9) { &[] } else { &video.config });
                number(b, 0x23_E383, 1_000_000_000 / u64::from(video.fps.max(1)));
                put(b, 0xE0, |b| {
                    number(b, 0xB0, video.width.into());
                    number(b, 0xBA, video.height.into());
                    if video.codec == Codec::Raw {
                        text(b, 0x2E_B524, "NV12");
                    }
                    // BT.709, not the full range.
                    put(b, 0x55B0, |b| [(0x55B1, 1), (0x55B9, 1), (0x55BA, 1), (0x55BB, 1)].into_iter().for_each(|(id, value)| number(b, id, value)));
                });
            });
            for (n, sound) in audio.iter().enumerate() {
                put(b, 0xAE, |b| {
                    track(b, n as u64 + 2, 2, "A_AAC", &sound.config);
                    // Players begin with the first.
                    number(b, 0x88, u64::from(n == 0));
                    if !sound.name.is_empty() {
                        text(b, 0x536E, &sound.name);
                    }
                    put(b, 0xE1, |b| {
                        put(b, 0xB5, |b| b.extend(f64::from(RATE).to_be_bytes()));
                        number(b, 0x9F, 2);
                    });
                });
            }
        });
        out.write_all(&b)?;
        Ok(Self { out, at: b.len() as u64, waiting: Vec::new(), reached: vec![i64::MIN; audio.len() + 1], piece: None, cut: false, index: Vec::new(), chapters: Vec::new(), end: 0, latest: 0, segment, seek, duration })
    }

    /// Track 0 has the pictures, those after it the sounds. The packets of each come in the order of their times.
    pub fn push(&mut self, track: usize, packet: Packet) -> io::Result<()> {
        let clock = i64::from(if track == 0 { PICTURE_CLOCK } else { RATE });
        let time = (packet.time * 1000 + clock / 2) / clock;
        self.reached[track] = time;
        self.waiting.push((time, track as u64 + 1, packet));
        self.write(self.reached.iter().copied().min().unwrap_or(time))
    }

    /// Everything up to a time. A track that says nothing does not keep the others in memory for ever.
    fn write(&mut self, until: i64) -> io::Result<()> {
        self.waiting.sort_by_key(|(time, track, _)| (*time, *track));
        let late = self.waiting.last().map_or(until, |(time, ..)| until.max(time - PIECE));
        let count = self.waiting.partition_point(|(time, ..)| *time <= late);
        for (time, track, packet) in self.waiting.drain(..count).collect::<Vec<_>>() {
            if track == 1 && packet.key || self.piece.as_ref().is_some_and(|(from, _)| time - from >= PIECE) {
                self.end_piece()?;
            }
            if self.piece.is_none() && track == 1 && packet.key {
                self.index.push((time, self.at));
            }
            let (from, piece) = self.piece.get_or_insert_with(|| (time, Vec::new()));
            name(piece, 0xA3);
            size(piece, packet.data.len() as u64 + 4);
            piece.push(0x80 | track as u8);
            piece.extend(((time - *from) as i16).to_be_bytes());
            piece.push(if packet.key { 0x80 } else { 0 });
            piece.extend(&*packet.data);
            self.latest = self.latest.max(time);
        }
        Ok(())
    }

    fn end_piece(&mut self) -> io::Result<()> {
        let Some((from, blocks)) = self.piece.take() else { return Ok(()) };
        let mut time = Vec::new();
        number(&mut time, 0xE7, from.max(0) as u64);
        let mut head = Vec::new();
        name(&mut head, 0x1F43_B675);
        size(&mut head, (time.len() + blocks.len()) as u64);
        head.extend(time);
        // Only what is there whole counts: a disk can be full in the middle.
        self.cut = true;
        self.out.write_all(&head)?;
        self.out.write_all(&blocks)?;
        self.out.flush()?;
        self.cut = false;
        self.at += (head.len() + blocks.len()) as u64;
        self.end = self.latest;
        Ok(())
    }

    /// How large it is so far.
    pub fn size(&self) -> u64 {
        self.at
    }

    /// Writes what still waits.
    pub fn finish(mut self) -> io::Result<W> {
        self.write(i64::MAX)?;
        self.end_piece()?;
        Ok(self.out)
    }
}

impl<W: Write + Seek> Mkv<W> {
    /// Ends a file: with what still waits, an index, and its length at the start. On a full disk there may be no room
    /// for the first two, but the start is there already.
    pub fn finish_file(mut self) -> io::Result<W> {
        // Nothing can be played that comes after a hole.
        let written = if self.cut { Ok(()) } else { self.write(i64::MAX).and_then(|()| self.end_piece()) };
        let mut foot = Vec::new();
        let inside = self.segment + 8;
        put(&mut foot, 0x1C53_BB6B, |b| {
            for (time, at) in self.index.iter().filter(|(_, at)| *at < self.at) {
                put(b, 0xBB, |b| {
                    number(b, 0xB3, *time as u64);
                    put(b, 0xB7, |b| {
                        number(b, 0xF7, 1);
                        number(b, 0xF1, at - inside);
                    });
                });
            }
        });
        let mut parts = vec![(0x1C53_BB6B_u32, 0)];
        if !self.chapters.is_empty() {
            parts.push((0x1043_A770, foot.len() as u64));
            put(&mut foot, 0x1043_A770, |b| {
                put(b, 0x45B9, |b| {
                    for (n, (time, title)) in self.chapters.iter().enumerate() {
                        put(b, 0xB6, |b| {
                            number(b, 0x73C4, n as u64 + 1);
                            number(b, 0x91, *time as u64 * 1_000_000);
                            put(b, 0x80, |b| {
                                text(b, 0x85, title);
                                text(b, 0x437C, "und");
                            });
                        });
                    }
                });
            });
        }
        // It goes over what a full disk cut off. What is left of that is passed over.
        let left = self.out.seek(SeekFrom::End(0))?.saturating_sub(self.at + foot.len() as u64);
        self.out.seek(SeekFrom::Start(self.at))?;
        if left >= 9 {
            let mut hole = vec![0xEC];
            size(&mut hole, left - 9);
            self.out.write_all(&hole)?;
            self.at = self.out.seek(SeekFrom::Start(self.at + left))?;
        }
        let written = written.and(self.out.write_all(&foot));
        let mut way = Vec::new();
        put(&mut way, 0x114D_9B74, |b| {
            for (id, at) in parts {
                put(b, 0x4DBB, |b| {
                    put(b, 0x53AB, |b| b.extend(id.to_be_bytes()));
                    // Shorter than `number` writes it, or it would not fit.
                    name(b, 0x53AC);
                    b.push(0x86);
                    b.extend(&(self.at + at - inside).to_be_bytes()[2..]);
                });
            }
        });
        let mut long = Vec::new();
        put(&mut long, 0x4489, |b| b.extend((self.end as f64).to_be_bytes()));
        let mut whole = Vec::new();
        size(&mut whole, self.at + foot.len() as u64 - inside);
        let left = HOLE - way.len();
        nothing(&mut way, left);
        let whole_file = [(self.segment, whole), (self.seek, way)].into_iter().filter(|_| written.is_ok());
        for (at, bytes) in whole_file.chain([(self.duration, long)]) {
            self.out.seek(SeekFrom::Start(at))?;
            self.out.write_all(&bytes)?;
        }
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        written.map(|()| self.out)
    }
}

/// An element that is passed over, `long` bytes with all that belongs to it.
fn nothing(b: &mut Vec<u8>, long: usize) {
    match long {
        0 => {}
        2..=128 => {
            b.extend([0xEC, 0x80 | (long - 2) as u8]);
            b.extend(std::iter::repeat_n(0, long - 2));
        }
        _ => unreachable!("holes are small, and never of one byte"),
    }
}

fn track(b: &mut Vec<u8>, at: u64, kind: u64, codec: &str, config: &[u8]) {
    for (id, value) in [(0xD7, at), (0x73C5, at), (0x83, kind), (0x9C, 0)] {
        number(b, id, value);
    }
    text(b, 0x86, codec);
    if !config.is_empty() {
        put(b, 0x63A2, |b| b.extend(config));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// The elements in `data`: their names and what is in them.
    fn elements(data: &[u8]) -> Vec<(u32, &[u8])> {
        let (mut out, mut at) = (Vec::new(), 0);
        while at < data.len() {
            let wide = data[at].leading_zeros() as usize + 1;
            let id = data[at..at + wide].iter().fold(0, |id, b| id << 8 | u32::from(*b));
            at += wide;
            let wide = data[at].leading_zeros() as usize + 1;
            let long = data[at..at + wide].iter().fold(0u64, |v, b| v << 8 | u64::from(*b)) & !(1u64 << (7 * wide));
            at += wide;
            let end = if long == (1 << 56) - 1 { data.len() } else { at + long as usize };
            assert!(end <= data.len(), "{id:X} at {at} is {long} long");
            out.push((id, &data[at..end]));
            at = end;
        }
        out
    }

    fn inside<'a>(data: &'a [u8], path: &[u32]) -> &'a [u8] {
        path.iter().fold(data, |data, id| elements(data).into_iter().find(|(n, _)| n == id).unwrap_or_else(|| panic!("no {id:X}")).1)
    }

    fn int(data: &[u8]) -> u64 {
        data.iter().fold(0, |v, b| v << 8 | u64::from(*b))
    }

    fn formats() -> (VideoFormat, AudioFormat) {
        (VideoFormat { codec: Codec::H264, width: 64, height: 36, fps: 30, config: vec![1, 100, 0, 30], bitrate: 0 }, AudioFormat { name: String::new(), config: vec![0x11, 0x90], bitrate: 0 })
    }

    fn film() -> Mkv<Cursor<Vec<u8>>> {
        let (video, audio) = formats();
        let mut film = Mkv::new(Cursor::new(Vec::new()), &video, &[audio]).unwrap();
        // The sound comes first, as from a real encoder, and is told apart by its time.
        for n in 0..3i64 {
            film.push(1, Packet { data: [n as u8, 0xAA][..].into(), time: n * 48_000, key: true }).unwrap();
            for m in 0..30 {
                film.push(0, Packet { data: [m as u8; 5][..].into(), time: (n * 30 + m) * 3000, key: m == 0 }).unwrap();
            }
        }
        film
    }

    #[test]
    fn on_a_full_disk_everything_before_can_be_played() {
        let (video, _) = formats();
        let mut disk = crate::mp4::tests::Full(Cursor::new(Vec::new()), 40_000, 0);
        let mut file = Mkv::new(&mut disk, &video, &[]).unwrap();
        let failed = (0..300i64).find(|n| file.push(0, Packet { data: [1; 500][..].into(), time: n * 3000, key: n % 30 == 0 }).is_err());
        assert_eq!(failed, Some(90));
        file.finish_file().unwrap();
        let data = &disk.0.get_ref()[..];
        assert_eq!((data.len(), elements(data).len()), (40_000, 2));
        let segment = inside(data, &[0x1853_8067]);
        assert_eq!(elements(segment).iter().map(|(id, _)| *id).filter(|id| [0x1F43_B675, 0x1C53_BB6B].contains(id)).collect::<Vec<_>>(), [0x1F43_B675, 0x1F43_B675, 0x1C53_BB6B]);
        assert_eq!(f64::from_be_bytes(inside(segment, &[0x1549_A966, 0x4489]).try_into().unwrap()), 1967.0);
        let index = &segment[int(inside(segment, &[0x114D_9B74, 0x4DBB, 0x53AC])) as usize..];
        assert_eq!(elements(elements(index)[0].1).len(), 2);
    }

    #[test]
    fn nothing_is_written_behind_what_a_full_disk_cut_off() {
        let (video, audio) = formats();
        let mut disk = crate::mp4::tests::Full(Cursor::new(Vec::new()), 40_000, 1_000_000);
        let mut file = Mkv::new(&mut disk, &video, &[audio]).unwrap();
        for n in 0..300i64 {
            // The sound comes first: some of it waits when the pictures do not fit.
            file.push(1, Packet { data: [2; 50][..].into(), time: n * 1600 + 24_000, key: true }).unwrap();
            if file.push(0, Packet { data: [1; 500][..].into(), time: n * 3000, key: n % 30 == 0 }).is_err() {
                break;
            }
        }
        file.finish_file().unwrap();
        let segment = inside(&disk.0.get_ref()[..], &[0x1853_8067]);
        let all = elements(segment);
        assert_eq!(all.iter().map(|(id, _)| *id).filter(|id| [0x1F43_B675, 0x1C53_BB6B].contains(id)).collect::<Vec<_>>(), [0x1F43_B675, 0x1F43_B675, 0x1C53_BB6B]);
        // Each piece is whole.
        all.iter().filter(|(id, _)| *id == 0x1F43_B675).for_each(|(_, piece)| assert!(elements(piece).len() > 30));
    }

    #[test]
    fn a_file_that_ended_well_has_its_length_and_an_index() {
        let file = film().finish_file().unwrap().into_inner();
        let segment = inside(&file, &[0x1853_8067]);
        assert_eq!(elements(&file).len(), 2, "the length of all is right");
        let info = inside(segment, &[0x1549_A966]);
        assert_eq!(f64::from_be_bytes(inside(info, &[0x4489]).try_into().unwrap()), 2967.0);
        let way = inside(segment, &[0x114D_9B74, 0x4DBB]);
        let index = &segment[int(inside(way, &[0x53AC])) as usize..];
        let points: Vec<(u64, u64)> = elements(elements(index)[0].1).iter().map(|(_, p)| (int(inside(p, &[0xB3])), int(inside(p, &[0xB7, 0xF1])))).collect();
        assert_eq!(points.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1000, 2000]);
        for (time, at) in points {
            let piece = elements(&segment[at as usize..])[0];
            assert_eq!((piece.0, int(inside(piece.1, &[0xE7]))), (0x1F43_B675, time));
        }
    }

    #[test]
    fn everything_is_in_the_order_of_its_times() {
        let file = film().finish().unwrap().into_inner();
        let mut times = Vec::new();
        for (_, piece) in elements(inside(&file, &[0x1853_8067])).into_iter().filter(|(id, _)| *id == 0x1F43_B675) {
            let from = int(inside(piece, &[0xE7])) as i64;
            times.extend(elements(piece).iter().filter(|(id, _)| *id == 0xA3).map(|(_, b)| from + i64::from(i16::from_be_bytes([b[1], b[2]]))));
        }
        assert_eq!(times.len(), 93);
        assert!(times.is_sorted(), "{times:?}");
    }

    #[test]
    fn a_track_that_says_nothing_does_not_fill_the_memory() {
        let (video, audio) = formats();
        let mut film = Mkv::new(Cursor::new(Vec::new()), &video, &[audio]).unwrap();
        for n in 0..900 {
            film.push(0, Packet { data: [1].into(), time: n * 3000, key: n % 30 == 0 }).unwrap();
        }
        assert!(film.waiting.len() < 160, "{} wait", film.waiting.len());
        assert!(Mkv::new(Vec::new(), &VideoFormat { codec: Codec::ProRes, ..video }, &[]).is_err());
    }
}
