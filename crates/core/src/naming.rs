//! What files are called: a pattern with the time in it.

/// A moment by the clock on the wall.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Date {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// What a new user's files are called.
pub const USUAL: &str = "%CCYY-%MM-%DD %hh-%mm-%ss";

/// What stands for something in a pattern, and what for.
pub const PARTS: [(&str, &str); 12] = [
    ("%CCYY", "Year, four digits"),
    ("%YY", "Year, two digits"),
    ("%MM", "Month"),
    ("%DD", "Day"),
    ("%hh", "Hour, 24-hour clock"),
    ("%II", "Hour, 12-hour clock"),
    ("%p", "AM or PM"),
    ("%mm", "Minute"),
    ("%ss", "Second"),
    ("%FPS", "Frames per second"),
    ("%RES", "Size of the canvas"),
    ("%%", "The percent sign"),
];

/// The name of a file by `pattern`, without its ending. What Windows allows in no name becomes a `_`.
pub fn file_name(pattern: &str, date: Date, fps: u32, (w, h): (u32, u32)) -> String {
    let value = |part: &str| match part {
        "%CCYY" => format!("{:04}", date.year),
        "%YY" => format!("{:02}", date.year % 100),
        "%MM" => format!("{:02}", date.month),
        "%DD" => format!("{:02}", date.day),
        "%hh" => format!("{:02}", date.hour),
        "%II" => format!("{:02}", (date.hour + 11) % 12 + 1),
        "%p" => if date.hour < 12 { "AM" } else { "PM" }.into(),
        "%mm" => format!("{:02}", date.minute),
        "%ss" => format!("{:02}", date.second),
        "%FPS" => fps.to_string(),
        "%RES" => format!("{w}x{h}"),
        _ => "%".into(),
    };
    let (mut out, mut rest) = (String::new(), pattern);
    while let Some(first) = rest.chars().next() {
        if let Some((part, _)) = PARTS.iter().find(|(part, _)| rest.starts_with(part)) {
            out += &value(part);
            rest = &rest[part.len()..];
        } else {
            out.push(if first.is_control() || r#"<>:"/\|?*"#.contains(first) { '_' } else { first });
            rest = &rest[first.len_utf8()..];
        }
    }
    // Windows leaves dots and spaces at the end away, and the name has to leave room for the folder.
    let out = out[..out.floor_char_boundary(150)].trim().trim_end_matches('.').trim_end();
    // These are devices, whatever comes after them.
    let stem = out.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit());
    if out.is_empty() || device { format!("Recording {out}").trim_end().into() } else { out.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_becomes_a_name_that_windows_takes() {
        let date = Date { year: 2026, month: 1, day: 2, hour: 0, minute: 4, second: 5 };
        let name = |pattern: &str| file_name(pattern, date, 60, (1920, 1080));
        assert_eq!(name(USUAL), "2026-01-02 00-04-05");
        assert_eq!(name("%YY%MM%DD %II.%mm %p, %RES at %FPS, 100%% %x"), "260102 12.04 AM, 1920x1080 at 60, 100% %x");
        assert_eq!(name(r"..\..\evil: %hh/%mm?"), ".._.._evil_ 00_04_", "it stays in its folder");
        assert_eq!([name(" "), name("con"), name("COM1.old"), name("Console. ")], ["Recording", "Recording con", "Recording COM1.old", "Console"]);
        assert!(name(&"ä".repeat(500)).len() <= 150);
        assert_eq!(PARTS.iter().filter(|(part, _)| name(part).contains('%')).count(), 1, "each part is known");
    }
}
