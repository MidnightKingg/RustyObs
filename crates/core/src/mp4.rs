//! MP4 in pieces: each second or so is written whole with its own index, so the file plays up to the last
//! piece even if nobody ever ends it.

use std::io::{self, Seek, SeekFrom, Write};

use crate::{AudioFormat, Codec, PICTURE_CLOCK, Packet, RATE, VideoFormat};

/// Of the times in the file's head.
const CLOCK: u32 = 1000;
/// How much room there is in the head for chapters, which are known at the end.
const ROOM: usize = 8192;

pub enum Track {
    Video(VideoFormat),
    Audio(AudioFormat),
}

impl Track {
    fn clock(&self) -> u32 {
        match self {
            Self::Video(_) => PICTURE_CLOCK,
            Self::Audio(_) => RATE,
        }
    }
}

struct Writing {
    track: Track,
    /// What is not in the file yet. How long the last one is shown is known when the next one comes.
    waiting: Vec<Packet>,
    /// How long the one before it was, for the last of all.
    usual: u32,
    end: i64,
}

pub struct Mp4<W: Write + Seek> {
    out: W,
    tracks: Vec<Writing>,
    pieces: u32,
    /// The last one is not whole: the disk is full.
    cut: bool,
    /// Where the pieces that start with a key picture are, and when: how a player finds its way.
    index: Vec<(i64, u64)>,
    at: u64,
    /// Where the length of the whole is written at the end.
    lengths: Vec<(u64, Option<usize>)>,
    /// Marks that players can jump to: when in milliseconds, and their names.
    pub chapters: Vec<(i64, String)>,
    /// Where the room for them is.
    room: u64,
}

/// A box: its length, its name, and what `fill` puts in it.
fn boxed(out: &mut Vec<u8>, name: &[u8; 4], fill: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend([0; 4]);
    out.extend(name);
    fill(out);
    let long = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&long.to_be_bytes());
}

/// One with a version and flags.
fn full(out: &mut Vec<u8>, name: &[u8; 4], version: u8, flags: u32, fill: impl FnOnce(&mut Vec<u8>)) {
    boxed(out, name, |out| {
        out.extend((u32::from(version) << 24 | flags).to_be_bytes());
        fill(out);
    });
}

fn u16s(out: &mut Vec<u8>, values: &[u16]) {
    values.iter().for_each(|v| out.extend(v.to_be_bytes()));
}

fn u32s(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend(v.to_be_bytes()));
}

/// No turn, no scale.
fn matrix(out: &mut Vec<u8>) {
    u32s(out, &[0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000]);
}

impl<W: Write + Seek> Mp4<W> {
    pub fn takes(codec: Codec) -> bool {
        names(codec).is_some()
    }

    pub fn new(mut out: W, tracks: Vec<Track>) -> io::Result<Self> {
        if let Some(Track::Video(v)) = tracks.iter().find(|t| matches!(t, Track::Video(v) if !Self::takes(v.codec))) {
            return Err(io::Error::other(format!("MPEG-4 has no way for {} from here", v.codec.name())));
        }
        let mut head = Vec::new();
        boxed(&mut head, b"ftyp", |b| {
            b.extend(b"isom");
            u32s(b, &[0x200]);
            b.extend(b"isomiso6mp41");
        });
        let (mut lengths, mut room) = (Vec::new(), 0);
        boxed(&mut head, b"moov", |b| {
            full(b, b"mvhd", 0, 0, |b| {
                u32s(b, &[0, 0, CLOCK]);
                lengths.push((b.len() as u64, None));
                u32s(b, &[0, 0x1_0000, 0x0100_0000, 0, 0]);
                matrix(b);
                u32s(b, &[0, 0, 0, 0, 0, 0, tracks.len() as u32 + 1]);
            });
            for (n, track) in tracks.iter().enumerate() {
                boxed(b, b"trak", |b| {
                    // Of the sounds the first is on: a player should not play all at once.
                    let first = tracks[..n].iter().all(|t| matches!(t, Track::Video(_)) != matches!(track, Track::Video(_)));
                    full(b, b"tkhd", 0, if first { 3 } else { 2 }, |b| {
                        u32s(b, &[0, 0, n as u32 + 1, 0]);
                        lengths.push((b.len() as u64, Some(n)));
                        u32s(b, &[0, 0, 0]);
                        let (volume, width, height) = match track {
                            Track::Video(v) => (0, v.width, v.height),
                            Track::Audio(_) => (0x100, 0, 0),
                        };
                        u16s(b, &[0, u16::from(volume > 0), volume, 0]);
                        matrix(b);
                        u32s(b, &[width << 16, height << 16]);
                    });
                    boxed(b, b"mdia", |b| media(b, track));
                });
            }
            boxed(b, b"mvex", |b| {
                for n in 1..=tracks.len() as u32 {
                    full(b, b"trex", 0, 0, |b| u32s(b, &[n, 1, 0, 0, 0]));
                }
            });
            room = b.len() as u64;
            boxed(b, b"free", |b| b.extend([0; ROOM - 8]));
        });
        out.write_all(&head)?;
        let tracks = tracks.into_iter().map(|track| {
            let usual = if let Track::Video(v) = &track { PICTURE_CLOCK / v.fps.max(1) } else { 1024 };
            Writing { track, waiting: Vec::new(), usual, end: 0 }
        });
        Ok(Self { out, tracks: tracks.collect(), pieces: 0, cut: false, index: Vec::new(), at: head.len() as u64, lengths, chapters: Vec::new(), room })
    }

    /// The packets of a track come in the order of their times, which start near 0.
    pub fn push(&mut self, track: usize, packet: Packet) -> io::Result<()> {
        let first = self.tracks[track].waiting.first().map(|p| p.time);
        let clock = i64::from(self.tracks[track].track.clock());
        // A piece ends where a picture begins that needs no other. An encoder may not make them as often as
        // it was told to: what waits is lost if the program is stopped, so it does not wait for long.
        let video = matches!(self.tracks[track].track, Track::Video(_));
        if first.is_some_and(|first| video && packet.key || packet.time - first >= 5 * clock) {
            let end = packet.time;
            self.write_piece(Some((track, end)))?;
        }
        self.tracks[track].waiting.push(packet);
        Ok(())
    }

    /// Writes what waits; `next`: the track whose next packet comes at this time.
    fn write_piece(&mut self, next: Option<(usize, i64)>) -> io::Result<()> {
        // Of the other tracks the last one waits on: how long it is, is not known yet.
        let mut runs = Vec::new();
        for (n, writing) in self.tracks.iter_mut().enumerate() {
            let all = next.is_none() || next.is_some_and(|(track, _)| track == n);
            let count = if all { writing.waiting.len() } else { writing.waiting.len().saturating_sub(1) };
            if count == 0 {
                continue;
            }
            let after = writing.waiting.get(count).map(|p| p.time).or(next.filter(|(track, _)| *track == n).map(|(_, end)| end));
            let run: Vec<Packet> = writing.waiting.drain(..count).collect();
            let mut long: Vec<u32> = run.windows(2).map(|w| (w[1].time - w[0].time).max(0) as u32).collect();
            let last = run[count - 1].time;
            long.push(after.map_or(*long.last().unwrap_or(&writing.usual), |after| (after - last).max(0) as u32));
            writing.usual = *long.last().unwrap_or(&writing.usual);
            runs.push((n, run, long));
        }
        if runs.is_empty() {
            return Ok(());
        }
        self.pieces += 1;
        let mut head = Vec::new();
        let mut offsets = Vec::new();
        boxed(&mut head, b"moof", |b| {
            full(b, b"mfhd", 0, 0, |b| u32s(b, &[self.pieces]));
            for (n, run, long) in &runs {
                let video = matches!(self.tracks[*n].track, Track::Video(_));
                boxed(b, b"traf", |b| {
                    // Offsets count from the start of the piece.
                    full(b, b"tfhd", 0, 0x02_0000, |b| u32s(b, &[*n as u32 + 1]));
                    full(b, b"tfdt", 1, 0, |b| b.extend((run[0].time.max(0) as u64).to_be_bytes()));
                    full(b, b"trun", 0, 0x701, |b| {
                        u32s(b, &[run.len() as u32]);
                        offsets.push(b.len());
                        u32s(b, &[0]);
                        for (packet, long) in run.iter().zip(long) {
                            // Whether it can be started from, and whether others need it.
                            let flags = if !video || packet.key { 0x0200_0000 } else { 0x0101_0000 };
                            u32s(b, &[*long, packet.data.len() as u32, flags]);
                        }
                    });
                });
            }
        });
        let mut from = head.len() + 8;
        for ((_, run, _), offset) in runs.iter().zip(offsets) {
            head[offset..offset + 4].copy_from_slice(&(from as u32).to_be_bytes());
            from += run.iter().map(|p| p.data.len()).sum::<usize>();
        }
        let body = from - head.len();
        u32s(&mut head, &[body as u32]);
        head.extend(b"mdat");
        for packet in runs.iter().flat_map(|(_, run, _)| run) {
            head.extend(&*packet.data);
        }
        // Only what is there whole counts: a disk can be full in the middle.
        self.cut = true;
        self.out.write_all(&head)?;
        self.out.flush()?;
        self.cut = false;
        if let Some((_, run, _)) = runs.iter().find(|(n, run, _)| matches!(self.tracks[*n].track, Track::Video(_)) && run[0].key) {
            self.index.push((run[0].time, self.at));
        }
        for (n, run, long) in &runs {
            self.tracks[*n].end = run[run.len() - 1].time + i64::from(long[long.len() - 1]);
        }
        self.at += head.len() as u64;
        Ok(())
    }

    /// How large the file is so far.
    pub fn size(&self) -> u64 {
        self.at
    }

    /// Ends the file: with what still waits, an index, and its length in the head. On a full disk there may be no room
    /// for the first two, but the head is there already.
    pub fn finish(mut self) -> io::Result<W> {
        // Nothing can be played that comes after a hole.
        let written = if self.cut { Ok(()) } else { self.write_piece(None) };
        let mut foot = Vec::new();
        if let Some(n) = self.tracks.iter().position(|t| matches!(t.track, Track::Video(_))) {
            boxed(&mut foot, b"mfra", |b| {
                full(b, b"tfra", 1, 0, |b| {
                    u32s(b, &[n as u32 + 1, 0, self.index.len() as u32]);
                    for (time, at) in &self.index {
                        b.extend((*time as u64).to_be_bytes());
                        b.extend(at.to_be_bytes());
                        // The first of its kind in the piece.
                        b.extend([1, 1, 1]);
                    }
                });
                // With itself.
                let long = b.len() as u32 + 16;
                full(b, b"mfro", 0, 0, |b| u32s(b, &[long]));
            });
        }
        // The index goes over what a full disk cut off. What is left of that is passed over.
        let left = self.out.seek(SeekFrom::End(0))?.saturating_sub(self.at + foot.len() as u64);
        self.out.seek(SeekFrom::Start(self.at))?;
        if left >= 8 {
            self.out.write_all(&[&(left as u32).to_be_bytes()[..], b"free"].concat())?;
            self.out.seek(SeekFrom::Start(self.at + left))?;
        }
        let written = written.and(self.out.write_all(&foot));
        let long: Vec<u32> = self.tracks.iter().map(|t| (t.end * i64::from(CLOCK) / i64::from(t.track.clock())) as u32).collect();
        for (at, track) in std::mem::take(&mut self.lengths) {
            let value = track.map_or(long.iter().copied().max().unwrap_or(0), |n| long[n]);
            self.out.seek(SeekFrom::Start(at))?;
            self.out.write_all(&value.to_be_bytes())?;
        }
        if !self.chapters.is_empty() {
            self.out.seek(SeekFrom::Start(self.room))?;
            self.out.write_all(&marks(&self.chapters))?;
        }
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        written.map(|()| self.out)
    }
}

/// The chapters as Nero wrote them, which most players know, and what is left of the room.
fn marks(chapters: &[(i64, String)]) -> Vec<u8> {
    let mut list = Vec::new();
    let mut count = 0u8;
    for (time, title) in chapters {
        let title = &title.as_bytes()[..title.floor_char_boundary(255)];
        if count == u8::MAX || list.len() + title.len() + 64 > ROOM {
            break;
        }
        list.extend((*time as u64 * 10_000).to_be_bytes());
        list.push(title.len() as u8);
        list.extend(title);
        count += 1;
    }
    let mut out = Vec::new();
    boxed(&mut out, b"udta", |b| {
        full(b, b"chpl", 1, 0, |b| {
            u32s(b, &[0]);
            b.push(count);
            b.extend(list);
        });
    });
    let left = ROOM - out.len() - 8;
    boxed(&mut out, b"free", |b| b.extend(std::iter::repeat_n(0, left)));
    out
}

fn media(b: &mut Vec<u8>, track: &Track) {
    // "und": no language.
    full(b, b"mdhd", 0, 0, |b| u32s(b, &[0, 0, track.clock(), 0, 0x55C4_0000]));
    let (kind, name) = match track {
        Track::Video(_) => (b"vide", "Picture"),
        Track::Audio(a) => (b"soun", if a.name.is_empty() { "Sound" } else { &a.name }),
    };
    full(b, b"hdlr", 0, 0, |b| {
        u32s(b, &[0]);
        b.extend(kind);
        u32s(b, &[0, 0, 0]);
        b.extend(name.as_bytes());
        b.push(0);
    });
    boxed(b, b"minf", |b| {
        match track {
            Track::Video(_) => full(b, b"vmhd", 0, 1, |b| u16s(b, &[0; 4])),
            Track::Audio(_) => full(b, b"smhd", 0, 0, |b| u16s(b, &[0; 2])),
        }
        boxed(b, b"dinf", |b| {
            full(b, b"dref", 0, 0, |b| {
                u32s(b, &[1]);
                full(b, b"url ", 0, 1, |_| {});
            });
        });
        boxed(b, b"stbl", |b| {
            full(b, b"stsd", 0, 0, |b| {
                u32s(b, &[1]);
                match track {
                    Track::Video(v) => picture_entry(b, v),
                    Track::Audio(a) => sound_entry(b, a),
                }
            });
            // The samples are in the pieces.
            full(b, b"stts", 0, 0, |b| u32s(b, &[0]));
            full(b, b"stsc", 0, 0, |b| u32s(b, &[0]));
            full(b, b"stsz", 0, 0, |b| u32s(b, &[0, 0]));
            full(b, b"stco", 0, 0, |b| u32s(b, &[0]));
        });
    });
}

/// What a codec is called in a file, and the record for its decoder.
fn names(codec: Codec) -> Option<(&'static [u8; 4], &'static [u8; 4])> {
    Some(match codec {
        Codec::H264 => (b"avc1", b"avcC"),
        Codec::Hevc => (b"hvc1", b"hvcC"),
        Codec::Av1 => (b"av01", b"av1C"),
        _ => return None,
    })
}

fn picture_entry(b: &mut Vec<u8>, v: &VideoFormat) {
    // `new` takes no other.
    let Some((name, config)) = names(v.codec) else { return };
    boxed(b, name, |b| {
        u16s(b, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, v.width as u16, v.height as u16]);
        u32s(b, &[0x48_0000, 0x48_0000, 0]);
        u16s(b, &[1]);
        b.extend([0; 32]);
        u16s(b, &[24, 0xFFFF]);
        boxed(b, config, |b| b.extend(&v.config));
        // BT.709, not the full range.
        boxed(b, b"colr", |b| {
            b.extend(b"nclx");
            u16s(b, &[1, 1, 1]);
            b.push(0);
        });
        boxed(b, b"pasp", |b| u32s(b, &[1, 1]));
    });
}

fn sound_entry(b: &mut Vec<u8>, a: &AudioFormat) {
    boxed(b, b"mp4a", |b| {
        u16s(b, &[0, 0, 0, 1, 0, 0, 0, 0, 2, 16, 0, 0]);
        u32s(b, &[RATE << 16]);
        full(b, b"esds", 0, 0, |b| {
            let config = a.config.len() as u8;
            // A stream, how it is decoded, and what the decoder needs; each says how long it is.
            b.extend([3, 23 + config, 0, 0, 0, 4, 15 + config, 0x40, 0x15, 0, 0, 0]);
            u32s(b, &[a.bitrate, a.bitrate]);
            b.extend([5, config]);
            b.extend(&a.config);
            b.extend([6, 1, 2]);
        });
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn formats() -> Vec<Track> {
        let video = VideoFormat { codec: Codec::H264, width: 64, height: 36, fps: 30, config: vec![1, 100, 0, 30], bitrate: 1000 };
        vec![Track::Video(video), Track::Audio(AudioFormat { name: String::new(), config: vec![0x11, 0x90], bitrate: 160_000 })]
    }

    fn packet(time: i64, key: bool, data: &[u8]) -> Packet {
        Packet { data: data.into(), time, key }
    }

    /// The boxes in `data`: their names and what is in them.
    fn boxes(data: &[u8]) -> Vec<(String, &[u8])> {
        let (mut out, mut at) = (Vec::new(), 0);
        while at < data.len() {
            let long = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            assert!(long >= 8 && at + long <= data.len(), "a box of {long} at {at} of {}", data.len());
            out.push((String::from_utf8_lossy(&data[at + 4..at + 8]).into_owned(), &data[at + 8..at + long]));
            at += long;
        }
        out
    }

    fn inside<'a>(data: &'a [u8], path: &[&str]) -> &'a [u8] {
        path.iter().fold(data, |data, name| boxes(data).into_iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}")).1)
    }

    fn int(data: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
    }

    /// A disk that has room for so many bytes, and maybe for more after it was full for the first time.
    pub struct Full(pub Cursor<Vec<u8>>, pub u64, pub u64);

    impl Write for Full {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let room = self.1.saturating_sub(self.0.position()) as usize;
            if room == 0 {
                self.1 += std::mem::take(&mut self.2);
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.0.write(&bytes[..bytes.len().min(room)])
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Full {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    #[test]
    fn on_a_full_disk_everything_before_can_be_played() {
        let mut disk = Full(Cursor::new(Vec::new()), 40_000, 0);
        let mut file = Mp4::new(&mut disk, formats()).unwrap();
        let failed = (0..300i64).find(|n| file.push(0, packet(n * 3000, n % 30 == 0, &[1; 500])).is_err());
        let whole = file.pieces as usize - 1;
        assert_eq!((failed, whole), (Some(whole as i64 * 30 + 30), 1));
        file.finish().unwrap();
        // Boxes from the first to the last byte, and an index at the end that knows the whole pieces.
        let data = &disk.0.get_ref()[..];
        assert_eq!(data.len(), 40_000);
        assert_eq!(boxes(data).iter().map(|(name, _)| &name[..]).collect::<Vec<_>>(), ["ftyp", "moov", "moof", "mdat", "free", "mfra"]);
        assert_eq!(int(inside(data, &["moov", "mvhd"]), 16), 1000);
        assert_eq!(int(inside(data, &["mfra", "tfra"]), 12), 1);
    }

    #[test]
    fn nothing_is_written_behind_what_a_full_disk_cut_off() {
        let mut disk = Full(Cursor::new(Vec::new()), 40_000, 1_000_000);
        let mut file = Mp4::new(&mut disk, formats()).unwrap();
        for n in 0..300i64 {
            // The sound of this moment waits when the pictures do not fit.
            file.push(1, packet(n * 1024, true, &[2; 50])).unwrap();
            if file.push(0, packet(n * 3000, n % 30 == 0, &[1; 500])).is_err() {
                break;
            }
        }
        file.finish().unwrap();
        assert_eq!(boxes(disk.0.get_ref()).iter().map(|(name, _)| &name[..]).collect::<Vec<_>>(), ["ftyp", "moov", "moof", "mdat", "free", "mfra"]);
    }

    /// Three seconds with a key picture each, and their sound.
    fn film(end: bool) -> Vec<u8> {
        let mut file = Mp4::new(Cursor::new(Vec::new()), formats()).unwrap();
        for n in 0..90i64 {
            file.push(0, packet(n * 3000, n % 30 == 0, &[n as u8; 5])).unwrap();
            while file.tracks[1].waiting.last().map_or(file.tracks[1].end, |p| p.time + 1024) * 30 < n * 48_000 {
                let time = file.tracks[1].waiting.last().map_or(file.tracks[1].end, |p| p.time + 1024);
                file.push(1, packet(time, true, &[0xAA; 3])).unwrap();
            }
        }
        if end { file.finish().unwrap().into_inner() } else { file.out.into_inner() }
    }

    #[test]
    fn each_piece_can_be_read_without_the_others() {
        let file = film(false);
        let all = boxes(&file);
        let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["ftyp", "moov", "moof", "mdat", "moof", "mdat"], "the third second was not over");
        let second = all[4].1;
        let picture = inside(second, &["traf"]);
        assert_eq!(int(inside(picture, &["tfdt"]), 8), 90_000, "it says when it starts");
        let run = inside(picture, &["trun"]);
        assert_eq!((int(run, 4), int(run, 12), int(run, 16), int(run, 20)), (30, 3000, 5, 0x0200_0000));
        assert_eq!(int(run, 32), 0x0101_0000, "the next needs the first");
        // The first sample is where it says.
        let at = file.windows(4).enumerate().filter(|(_, w)| *w == b"moof").nth(1).unwrap().0 - 4;
        assert_eq!(file[at + int(run, 8) as usize], 30);
    }

    #[test]
    fn a_file_that_ended_well_knows_its_length_and_its_key_pictures() {
        let file = film(true);
        let moov = inside(&file, &["moov"]);
        assert_eq!(int(inside(moov, &["mvhd"]), 16), 3000);
        assert_eq!(int(inside(moov, &["trak", "tkhd"]), 20), 3000);
        let index = inside(&file, &["mfra", "tfra"]);
        assert_eq!(int(index, 12), 3);
        for n in 0..3 {
            let entry = &index[16 + n * 19..];
            assert_eq!(int(entry, 4), 90_000 * n as u32);
            let at = int(entry, 12) as usize;
            assert_eq!(&file[at + 4..at + 8], b"moof");
        }
        let foot = int(inside(&file, &["mfra", "mfro"]), 4) as usize;
        assert_eq!(&file[file.len() - foot + 4..file.len() - foot + 8], b"mfra");
    }

    #[test]
    fn chapters_have_room_in_the_head() {
        for count in [2usize, 3000] {
            let mut file = Mp4::new(Cursor::new(Vec::new()), formats()).unwrap();
            file.push(0, packet(0, true, &[1])).unwrap();
            file.chapters = (0..count).map(|n| (n as i64 * 1500, format!("Chapter {n}"))).collect();
            let file = file.finish().unwrap().into_inner();
            let moov = inside(&file, &["moov"]);
            let list = inside(moov, &["udta", "chpl"]);
            assert_eq!((list[0], usize::from(list[8])), (1, count.min(255)));
            assert_eq!((&list[9..17], list[17], &list[18..27]), (&0u64.to_be_bytes()[..], 9, &b"Chapter 0"[..]));
            assert_eq!(&list[27..35], 15_000_000u64.to_be_bytes());
            assert_eq!(boxes(&file).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["ftyp", "moov", "moof", "mdat", "mfra"]);
        }
    }

    #[test]
    fn an_encoder_that_makes_no_more_key_pictures_does_not_keep_the_film_in_memory() {
        let mut file = Mp4::new(Cursor::new(Vec::new()), formats()).unwrap();
        for n in 0..360 {
            file.push(0, packet(n * 3000, n == 0, &[1])).unwrap();
        }
        assert_eq!(boxes(&file.out.into_inner()).iter().filter(|(name, _)| name == "moof").count(), 2);
    }

    #[test]
    fn a_picture_that_was_left_out_makes_the_one_before_it_longer() {
        let mut file = Mp4::new(Cursor::new(Vec::new()), formats()).unwrap();
        for (time, key) in [(0, true), (3000, false), (9000, false), (12_000, true)] {
            file.push(0, packet(time, key, &[1])).unwrap();
        }
        let file = file.finish().unwrap().into_inner();
        let run = inside(&file, &["moof", "traf", "trun"]);
        assert_eq!([int(run, 12), int(run, 24), int(run, 36)], [3000, 6000, 3000]);
    }
}
