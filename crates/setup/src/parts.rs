//! What a setup carries: the program and its camera stand in its file behind the setup itself, one after the
//! other. `build.bat` puts them there. A setup that carries nothing is the one that removes Umbercast.

/// Where the program at the beginning of `file` ends, as its own head says. Nothing if it is cut off.
fn end(file: &[u8]) -> Option<usize> {
    let number = |at: usize, long: usize| Some(file.get(at..at + long)?.iter().rev().fold(0usize, |all, byte| all << 8 | usize::from(*byte)));
    let head = number(0x3C, 4)?;
    if file.get(head..head + 4)? != b"PE\0\0" {
        return None;
    }
    let (sections, first) = (number(head + 6, 2)?, head + 24 + number(head + 20, 2)?);
    let ends = (0..sections).map(|n| first + 40 * n).map(|section| Some(number(section + 16, 4)? + number(section + 20, 4)?));
    ends.collect::<Option<Vec<_>>>()?.into_iter().max().filter(|end| (1..=file.len()).contains(end))
}

/// The setup itself, and after it what it carries. What comes behind that, such as a signature, is left out.
pub fn split(mut file: &[u8]) -> Option<Vec<&[u8]>> {
    let mut parts = Vec::new();
    while file.starts_with(b"MZ") {
        let (part, rest) = file.split_at(end(file)?);
        parts.push(part);
        file = rest;
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_put_together_comes_apart_again() {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        // They are signed by Microsoft behind their end.
        let whole = ["where.exe", "version.dll"].map(|name| std::fs::read(system.join(name)).unwrap());
        let [program, library] = whole.each_ref().map(|file| &file[..end(file).unwrap()]);
        let setup = [program, library, program].concat();
        assert!(split(&setup).unwrap() == [program, library, program]);
        assert!(split(&[&setup[..], b"\0\0signature"].concat()).unwrap().len() == 3);
        assert!(split(program).unwrap() == [program]);
        for cut in [1, 100, program.len() / 2, program.len() - 1] {
            assert!(split(&setup[..setup.len() - cut]).is_none_or(|parts| parts.len() != 3), "{cut} bytes are missing");
        }
        assert_eq!(split(b"MZ"), None);
        assert_eq!(split(b"something else"), Some(vec![]));
    }
}
