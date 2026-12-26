//! MessagePack: the same as JSON, in fewer bytes. Many programs that control OBS speak it.

use serde_json::{Map, Number, Value};

/// Values in values in values: more than anybody needs, and fewer than fill the stack.
const DEEPEST: u32 = 32;

pub fn pack(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    put(value, &mut out);
    out
}

/// Writes how long something is in the shortest of the ways there are: with the first byte alone, if that has room,
/// or in 1, 2 or 4 bytes after `then`.
fn long(n: usize, short: (u8, usize), then: [Option<u8>; 3], out: &mut Vec<u8>) {
    match (n, then) {
        (n, _) if n < short.1 => out.push(short.0 | n as u8),
        (0..=0xFF, [Some(kind), ..]) => out.extend([kind, n as u8]),
        (0..=0xFFFF, [_, Some(kind), _]) => {
            out.push(kind);
            out.extend((n as u16).to_be_bytes());
        }
        (n, [.., kind]) => {
            out.push(kind.unwrap_or(0xC0));
            out.extend((n as u32).to_be_bytes());
        }
    }
}

fn put(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Null => out.push(0xC0),
        Value::Bool(on) => out.push(0xC2 + u8::from(*on)),
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(n @ 0..=0x7F), _) => out.push(n as u8),
            (Some(n), _) if u32::try_from(n).is_ok() => {
                out.push(0xCE);
                out.extend((n as u32).to_be_bytes());
            }
            (Some(n), _) => {
                out.push(0xCF);
                out.extend(n.to_be_bytes());
            }
            (None, Some(n)) => {
                out.push(0xD3);
                out.extend(n.to_be_bytes());
            }
            _ => {
                out.push(0xCB);
                out.extend(n.as_f64().unwrap_or(0.0).to_be_bytes());
            }
        },
        Value::String(text) => {
            long(text.len(), (0xA0, 32), [Some(0xD9), Some(0xDA), Some(0xDB)], out);
            out.extend(text.as_bytes());
        }
        Value::Array(all) => {
            long(all.len(), (0x90, 16), [None, Some(0xDC), Some(0xDD)], out);
            all.iter().for_each(|one| put(one, out));
        }
        Value::Object(all) => {
            long(all.len(), (0x80, 16), [None, Some(0xDE), Some(0xDF)], out);
            for (name, one) in all {
                put(&Value::String(name.clone()), out);
                put(one, out);
            }
        }
    }
}

/// The one value that these bytes are. Nothing if they are something else, or there is more.
pub fn unpack(bytes: &[u8]) -> Option<Value> {
    let mut left = bytes;
    let value = take(&mut left, 0)?;
    left.is_empty().then_some(value)
}

fn number<const N: usize>(left: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = left.split_first_chunk::<N>()?;
    *left = rest;
    Some(*first)
}

fn count(left: &mut &[u8], bytes: u8) -> Option<usize> {
    Some(match bytes {
        1 => usize::from(u8::from_be_bytes(number(left)?)),
        2 => usize::from(u16::from_be_bytes(number(left)?)),
        _ => u32::from_be_bytes(number(left)?) as usize,
    })
}

fn text(left: &mut &[u8], long: usize) -> Option<Value> {
    let (text, rest) = left.split_at_checked(long)?;
    *left = rest;
    Some(Value::String(std::str::from_utf8(text).ok()?.to_owned()))
}

fn list(left: &mut &[u8], long: usize, deep: u32) -> Option<Value> {
    // Each has a byte at least: a number that is too high ends at once.
    (long <= left.len()).then(|| (0..long).map(|_| take(left, deep + 1)).collect::<Option<Vec<_>>>().map(Value::Array))?
}

fn map(left: &mut &[u8], long: usize, deep: u32) -> Option<Value> {
    let mut all = Map::new();
    for _ in 0..long {
        let Value::String(name) = take(left, deep + 1)? else { return None };
        all.insert(name, take(left, deep + 1)?);
    }
    Some(Value::Object(all))
}

fn take(left: &mut &[u8], deep: u32) -> Option<Value> {
    if deep > DEEPEST {
        return None;
    }
    let real = |n: f64| Number::from_f64(n).map(Value::Number);
    let [kind] = number(left)?;
    match kind {
        0..=0x7F => Some(kind.into()),
        0x80..=0x8F => map(left, usize::from(kind & 15), deep),
        0x90..=0x9F => list(left, usize::from(kind & 15), deep),
        0xA0..=0xBF => text(left, usize::from(kind & 31)),
        0xC0 => Some(Value::Null),
        0xC2 | 0xC3 => Some(Value::Bool(kind == 0xC3)),
        0xCA => real(f32::from_be_bytes(number(left)?).into()),
        0xCB => real(f64::from_be_bytes(number(left)?)),
        0xCC => Some(u8::from_be_bytes(number(left)?).into()),
        0xCD => Some(u16::from_be_bytes(number(left)?).into()),
        0xCE => Some(u32::from_be_bytes(number(left)?).into()),
        0xCF => Some(u64::from_be_bytes(number(left)?).into()),
        0xD0 => Some(i8::from_be_bytes(number(left)?).into()),
        0xD1 => Some(i16::from_be_bytes(number(left)?).into()),
        0xD2 => Some(i32::from_be_bytes(number(left)?).into()),
        0xD3 => Some(i64::from_be_bytes(number(left)?).into()),
        0xD9..=0xDB => count(left, 1 << (kind - 0xD9)).and_then(|long| text(left, long)),
        0xDC | 0xDD => count(left, 2 << (kind - 0xDC)).and_then(|long| list(left, long, deep)),
        0xDE | 0xDF => count(left, 2 << (kind - 0xDE)).and_then(|long| map(left, long, deep)),
        0xE0..=0xFF => Some((kind as i8).into()),
        // Raw bytes and additions of others: JSON has none.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_are_packed_as_the_format_says() {
        // From the page of the format: 27 bytes of JSON are 18.
        assert_eq!(pack(&json!({"compact": true, "schema": 0})), b"\x82\xA7compact\xC3\xA6schema\x00");
        for (value, bytes) in [
            (json!(null), &b"\xC0"[..]),
            (json!(127), b"\x7F"),
            (json!(300), b"\xCE\x00\x00\x01\x2C"),
            (json!(-1), b"\xD3\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF"),
            (json!(1.5), b"\xCB\x3F\xF8\x00\x00\x00\x00\x00\x00"),
            (json!(["a", []]), b"\x92\xA1a\x90"),
        ] {
            assert_eq!(pack(&value), bytes, "{value}");
        }
        for (bytes, value) in [(&b"\xFF"[..], json!(-1)), (b"\xD0\x80", json!(-128)), (b"\xCD\x01\x00", json!(256)), (b"\xD9\x01a", json!("a")), (b"\xCA\x3F\xC0\x00\x00", json!(1.5)), (b"\xDC\x00\x01\xC2", json!([false]))] {
            assert_eq!(unpack(bytes), Some(value), "{bytes:?}");
        }
    }

    #[test]
    fn what_was_packed_is_unpacked() {
        let many: Vec<Value> = (0..70_000).map(|n| json!(n)).collect();
        let long = json!({"text": "ä".repeat(40_000), "small": "x".repeat(200), "many": many, "few": vec![1; 20], "big": u64::MAX, "low": i64::MIN, "in": {"in": [null, {"a": -0.25}]}});
        assert_eq!(unpack(&pack(&long)), Some(long));
    }

    #[test]
    fn nonsense_is_nothing() {
        for bytes in [&b""[..], b"\xC1", b"\xC4\x01a", b"\xA5ab", b"\x00\x00", b"\x81\x01\x01", b"\xDD\xFF\xFF\xFF\xFF", b"\xDF\xFF\xFF\xFF\xFF\xA1a", b"\xDB\xFF\xFF\xFF\xFFabc", b"\xA1\xFF", b"\xCB\x7F\xF8\x00\x00\x00\x00\x00\x00"] {
            assert_eq!(unpack(bytes), None, "{bytes:?}");
        }
        assert_eq!(unpack(&[0x91; 1_000_000]), None, "deeper than the stack");
    }
}
