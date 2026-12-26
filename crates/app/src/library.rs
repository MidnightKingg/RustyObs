//! Profiles and scene collections: a file with a name for each.

use std::fs;
use std::path::{Path, PathBuf};

/// What a collection or a profile is called until there is another one.
pub const FIRST: &str = "Untitled";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shelf {
    Scenes,
    Profiles,
}

impl Shelf {
    /// What one is called in the window.
    pub fn one(self) -> &'static str {
        match self {
            Self::Scenes => "Scene Collection",
            Self::Profiles => "Profile",
        }
    }

    pub fn folder(self, home: &Path) -> PathBuf {
        home.join(match self {
            Self::Scenes => "scenes",
            Self::Profiles => "profiles",
        })
    }

    pub fn file(self, home: &Path, name: &str) -> PathBuf {
        // Not `with_extension`: a name may have a dot in it.
        self.folder(home).join(format!("{name}.json"))
    }

    /// Those there are, by the alphabet, and `current` even if it was never saved.
    pub fn names(self, home: &Path, current: &str) -> Vec<String> {
        let files = fs::read_dir(self.folder(home)).into_iter().flatten().flatten();
        let mut names: Vec<String> = files.filter_map(|f| f.file_name().to_str()?.strip_suffix(".json").map(str::to_owned)).collect();
        // One that was damaged is kept beside them.
        names.retain(|n| !n.contains(".damaged ") && clean(n).as_deref() == Some(n));
        if !names.iter().any(|n| same(n, current)) {
            names.push(current.to_owned());
        }
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// `name`, or with a number if there is one already. That may be `current`, which was perhaps never saved.
    pub fn free(self, home: &Path, name: &str, current: &str) -> String {
        let numbered = (2..).map(|n| format!("{name} {n}"));
        let there = self.names(home, current);
        std::iter::once(name.to_owned()).chain(numbered).find(|n| !self.file(home, n).exists() && !there.iter().any(|t| same(n, t))).expect("numbers do not end")
    }
}

/// Windows takes names for the same that differ only in capitals.
pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// `name` as Windows takes it for a file, or nothing if nothing is left of it.
pub fn clean(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).take(80).collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    // Windows takes these for devices, whatever comes after a dot.
    let first = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let device = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL") || first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.ends_with(|c: char| c.is_ascii_digit());
    (!name.is_empty() && !device).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_what_windows_takes() {
        assert_eq!(clean(" My: Show/2 ").as_deref(), Some("My Show2"));
        assert_eq!(clean("..\\..\\evil").as_deref(), Some("....evil"));
        assert_eq!(clean("Version 1.2").as_deref(), Some("Version 1.2"));
        for none in ["", " . ", "con", "NUL.txt", "com1", "???"] {
            assert_eq!(clean(none), None, "{none:?}");
        }
    }

    #[test]
    fn they_are_listed_by_the_alphabet() {
        let home = std::env::temp_dir().join(format!("umbercast-library-{}", std::process::id()));
        assert_eq!(Shelf::Scenes.names(&home, FIRST), [FIRST]);
        fs::create_dir_all(Shelf::Scenes.folder(&home)).unwrap();
        for name in ["zebra", "Apple 1.5", "Untitled.damaged 2026-01-01 10-00-00"] {
            fs::write(Shelf::Scenes.file(&home, name), "{}").unwrap();
        }
        assert_eq!(Shelf::Scenes.names(&home, "untitled"), ["Apple 1.5", "untitled", "zebra"]);
        assert_eq!((Shelf::Scenes.free(&home, "Zebra", "x"), Shelf::Scenes.free(&home, "new", "x")), ("Zebra 2".into(), "new".into()));
        assert_eq!(Shelf::Scenes.free(&home, "New", "new"), "New 2");
        fs::remove_dir_all(home).unwrap();
    }
}
