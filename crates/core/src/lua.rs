//! The tables that a script of an overlay pack begins with. They are read as data: nothing is ever run.

use serde_json::{Map, Number, Value};

/// How deep tables may be in each other: one made to break this program would go on for ever.
const DEEPEST: usize = 64;

struct Reader<'a> {
    left: &'a [u8],
}

impl<'a> Reader<'a> {
    /// Leaves out blanks and comments.
    fn skip(&mut self) {
        loop {
            self.left = self.left.trim_ascii_start();
            if !self.left.starts_with(b"--") {
                return;
            }
            let end = self.left.iter().position(|c| *c == b'\n').unwrap_or(self.left.len());
            self.left = &self.left[end..];
        }
    }

    /// Goes past `sign`, if that is what comes next.
    fn takes(&mut self, sign: u8) -> bool {
        self.skip();
        let is = self.left.first() == Some(&sign);
        self.left = &self.left[usize::from(is)..];
        is
    }

    fn while_(&mut self, is: impl Fn(u8) -> bool) -> &'a str {
        self.skip();
        let (word, left) = self.left.split_at(self.left.iter().position(|c| !is(*c)).unwrap_or(self.left.len()));
        self.left = left;
        std::str::from_utf8(word).unwrap_or_default()
    }

    fn name(&mut self) -> &'a str {
        self.while_(|c| c.is_ascii_alphanumeric() || c == b'_')
    }

    /// What is between two of these quotation marks. The first is passed already.
    fn text(&mut self, mark: u8) -> Option<String> {
        let mut out = Vec::new();
        loop {
            let (first, left) = self.left.split_first()?;
            self.left = left;
            match *first {
                c if c == mark => return Some(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let digits = self.left.iter().take(3).take_while(|c| c.is_ascii_digit()).count();
                    if digits > 0 {
                        let (number, left) = self.left.split_at(digits);
                        out.push(std::str::from_utf8(number).ok()?.parse().ok()?);
                        self.left = left;
                        continue;
                    }
                    let (what, left) = self.left.split_first()?;
                    self.left = left;
                    out.push(match what {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        other => *other,
                    });
                }
                c => out.push(c),
            }
        }
    }

    /// Nothing if it is anything else than a table, a text, a number, or yes or no.
    fn value(&mut self, deep: usize) -> Option<Value> {
        self.skip();
        match *self.left.first()? {
            b'{' if deep < DEEPEST => {
                self.left = &self.left[1..];
                self.table(deep + 1)
            }
            mark @ (b'"' | b'\'') => {
                self.left = &self.left[1..];
                self.text(mark).map(Value::String)
            }
            b'-' | b'.' | b'0'..=b'9' => {
                let number = self.while_(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'-'));
                number.parse().ok().map(|n: i64| n.into()).or_else(|| Number::from_f64(number.parse().ok()?).map(Value::Number))
            }
            _ => match self.name() {
                "true" => Some(true.into()),
                "false" => Some(false.into()),
                "nil" => Some(Value::Null),
                _ => None,
            },
        }
    }

    /// One whose keys are the numbers from 1 on is a list.
    fn table(&mut self, deep: usize) -> Option<Value> {
        let (mut list, mut named) = (Vec::new(), Map::new());
        while !self.takes(b'}') {
            let before = self.left;
            let key = if self.takes(b'[') {
                let key = self.value(deep)?;
                (self.takes(b']') && self.takes(b'=')).then_some(key)?
            } else if self.left.first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') && { self.name(); self.takes(b'=') } {
                self.left = before;
                let key = self.name().into();
                self.takes(b'=');
                key
            } else {
                self.left = before;
                (list.len() + 1).into()
            };
            let value = self.value(deep)?;
            match key {
                Value::String(name) => _ = named.insert(name, value),
                key if key.as_u64() == Some(list.len() as u64 + 1) => list.push(value),
                key => _ = named.insert(key.to_string(), value),
            }
            if !self.takes(b',') && !self.takes(b';') && self.left.first() != Some(&b'}') {
                return None;
            }
        }
        Some(if named.is_empty() { list.into() } else { named.into() })
    }
}

/// `NAME = value` over and over, up to the first line that is something else.
pub fn tables(script: &str) -> Map<String, Value> {
    let (mut reader, mut all) = (Reader { left: script.as_bytes() }, Map::new());
    loop {
        let name = match reader.name() {
            "local" => reader.name(),
            name => name,
        };
        if name.is_empty() || !reader.takes(b'=') {
            return all;
        }
        let Some(value) = reader.value(0) else { return all };
        all.insert(name.to_owned(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tables_are_read_up_to_the_code() {
        let script = r#"
            A = { } -- nothing
            local B = { [1] = { ["x"] = -1.5, y = true, }; [2] = nil, "third", 4 }
            C = "one \"two\"\\ \65\
three\n"
            obs = obslua
            D = { 1 }
            os.execute("anything")
        "#;
        assert_eq!(Value::Object(tables(script)), json!({ "A": [], "B": [{ "x": -1.5, "y": true }, null, "third", 4], "C": "one \"two\"\\ A\nthree\n" }));
    }

    #[test]
    fn what_is_broken_ends_it() {
        for broken in ["A = {", "A = { 1 2 }", "A = \"no end", "A = { [1 = 2 }", "A = { f() }", "A = \"\\999\"", "A", "", "= 1", &format!("A = {}", "{".repeat(100_000))] {
            assert!(tables(broken).is_empty(), "{:.40}", broken);
        }
    }
}
