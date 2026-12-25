//! AMF0, the notation RTMP writes its commands in.

#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Text(String),
    Object(Vec<(String, Value)>),
    Null,
}

impl Value {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// What an object has under `name`, as text.
    pub fn get(&self, name: &str) -> Option<&str> {
        let Self::Object(pairs) = self else { return None };
        pairs.iter().find(|(n, _)| n == name).and_then(|(_, v)| if let Self::Text(t) = v { Some(t.as_str()) } else { None })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Number(n) => {
                out.push(0);
                out.extend(n.to_be_bytes());
            }
            Self::Bool(on) => out.extend([1, u8::from(*on)]),
            Self::Text(text) => {
                out.push(2);
                name(out, text);
            }
            Self::Object(pairs) => {
                out.push(3);
                for (key, value) in pairs {
                    name(out, key);
                    value.write(out);
                }
                out.extend([0, 0, 9]);
            }
            Self::Null => out.push(5),
        }
    }
}

fn name(out: &mut Vec<u8>, text: &str) {
    // shortcut: 65535 bytes at most, nothing RustyObs sends is near that.
    let text = &text.as_bytes()[..text.len().min(u16::MAX.into())];
    out.extend((text.len() as u16).to_be_bytes());
    out.extend(text);
}

pub fn write_all(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    values.iter().for_each(|v| v.write(&mut out));
    out
}

/// The values in `data`, up to the first that is not understood.
pub fn read_all(mut data: &[u8]) -> Vec<Value> {
    let mut out = Vec::new();
    while let Some(value) = read(&mut data, 0) {
        out.push(value);
    }
    out
}

fn take<'a>(data: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (first, rest) = data.split_at_checked(count)?;
    *data = rest;
    Some(first)
}

fn read_name(data: &mut &[u8]) -> Option<String> {
    let long = u16::from_be_bytes(take(data, 2)?.try_into().ok()?);
    Some(String::from_utf8_lossy(take(data, long.into())?).into_owned())
}

fn read(data: &mut &[u8], depth: u8) -> Option<Value> {
    // A server could send objects in objects without end.
    if depth > 16 {
        return None;
    }
    Some(match take(data, 1)?[0] {
        0 => Value::Number(f64::from_be_bytes(take(data, 8)?.try_into().ok()?)),
        1 => Value::Bool(take(data, 1)?[0] != 0),
        2 => Value::Text(read_name(data)?),
        kind @ (3 | 8) => {
            if kind == 8 {
                take(data, 4)?;
            }
            let mut pairs = Vec::new();
            loop {
                let key = read_name(data)?;
                if key.is_empty() && data.first() == Some(&9) {
                    take(data, 1)?;
                    break Value::Object(pairs);
                }
                pairs.push((key, read(data, depth + 1)?));
            }
        }
        5 | 6 => Value::Null,
        12 => {
            let long = u32::from_be_bytes(take(data, 4)?.try_into().ok()?);
            Value::Text(String::from_utf8_lossy(take(data, long as usize)?).into_owned())
        }
        _ => return None,
    })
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
    fn what_is_cut_short_or_endless_ends() {
        let whole = write_all(&[Value::text("abc"), Value::Object(vec![("a".into(), Value::Number(1.0))])]);
        for cut in 0..whole.len() {
            assert!(read_all(&whole[..cut]).len() < 2);
        }
        let endless = [3u8, 0, 1, b'a'].repeat(50_000);
        assert!(read_all(&endless).is_empty());
    }
}
