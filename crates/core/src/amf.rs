//! AMF0, the notation RTMP writes its commands in.

use std::io::{self, ErrorKind, Read};

#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Text(String),
    Object(Vec<(String, Value)>),
    /// Written only.
    List(Vec<Value>),
    Null,
}

// The byte that says what follows.
const NUMBER: u8 = 0;
const BOOL: u8 = 1;
const TEXT: u8 = 2;
const OBJECT: u8 = 3;
const NULL: u8 = 5;
const UNDEFINED: u8 = 6;
/// An object that says first how long it is, which need not be true.
const COUNTED: u8 = 8;
const END: u8 = 9;
const LIST: u8 = 10;
const DATE: u8 = 11;
const LONG_TEXT: u8 = 12;

/// How deep objects are in each other at most: a server could send them without end.
const DEEPEST: u8 = 16;

impl Value {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// What an object has under `name`, as text.
    pub fn get(&self, name: &str) -> Option<&str> {
        match self {
            Self::Object(pairs) => pairs.iter().find_map(|pair| match pair {
                (key, Self::Text(text)) if key == name => Some(text.as_str()),
                _ => None,
            }),
            _ => None,
        }
    }

    fn append(&self, out: &mut Vec<u8>) {
        match self {
            Self::Null => out.push(NULL),
            Self::Bool(yes) => out.extend([BOOL, (*yes).into()]),
            Self::Number(number) => {
                out.push(NUMBER);
                out.extend_from_slice(&number.to_be_bytes());
            }
            Self::Text(text) => {
                out.push(TEXT);
                append_text(text, out);
            }
            Self::List(values) => {
                out.push(LIST);
                out.extend_from_slice(&(values.len() as u32).to_be_bytes());
                values.iter().for_each(|value| value.append(out));
            }
            Self::Object(pairs) => {
                out.push(OBJECT);
                pairs.iter().for_each(|(key, value)| {
                    append_text(key, out);
                    value.append(out);
                });
                append_text("", out);
                out.push(END);
            }
        }
    }

    fn read(from: &mut &[u8], depth: u8) -> io::Result<Self> {
        let [kind] = bytes(from)?;
        Ok(match kind {
            NUMBER => Self::Number(f64::from_be_bytes(bytes(from)?)),
            BOOL => Self::Bool(bytes(from)? != [0]),
            TEXT => Self::Text(short_text(from)?),
            LONG_TEXT => {
                let long = u32::from_be_bytes(bytes(from)?);
                Self::Text(text(from, long)?)
            }
            NULL | UNDEFINED => Self::Null,
            // Nothing here needs these two, but what comes after them.
            DATE => {
                bytes::<10>(from)?;
                Self::Null
            }
            LIST if depth < DEEPEST => {
                for _ in 0..u32::from_be_bytes(bytes(from)?) {
                    Self::read(from, depth + 1)?;
                }
                Self::Null
            }
            OBJECT | COUNTED if depth < DEEPEST => {
                if kind == COUNTED {
                    bytes::<4>(from)?;
                }
                let mut pairs = Vec::new();
                // It ends with a name of no letters and a mark.
                while !from.starts_with(&[0, 0, END]) {
                    pairs.push((short_text(from)?, Self::read(from, depth + 1)?));
                }
                bytes::<3>(from)?;
                Self::Object(pairs)
            }
            _ => return Err(ErrorKind::Unsupported.into()),
        })
    }
}

fn append_text(text: &str, out: &mut Vec<u8>) {
    // shortcut: cut off after 65535 bytes. Write a `LONG_TEXT` once something that long is sent.
    let long = u16::try_from(text.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&long.to_be_bytes());
    out.extend_from_slice(&text.as_bytes()[..long.into()]);
}

fn bytes<const N: usize>(from: &mut &[u8]) -> io::Result<[u8; N]> {
    let mut some = [0; N];
    from.read_exact(&mut some)?;
    Ok(some)
}

fn text(from: &mut &[u8], long: u32) -> io::Result<String> {
    let mut letters = Vec::new();
    if from.take(long.into()).read_to_end(&mut letters)? < long as usize {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(String::from_utf8_lossy(&letters).into_owned())
}

fn short_text(from: &mut &[u8]) -> io::Result<String> {
    let long = u16::from_be_bytes(bytes(from)?);
    text(from, long.into())
}

pub fn write_all(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    values.iter().for_each(|value| value.append(&mut out));
    out
}

/// The values in `data`, up to the first that is not understood.
pub fn read_all(mut data: &[u8]) -> Vec<Value> {
    let mut values = Vec::new();
    while let Ok(value) = Value::read(&mut data, 0) {
        values.push(value);
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_again() {
        let values = vec![
            Value::text("connect"),
            Value::Number(1.0),
            Value::Object(vec![("app".into(), Value::text("live")), ("ok".into(), Value::Bool(true)), ("none".into(), Value::Null)]),
        ];
        assert_eq!(read_all(&write_all(&values)), values);
        assert_eq!(values[2].get("app"), Some("live"));
    }

    #[test]
    fn what_is_not_needed_is_passed_over() {
        let date = [&[DATE][..], &[0; 10]].concat();
        let list = [&[LIST, 0, 0, 0, 2][..], &date, &[NULL]].concat();
        let info = [&[OBJECT, 0, 1, b'd'][..], &date, &[0, 1, b'l'], &list, &[0, 4], b"code", &write_all(&[Value::text("ok")]), &[0, 0, END]].concat();
        assert_eq!(read_all(&info)[0].get("code"), Some("ok"));
    }

    #[test]
    fn what_is_cut_short_or_endless_ends() {
        let whole = write_all(&[Value::text("abc"), Value::Object(vec![("a".into(), Value::Number(1.0))])]);
        for cut in 0..whole.len() {
            assert!(read_all(&whole[..cut]).len() < 2);
        }
        let endless = [3u8, 0, 1, b'a'].repeat(50_000);
        assert!(read_all(&endless).is_empty());
    }
}
