//! The server's side of a WebSocket: what a program sends, piece by piece, and what is sent to it.

use std::io::{Error, ErrorKind, Read, Result};

pub const TEXT: u8 = 1;
pub const BINARY: u8 = 2;
pub const CLOSE: u8 = 8;
const PING: u8 = 9;
pub const PONG: u8 = 10;

/// Something that a program sent, whole.
#[derive(Debug, PartialEq)]
pub enum Heard {
    Text(Vec<u8>),
    Binary(Vec<u8>),
    /// Wants the same back.
    Ping(Vec<u8>),
    Close,
}

/// Puts together what comes in pieces.
pub struct Ear<R> {
    from: R,
    /// How many bytes one can have.
    most: usize,
    /// What has begun and has not ended yet, and what it is.
    begun: Option<(u8, Vec<u8>)>,
}

impl<R: Read> Ear<R> {
    pub fn new(from: R, most: usize) -> Self {
        Self { from, most, begun: None }
    }

    /// The next one. An error if it is over, or if this is no WebSocket.
    pub fn hear(&mut self) -> Result<Heard> {
        let wrong = |why| Err(Error::new(ErrorKind::InvalidData, why));
        loop {
            let mut head = [0; 2];
            self.from.read_exact(&mut head)?;
            let (last, kind, hidden) = (head[0] & 0x80 != 0, head[0] & 15, head[1] & 0x80 != 0);
            if head[0] & 0x70 != 0 || !hidden {
                return wrong("a frame of nobody");
            }
            let long = match head[1] & 0x7F {
                126 => {
                    let mut long = [0; 2];
                    self.from.read_exact(&mut long)?;
                    u64::from(u16::from_be_bytes(long))
                }
                127 => {
                    let mut long = [0; 8];
                    self.from.read_exact(&mut long)?;
                    u64::from_be_bytes(long)
                }
                short => u64::from(short),
            };
            let there = self.begun.as_ref().map_or(0, |(_, bytes)| bytes.len());
            if long > (self.most - there) as u64 || kind >= CLOSE && (long > 125 || !last) {
                return wrong("too long");
            }
            let mut mask = [0; 4];
            self.from.read_exact(&mut mask)?;
            let mut bytes = vec![0; long as usize];
            self.from.read_exact(&mut bytes)?;
            bytes.iter_mut().zip(mask.iter().cycle()).for_each(|(byte, mask)| *byte ^= mask);
            let (kind, bytes) = match (kind, self.begun.take()) {
                (TEXT | BINARY, None) => (kind, bytes),
                (0, Some((kind, mut all))) => {
                    all.append(&mut bytes);
                    (kind, all)
                }
                (CLOSE, _) => return Ok(Heard::Close),
                (PING, begun) => {
                    self.begun = begun;
                    return Ok(Heard::Ping(bytes));
                }
                (PONG, begun) => {
                    self.begun = begun;
                    continue;
                }
                _ => return wrong("out of turn"),
            };
            match (last, kind) {
                (false, _) => self.begun = Some((kind, bytes)),
                (true, TEXT) => return Ok(Heard::Text(bytes)),
                (true, _) => return Ok(Heard::Binary(bytes)),
            }
        }
    }
}

/// `bytes`, as a server sends them.
pub fn frame(kind: u8, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80 | kind];
    match bytes.len() {
        long @ 0..126 => out.push(long as u8),
        long @ 126..=0xFFFF => {
            out.push(126);
            out.extend((long as u16).to_be_bytes());
        }
        long => {
            out.push(127);
            out.extend((long as u64).to_be_bytes());
        }
    }
    out.extend(bytes);
    out
}

pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let all = (0..3).fold(0u32, |all, n| all << 8 | u32::from(three.get(n).copied().unwrap_or(0)));
        for n in 0..4 {
            out.push(if n <= three.len() { char::from(LETTERS[(all >> (18 - 6 * n) & 63) as usize]) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As a program sends it.
    fn sent(head: u8, bytes: &[u8]) -> Vec<u8> {
        let mut out = frame(0, bytes);
        out[0] = head;
        out[1] |= 0x80;
        let at = out.len() - bytes.len();
        out.splice(at..at, [1, 2, 3, 4]);
        out[at + 4..].iter_mut().enumerate().for_each(|(n, b)| *b ^= (n % 4 + 1) as u8);
        out
    }

    #[test]
    fn pieces_are_put_together() {
        let all = [sent(0x01, b"Hel"), sent(0x89, b"?"), sent(0x00, b"l"), sent(0x8A, b""), sent(0x80, b"o"), sent(0x82, &[7; 70_000]), sent(0x81, &[b'a'; 300]), sent(0x88, &[3, 0xE8])].concat();
        let mut ear = Ear::new(&all[..], 100_000);
        assert_eq!(ear.hear().unwrap(), Heard::Ping(b"?".into()));
        assert_eq!(ear.hear().unwrap(), Heard::Text(b"Hello".into()));
        assert_eq!(ear.hear().unwrap(), Heard::Binary(vec![7; 70_000]));
        assert_eq!(ear.hear().unwrap(), Heard::Text(vec![b'a'; 300]));
        assert_eq!(ear.hear().unwrap(), Heard::Close);
        assert!(ear.hear().is_err());
        // From the standard: a masked "Hello", and one without a mask.
        assert_eq!(Ear::new(&b"\x81\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58"[..], 100).hear().unwrap(), Heard::Text(b"Hello".into()));
        assert_eq!(frame(TEXT, b"Hello"), b"\x81\x05Hello");
    }

    #[test]
    fn nobody_can_fill_the_memory_or_break_the_order() {
        let huge = [&[0x82u8, 0xFF][..], &u64::MAX.to_be_bytes()].concat();
        let two = [sent(0x01, &[1; 60]), sent(0x80, &[1; 60])].concat();
        for bytes in [huge, two, sent(0x80, b"nothing began"), [sent(0x01, b"a"), sent(0x81, b"b")].concat(), frame(TEXT, b"no mask"), sent(0xC1, b"a"), sent(0x83, b"a"), sent(0x09, b"a"), sent(0x89, &[1; 126])] {
            assert!(Ear::new(&bytes[..], 100).hear().is_err(), "{:?}", &bytes[..8]);
        }
    }

    #[test]
    fn bytes_become_letters() {
        for (bytes, letters) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy"), ("??>>", "Pz8+Pg==")] {
            assert_eq!(base64(bytes.as_bytes()), letters);
        }
    }
}
