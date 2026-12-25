//! What FFmpeg sends back when it encodes for a stream: FLV, whose tags are what RTMP carries, and IVF for
//! VP8, which it does not put into FLV.

use std::io::{self, ErrorKind, Read};

use crate::Codec;
use crate::codec::Carried;
use crate::video::Unpacked;

pub struct Back<R> {
    from: R,
    codec: Codec,
    /// The head was read.
    begun: bool,
    /// Whoever listens was told what a decoder needs.
    told: bool,
}

/// More than any picture has.
const MOST: usize = 64 << 20;

impl<R: Read> Back<R> {
    pub fn new(from: R, codec: Codec) -> Self {
        Self { from, codec, begun: false, told: false }
    }

    /// The format that FFmpeg has to write.
    pub fn format(codec: Codec) -> &'static str {
        if codec == Codec::Vp8 { "ivf" } else { "flv" }
    }

    fn take(&mut self, count: usize) -> io::Result<Vec<u8>> {
        if count > MOST {
            return Err(io::Error::new(ErrorKind::InvalidData, "a picture without an end"));
        }
        let mut bytes = vec![0; count];
        self.from.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn ivf(&mut self) -> io::Result<Option<Unpacked>> {
        if !std::mem::replace(&mut self.begun, true) {
            self.take(32)?;
        }
        let head = self.take(12)?;
        let data = self.take(u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize)?;
        Ok(Some(Unpacked { key: data.first().is_some_and(|b| b & 1 == 0), data, config: None }))
    }

    /// Nothing for a tag that has no picture.
    fn flv(&mut self) -> io::Result<Option<Unpacked>> {
        if !std::mem::replace(&mut self.begun, true) {
            // The head, and the size of the tag that is not before it.
            self.take(13)?;
        }
        let head = self.take(11)?;
        let body = self.take(usize::from(head[1]) << 16 | usize::from(head[2]) << 8 | usize::from(head[3]))?;
        self.take(4)?;
        let Some(first) = body.first().filter(|_| head[0] == 9) else { return Ok(None) };
        let key = first >> 4 & 7 == 1;
        let picture = |data: &[u8]| Some(Unpacked { data: data.to_vec(), key, config: None });
        let config = |config: &[u8]| Some(Unpacked { config: Some(config.to_vec()), ..Unpacked::default() });
        Ok(match (self.codec.carried(), first & 15) {
            (Some(Carried::New(_)), kind) if first & 0x80 > 0 && body.len() >= 5 => match (self.codec, kind) {
                (_, 0) => config(&body[5..]),
                // How much later it is shown is before the picture; only H.266 has pictures that wait for others.
                (Codec::Vvc, 1) if body.len() > 8 => picture(&body[5..]),
                (Codec::Vvc, 3) => picture(&[&[0, 0, 0], &body[5..]].concat()),
                (Codec::Hevc, 1) if body.len() > 8 => picture(&body[8..]),
                (_, 1 | 3) => picture(&body[5..]),
                _ => None,
            },
            (Some(Carried::Old(7)), 7) if body.len() > 5 => match body[1] {
                0 => config(&body[5..]),
                1 => picture(&body[5..]),
                _ => None,
            },
            (Some(Carried::Old(id)), kind) if id == kind && id != 7 => picture(&body[1..]),
            _ => None,
        })
    }
}

/// The next picture, or what the decoder has to know.
impl<R: Read> Iterator for Back<R> {
    type Item = io::Result<Unpacked>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let read = if self.codec == Codec::Vp8 { self.ivf() } else { self.flv() };
            let mut one = match read {
                Ok(Some(one)) => one,
                Ok(None) => continue,
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => return None,
                Err(e) => return Some(Err(e)),
            };
            if !self.told && one.config.is_none() {
                // A decoder of these needs nothing beforehand.
                one.config = Some(if self.codec == Codec::Vp8 { vec![1, 0, 0, 0, 0, 10, 0x82, 1, 1, 1, 0, 0] } else { Vec::new() });
            }
            self.told = true;
            return Some(Ok(one));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flv(tags: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = vec![0; 13];
        for (kind, body) in tags {
            out.extend([*kind, 0, 0, body.len() as u8, 0, 0, 0, 0, 0, 0, 0]);
            out.extend(*body);
            out.extend([0; 4]);
        }
        out
    }

    fn all(codec: Codec, bytes: &[u8]) -> Vec<(Option<Vec<u8>>, Vec<u8>, bool)> {
        Back::new(bytes, codec).map(Result::unwrap).map(|u| (u.config, u.data, u.key)).collect()
    }

    #[test]
    fn the_old_and_the_new_way_are_read() {
        let h264 = flv(&[(18, &[2, 0]), (9, &[0x17, 0, 0, 0, 0, 1, 100]), (9, &[0x17, 1, 0, 0, 0, 5]), (9, &[0x27, 1, 0, 0, 0, 6])]);
        assert_eq!(all(Codec::H264, &h264), [(Some(vec![1, 100]), vec![], false), (None, vec![5], true), (None, vec![6], false)]);
        let hevc = flv(&[(9, b"\x90hvc1\x01"), (9, b"\x94hvc1meta"), (9, b"\x91hvc1\0\0\0\x07"), (9, b"\xA3hvc1\x08")]);
        assert_eq!(all(Codec::Hevc, &hevc), [(Some(vec![1]), vec![], false), (None, vec![7], true), (None, vec![8], false)]);
        let vvc = flv(&[(9, b"\x90vvc1\x01"), (9, b"\x91vvc1\0\0\x21\x07"), (9, b"\xA3vvc1\x08")]);
        assert_eq!(all(Codec::Vvc, &vvc)[1..], [(None, vec![0, 0, 0x21, 7], true), (None, vec![0, 0, 0, 8], false)], "it says when it is shown");
    }

    #[test]
    fn what_needs_no_record_says_so_with_the_first_picture() {
        assert_eq!(all(Codec::Sorenson, &flv(&[(9, &[0x12, 1, 2]), (9, &[0x22, 3])])), [(Some(vec![]), vec![1, 2], true), (None, vec![3], false)]);
        let ivf = [&[0; 32][..], &[2, 0, 0, 0], &[0; 8], &[0x10, 9], &[1, 0, 0, 0], &[0; 8], &[0x11]].concat();
        let vp8 = all(Codec::Vp8, &ivf);
        assert_eq!((vp8.len(), vp8[0].2, vp8[1].2), (2, true, false));
        assert_eq!(vp8[0].0.as_ref().unwrap()[..4], [1, 0, 0, 0]);
    }

    #[test]
    fn one_that_is_cut_off_ends_and_nonsense_does_not_fill_the_memory() {
        let whole = flv(&[(9, &[0x17, 1, 0, 0, 0, 5])]);
        assert!(all(Codec::H264, &whole[..whole.len() - 6]).is_empty());
        let ivf = [&[0; 32][..], &[0xFF; 12]].concat();
        assert!(Back::new(&ivf[..], Codec::Vp8).next().unwrap().is_err());
    }
}
