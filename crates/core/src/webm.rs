//! Reads the pictures of a WebM: those of the video, and those beside them that say how much of it shows
//! through, which Windows' own reader leaves out.

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use crate::project::Size;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Vp8,
    Vp9,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Shot {
    /// In nanoseconds from the beginning.
    pub time: i64,
    pub key: bool,
    pub color: Vec<u8>,
    /// Another picture whose brightness is how opaque this one is.
    pub alpha: Option<Vec<u8>>,
}

pub struct Webm<R> {
    from: BufReader<R>,
    at: u64,
    pub format: Format,
    pub size: Size,
    pub see_through: bool,
    track: u64,
    /// How many nanoseconds a unit of time is.
    unit: i64,
    /// In nanoseconds; 0 if the file does not say.
    pub long: i64,
    /// Where the pictures begin, and the end of all.
    first: u64,
    end: u64,
    /// The time of the cluster that is read, and where that ends.
    cluster: i64,
    /// Places that begin with a whole picture, by their times: all that have been passed.
    keys: Vec<(i64, u64)>,
}

/// No picture is as large as this. A length that says so is damaged.
const MOST: u64 = 64 << 20;
/// A length that is not known: up to the end of what it is in.
const OPEN: u64 = u64::MAX;

const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;
const GROUP: u32 = 0xA0;
const SIMPLE: u32 = 0xA3;
const BLOCK: u32 = 0xA1;
const ADDITIONS: u32 = 0x75A1;
const MORE: u32 = 0xA6;

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

impl<R: Read + Seek> Webm<R> {
    /// Nothing if it is no WebM with a video in VP8 or VP9.
    pub fn open(mut from: R) -> io::Result<Option<Self>> {
        let end = from.seek(SeekFrom::End(0))?;
        from.seek(SeekFrom::Start(0))?;
        let mut this = Self { from: BufReader::with_capacity(1 << 18, from), at: 0, format: Format::Vp8, size: (0, 0), see_through: false, track: 0, unit: 1_000_000, long: 0, first: 0, end, cluster: 0, keys: Vec::new() };
        let Ok((0x1A45_DFA3, long)) = this.element() else { return Ok(None) };
        this.skip(long)?;
        let (id, long) = this.element()?;
        if id != SEGMENT {
            return Ok(None);
        }
        this.end = this.at.saturating_add(long).min(end);
        while this.at < this.end {
            let (begins, (id, long)) = (this.at, this.element()?);
            match id {
                CLUSTER => {
                    this.first = begins;
                    break;
                }
                0x1549_A966 => this.info(long)?,
                0x1654_AE6B => this.tracks(long)?,
                _ => this.skip(long)?,
            }
        }
        if this.track == 0 || this.first == 0 || this.size.0 == 0 || this.size.1 == 0 {
            return Ok(None);
        }
        this.go(this.first)?;
        Ok(Some(this))
    }

    fn byte(&mut self) -> io::Result<u8> {
        let mut one = [0];
        self.from.read_exact(&mut one)?;
        self.at += 1;
        Ok(one[0])
    }

    fn bytes(&mut self, long: u64) -> io::Result<Vec<u8>> {
        if long > MOST || self.at.saturating_add(long) > self.end {
            return Err(bad("it is damaged"));
        }
        let mut out = vec![0; long as usize];
        self.from.read_exact(&mut out)?;
        self.at += long;
        Ok(out)
    }

    fn skip(&mut self, long: u64) -> io::Result<()> {
        let to = self.at.saturating_add(long).min(self.end);
        self.from.seek_relative((to - self.at) as i64)?;
        self.at = to;
        Ok(())
    }

    fn go(&mut self, to: u64) -> io::Result<()> {
        self.from.seek(SeekFrom::Start(to))?;
        self.at = to;
        Ok(())
    }

    /// The name and the length of what comes next.
    fn element(&mut self) -> io::Result<(u32, u64)> {
        let first = self.byte()?;
        let more = first.leading_zeros();
        if more > 3 {
            return Err(bad("it is damaged"));
        }
        let id = (0..more).try_fold(u32::from(first), |id, _| io::Result::Ok(id << 8 | u32::from(self.byte()?)))?;
        Ok((id, self.length()?))
    }

    fn length(&mut self) -> io::Result<u64> {
        let first = self.byte()?;
        let more = first.leading_zeros();
        if more > 7 {
            return Err(bad("it is damaged"));
        }
        let least = u64::from(first) & (0x7F >> more);
        let value = (0..more).try_fold(least, |value, _| io::Result::Ok(value << 8 | u64::from(self.byte()?)))?;
        Ok(if value == (1 << (7 * (more + 1))) - 1 { OPEN } else { value })
    }

    fn number(&mut self, long: u64) -> io::Result<u64> {
        Ok(self.bytes(long)?.iter().fold(0, |value, b| value << 8 | u64::from(*b)))
    }

    /// Goes through what is inside of something that is `long`.
    fn each(&mut self, long: u64, mut with: impl FnMut(&mut Self, u32, u64) -> io::Result<()>) -> io::Result<()> {
        let end = self.at.saturating_add(long).min(self.end);
        while self.at < end {
            let (id, long) = self.element()?;
            let next = self.at.saturating_add(long).min(end);
            with(self, id, long)?;
            if self.at != next {
                self.go(next)?;
            }
        }
        Ok(())
    }

    fn info(&mut self, long: u64) -> io::Result<()> {
        let mut units = 0.0;
        self.each(long, |this, id, long| {
            match id {
                0x2A_D7B1 => this.unit = this.number(long)?.clamp(1, 1_000_000_000) as i64,
                0x4489 => {
                    let raw = this.bytes(long)?;
                    units = match raw[..] {
                        [a, b, c, d] => f32::from_be_bytes([a, b, c, d]).into(),
                        [a, b, c, d, e, f, g, h] => f64::from_be_bytes([a, b, c, d, e, f, g, h]),
                        _ => 0.0,
                    };
                }
                _ => {}
            }
            Ok(())
        })?;
        self.long = (units * self.unit as f64).max(0.0) as i64;
        Ok(())
    }

    fn tracks(&mut self, long: u64) -> io::Result<()> {
        self.each(long, |this, id, long| {
            if id != 0xAE || this.track != 0 {
                return Ok(());
            }
            let (mut number, mut codec, mut size, mut alpha, mut simple) = (0, Vec::new(), (0, 0), false, true);
            this.each(long, |this, id, long| {
                match id {
                    0xD7 => number = this.number(long)?,
                    0x86 => codec = this.bytes(long)?,
                    // Compressed or encrypted once more: no program writes a WebM so.
                    0x6D80 => simple = false,
                    0xE0 => this.each(long, |this, id, long| {
                        match id {
                            0xB0 => size.0 = this.number(long)?,
                            0xBA => size.1 = this.number(long)?,
                            0x53C0 => alpha = this.number(long)? == 1,
                            _ => {}
                        }
                        Ok(())
                    })?,
                    _ => {}
                }
                Ok(())
            })?;
            let format = match &codec[..] {
                b"V_VP8" => Format::Vp8,
                b"V_VP9" => Format::Vp9,
                _ => return Ok(()),
            };
            if simple && number != 0 && size.0.max(size.1) <= 16_384 {
                (this.track, this.format, this.size, this.see_through) = (number, format, (size.0 as u32, size.1 as u32), alpha);
            }
            Ok(())
        })
    }

    /// The next picture, or nothing at the end. A file that was cut off ends where it was.
    pub fn shot(&mut self) -> io::Result<Option<Shot>> {
        while self.at < self.end {
            let begins = self.at;
            let (id, long) = match self.element() {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                other => other?,
            };
            let shot = match id {
                // What is in them is read as if it was beside them: their length may not be known.
                CLUSTER | SEGMENT => continue,
                0xE7 => {
                    self.cluster = self.number(long)?.min(i64::MAX as u64) as i64;
                    continue;
                }
                SIMPLE => {
                    let data = self.bytes(long)?;
                    self.block(data, None, None)
                }
                GROUP => {
                    let (mut block, mut alpha, mut key) = (Vec::new(), None, true);
                    self.each(long, |this, id, long| {
                        match id {
                            BLOCK => block = this.bytes(long)?,
                            // It needs another picture.
                            0xFB => key = false,
                            ADDITIONS => this.each(long, |this, id, long| {
                                if id != MORE {
                                    return Ok(());
                                }
                                let (mut which, mut data) = (1, Vec::new());
                                this.each(long, |this, id, long| {
                                    match id {
                                        0xEE => which = this.number(long)?,
                                        0xA5 => data = this.bytes(long)?,
                                        _ => {}
                                    }
                                    Ok(())
                                })?;
                                if which == 1 && !data.is_empty() {
                                    alpha = Some(data);
                                }
                                Ok(())
                            })?,
                            _ => {}
                        }
                        Ok(())
                    })?;
                    self.block(block, alpha, Some(key))
                }
                _ => {
                    self.skip(if long == OPEN { 0 } else { long })?;
                    continue;
                }
            };
            if let Some(shot) = shot {
                if shot.key && self.keys.last().is_none_or(|(time, _)| shot.time > *time) {
                    self.keys.push((shot.time, begins));
                }
                return Ok(Some(shot));
            }
        }
        Ok(None)
    }

    /// A block has the number of its track, its time in the cluster, and flags before its picture.
    fn block(&self, mut data: Vec<u8>, alpha: Option<Vec<u8>>, key: Option<bool>) -> Option<Shot> {
        let first = *data.first()?;
        let more = first.leading_zeros() as usize;
        let head = more + 4;
        if more > 3 || data.len() <= head {
            return None;
        }
        let track = data[1..=more].iter().fold(u64::from(first) & (0x7F >> more), |n, b| n << 8 | u64::from(*b));
        let (time, flags) = (i16::from_be_bytes([data[more + 1], data[more + 2]]), data[more + 3]);
        // Several pictures in one block: only sound is stored so.
        if track != self.track || flags & 6 != 0 {
            return None;
        }
        data.drain(..head);
        Some(Shot { time: self.cluster.saturating_add(time.into()).saturating_mul(self.unit), key: key.unwrap_or(flags & 0x80 != 0), color: data, alpha })
    }

    /// Goes to the last whole picture that is not after `time`: from there on, pictures can be decoded.
    pub fn seek(&mut self, time: i64) -> io::Result<()> {
        // What has not been read yet is looked through.
        if self.keys.last().is_none_or(|(last, _)| *last < time) {
            let (from, cluster) = (self.at, self.cluster);
            while let Some(shot) = self.shot()? {
                if shot.key && shot.time > time {
                    break;
                }
            }
            (self.at, self.cluster) = (from, cluster);
        }
        let to = self.keys.iter().rev().find(|(t, _)| *t <= time).or(self.keys.first()).copied();
        let Some((time, place)) = to else { return self.go(self.first) };
        self.go(place)?;
        // The time of its cluster was before it. Times of blocks count from there.
        self.cluster = self.cluster_of(time, place)?;
        Ok(())
    }

    /// The time of the cluster in which the picture at `place` is, which is at `time`.
    fn cluster_of(&mut self, time: i64, place: u64) -> io::Result<i64> {
        self.cluster = 0;
        let shot = self.shot()?;
        self.go(place)?;
        Ok(shot.map_or(0, |shot| (time - shot.time) / self.unit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn element(id: u32, inside: &[u8]) -> Vec<u8> {
        let id: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        [&id[..], &(inside.len() as u64 | 1 << 56).to_be_bytes(), inside].concat()
    }

    fn block(time: i16, flags: u8, data: &[u8]) -> Vec<u8> {
        [&[0x81][..], &time.to_be_bytes(), &[flags], data].concat()
    }

    /// Five pictures in two clusters, every other one whole, with a sound between them.
    fn file() -> Vec<u8> {
        let video = [element(0xB0, &[2, 128]), element(0xBA, &[1, 104]), element(0x53C0, &[1])].concat();
        let track = element(0xAE, &[element(0xD7, &[1]), element(0x86, b"V_VP9"), element(0xE0, &video)].concat());
        let sound = element(0xAE, &[element(0xD7, &[2]), element(0x86, b"A_OPUS")].concat());
        let seen = |time, whole: bool, data: &[u8]| {
            let more = element(MORE, &[element(0xEE, &[1]), element(0xA5, &[data, b"!"].concat())].concat());
            let other = if whole { Vec::new() } else { element(0xFB, &[0xFF]) };
            element(GROUP, &[element(BLOCK, &block(time, 0, data)), element(ADDITIONS, &more), other].concat())
        };
        let one = [element(0xE7, &[0]), seen(0, true, b"a"), element(SIMPLE, &[0x82, 0, 0, 0x80, 9, 9]), seen(40, false, b"b"), seen(80, true, b"c")].concat();
        let two = [element(0xE7, &[3, 232]), seen(0, false, b"d"), element(SIMPLE, &block(40, 0x80, b"e"))].concat();
        let info = element(0x1549_A966, &[element(0x2A_D7B1, &[15, 66, 64]), element(0x4489, &1080f32.to_be_bytes())].concat());
        // As from a live recording: nobody knew how long the first cluster would be.
        let open = [&CLUSTER.to_be_bytes()[..], &[0xFF], &one].concat();
        let all = [info, element(0x1654_AE6B, &[sound, track].concat()), open, element(CLUSTER, &two)].concat();
        [element(0x1A45_DFA3, &element(0x4282, b"webm")), element(SEGMENT, &all)].concat()
    }

    fn rest(webm: &mut Webm<Cursor<Vec<u8>>>) -> Vec<(i64, bool, String, bool)> {
        std::iter::from_fn(|| webm.shot().unwrap()).map(|s| (s.time / 1_000_000, s.key, String::from_utf8(s.color).unwrap(), s.alpha.is_some_and(|a| a.ends_with(b"!")))).collect()
    }

    #[test]
    fn every_picture_comes_with_its_time_and_what_shows_through() {
        let mut webm = Webm::open(Cursor::new(file())).unwrap().unwrap();
        assert_eq!((webm.format, webm.size, webm.see_through, webm.long), (Format::Vp9, (640, 360), true, 1_080_000_000));
        let all = [(0, true, "a", true), (40, false, "b", true), (80, true, "c", true), (1000, false, "d", true), (1040, true, "e", false)].map(|(t, k, c, a)| (t, k, c.to_owned(), a));
        assert_eq!(rest(&mut webm), all);
        for (to, from) in [(0, 0), (79, 0), (80, 2), (1039, 2), (5000, 4), (-5, 0)] {
            webm.seek(to * 1_000_000).unwrap();
            assert_eq!(rest(&mut webm), all[from..], "{to}");
        }
        // Also to where it has not been yet.
        let mut fresh = Webm::open(Cursor::new(file())).unwrap().unwrap();
        fresh.seek(1_039_000_000).unwrap();
        assert_eq!(rest(&mut fresh), all[2..]);
    }

    #[test]
    fn other_files_are_none_and_damaged_ones_end() {
        assert!(Webm::open(Cursor::new(b"RIFF....".to_vec())).unwrap().is_none());
        assert!(Webm::open(Cursor::new(Vec::new())).unwrap().is_none());
        let whole = file();
        let read = |bytes: Vec<u8>| {
            if let Ok(Some(mut webm)) = Webm::open(Cursor::new(bytes)) {
                assert!(std::iter::from_fn(|| webm.shot().ok().flatten()).count() < 100);
                _ = webm.seek(80_000_000);
            }
        };
        for at in 0..whole.len() {
            read(whole[..at].to_vec());
            for value in [0, 1, 0x7F, 0xFF] {
                let mut bytes = whole.clone();
                bytes[at] = value;
                read(bytes);
            }
        }
    }
}
