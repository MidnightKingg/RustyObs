//! Installs Umbercast and removes it, without a window. Everything belongs to one user, and nothing needs an
//! administrator.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusty_win::{camera, install, registry, say};

const NAME: &str = "Umbercast";
/// What it was called until version 1.0.0.
const BEFORE: &str = "RustyObs";
const REMOVER: &str = "uninstall.exe";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where everything goes.
#[derive(Clone)]
pub struct Places {
    pub name: &'static str,
    pub folder: PathBuf,
    /// The shortcuts.
    pub menu: PathBuf,
    pub desktop: PathBuf,
    /// What the program itself keeps: scenes, settings and log-ins.
    pub settings: PathBuf,
    /// Its entry among the installed programs.
    pub key: String,
    /// The one with the name before, if it is there. This one replaces it.
    pub before: Option<Box<Places>>,
}

impl Places {
    /// The usual ones, or where Umbercast already is.
    pub fn new() -> Result<Self, String> {
        let known = || -> rusty_win::Result<_> { Ok((install::programs()?, install::menu()?, install::desktop()?, install::settings()?)) };
        let (programs, menu, desktop, settings) = known().map_err(|e| format!("Windows does not say where programs go: {}.", say(&e)))?;
        let named = |name: &'static str| {
            let (link, key) = (format!("{name}.lnk"), install::ENTRY.replace(NAME, name));
            let mut places = Self { name, folder: programs.join(name), menu: menu.join(&link), desktop: desktop.join(&link), settings: settings.join(name), key, before: None };
            let usual = places.folder.clone();
            places.folder = places.entered().unwrap_or_default();
            if !places.taken() {
                places.folder = usual;
            }
            places
        };
        Ok(named(NAME).instead_of(named(BEFORE)))
    }

    /// Takes the place of `before`, if that is there.
    fn instead_of(mut self, before: Self) -> Self {
        if before.taken() {
            if let Some(folder) = before.folder.parent().filter(|_| !self.taken()) {
                self.choose(folder.into());
            }
            self.before = Some(before.into());
        }
        self
    }

    /// All that is ever put into the folder. Only these are deleted again.
    fn files(&self) -> [String; 5] {
        let own = self.name.to_lowercase();
        [format!("{own}_camera.dll"), "LICENSE.txt".into(), "THIRD-PARTY.txt".into(), REMOVER.into(), format!("{own}.exe")]
    }

    fn entered(&self) -> Option<PathBuf> {
        registry::get(&self.key, "InstallLocation").map(PathBuf::from)
    }

    pub fn program(&self) -> PathBuf {
        let [.., program] = self.files();
        self.folder.join(program)
    }

    /// The name of the one that is open, and cannot be replaced.
    fn open(&self) -> Option<&'static str> {
        [Some(self), self.before.as_deref()].into_iter().flatten().find(|one| in_use(&one.program())).map(|one| one.name)
    }

    /// Whether Umbercast is there already.
    pub fn taken(&self) -> bool {
        self.program().is_file() && self.entered().as_ref() == Some(&self.folder)
    }

    /// Chooses a folder. Umbercast always gets one of its own in it, so that what else is there stays apart.
    pub fn choose(&mut self, folder: PathBuf) {
        let own = folder.file_name().is_some_and(|name| name.eq_ignore_ascii_case(self.name));
        self.folder = if own { folder } else { folder.join(self.name) };
    }

    /// Waits until the program has ended, as one does that is about to be replaced.
    pub fn wait(&self, patience: Duration) {
        let until = Instant::now() + patience;
        while self.open().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Installs it, or replaces an older one. `carried`: the setup itself, the program, and its camera.
    pub fn install(&self, carried: &[Vec<u8>; 3], desktop: bool) -> Result<(), String> {
        let cannot = |what: &Path, e: &dyn std::fmt::Display| format!("{} cannot be written: {e}", what.display());
        fs::create_dir_all(&self.folder).map_err(|e| cannot(&self.folder, &e))?;
        if let Some(name) = self.open() {
            return Err(format!("{name} is open. Close it, then try again."));
        }
        let [remover, program, camera] = carried;
        let texts: [&[u8]; 2] = [include_bytes!("../../../LICENSE"), include_bytes!("../../../THIRD-PARTY.txt")];
        for (name, bytes) in self.files().iter().zip([&camera[..], texts[0], texts[1], remover, program]) {
            let file = self.folder.join(name);
            put(&file, bytes).map_err(|e| cannot(&file, &e))?;
        }
        let said = |what: &Path, done: rusty_win::Result<()>| done.map_err(|e| cannot(what, &say(&e)));
        said(&self.menu, install::shortcut(&self.menu, &self.program(), "Streams and records what you show"))?;
        if desktop {
            said(&self.desktop, install::shortcut(&self.desktop, &self.program(), "Streams and records what you show"))?;
        }
        said(Path::new("The entry among the installed apps"), self.enter(carried.iter().map(Vec::len).sum()))?;
        // This one is there and works. If the one before cannot be removed now, it can be among the installed apps.
        _ = self.before.as_ref().map(|before| before.remove(false));
        Ok(())
    }

    /// Tells Windows, so that it is among the installed programs and can be removed there.
    fn enter(&self, size: usize) -> rusty_win::Result<()> {
        let (folder, program, remover) = (self.folder.to_string_lossy(), self.program(), self.folder.join(REMOVER));
        let texts = [
            ("DisplayName", self.name.to_owned()),
            ("DisplayVersion", VERSION.into()),
            ("DisplayIcon", program.to_string_lossy().into()),
            ("Publisher", "MidnightKingg".into()),
            ("URLInfoAbout", env!("CARGO_PKG_REPOSITORY").into()),
            ("InstallLocation", folder.into()),
            ("UninstallString", format!("\"{}\"", remover.display())),
            ("QuietUninstallString", format!("\"{}\" --quiet", remover.display())),
        ];
        texts.iter().try_for_each(|(name, text)| registry::set(&self.key, name, text))?;
        [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", size as u32 / 1024)].iter().try_for_each(|(name, number)| registry::set_number(&self.key, name, *number))
    }

    /// Removes it, and with `settings` also all that it keeps. Returns what other programs still hold on to.
    pub fn remove(&self, settings: bool) -> Result<Vec<PathBuf>, String> {
        if self.entered().as_ref() != Some(&self.folder) {
            return Err(format!("{} is not installed in {}.", self.name, self.folder.display()));
        }
        if in_use(&self.program()) {
            return Err(format!("{} is open. Close it, then try again.", self.name));
        }
        camera::remove_from(&self.folder).map_err(|e| format!("The virtual camera cannot be removed: {}.", say(&e)))?;
        if settings {
            gone(fs::remove_dir_all(&self.settings)).map_err(|e| format!("{} cannot be deleted: {e}", self.settings.display()))?;
        }
        let mut left = Vec::new();
        let files = self.files();
        for name in &files {
            let file = self.folder.join(name);
            for file in [beside(&file, "new"), beside(&file, "old"), file] {
                // The one who started this is in this folder too, and may not have ended yet.
                let until = Instant::now() + Duration::from_secs(if name == REMOVER { 10 } else { 0 });
                while gone(fs::remove_file(&file)).is_err() {
                    if Instant::now() >= until {
                        left.push(file);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        // Only if it is empty: whatever else is there is not from here. A virus protection may still look into it.
        let others = || fs::read_dir(&self.folder).is_ok_and(|mut all| all.any(|file| file.is_ok_and(|file| !files.iter().any(|name| file.file_name() == **name))));
        let until = Instant::now() + Duration::from_secs(5);
        while gone(fs::remove_dir(&self.folder)).is_err() && !others() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        left.extend([&self.menu, &self.desktop].into_iter().filter(|link| gone(fs::remove_file(link)).is_err()).cloned());
        registry::remove(&self.key).map_err(|e| format!("The entry among the installed apps cannot be removed: {}.", say(&e)))?;
        Ok(left)
    }
}

/// What is not there is as good as deleted.
fn gone(deleted: io::Result<()>) -> io::Result<()> {
    deleted.or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

/// Whether a program runs from this file: nobody may write to it then.
fn in_use(file: &Path) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    OpenOptions::new().write(true).open(file).is_err_and(|e| e.raw_os_error() == Some(SHARING_VIOLATION))
}

fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".");
    name.push(ending);
    name.into()
}

/// Writes a file whole or not at all. The one before it may be in use, as the camera is by a video call: it is
/// moved out of the way then, and deleted by the next setup.
fn put(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let (new, old) = (beside(file, "new"), beside(file, "old"));
    fs::write(&new, bytes)?;
    if file.exists() {
        fs::rename(file, &old)?;
    }
    if let Err(e) = fs::rename(&new, file) {
        _ = fs::rename(&old, file);
        return Err(e);
    }
    _ = fs::remove_file(&old);
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Places that are nobody's, and are gone afterwards.
    pub struct Trial(pub Places, PathBuf);

    impl Trial {
        pub fn new() -> Self {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let trial = format!("Umbercast-Setup-Test-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
            let all = std::env::temp_dir().join(&trial);
            fs::create_dir_all(all.join("A menu")).unwrap();
            Self(Self::named(NAME, &all, format!("Software\\{trial}")), all)
        }

        fn named(name: &'static str, all: &Path, key: String) -> Places {
            let link = format!("{name}.lnk");
            Places { name, folder: all.join("Some programs").join(name), menu: all.join("A menu").join(&link), desktop: all.join(link), settings: all.join("Settings"), key, before: None }
        }

        /// One with the name before, in a folder that somebody chose.
        fn before(&self) -> Places {
            let mut places = Self::named(BEFORE, &self.1, self.0.key.clone() + "\\Before");
            places.choose(self.1.join("Chosen"));
            places
        }
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            _ = registry::remove(&self.0.key);
            _ = fs::remove_dir_all(&self.1);
        }
    }

    /// Holds a file as Windows does that of a program that runs. Nothing is started here: a program that puts others
    /// somewhere and runs them is what virus protection looks for.
    fn hold(file: &Path) -> fs::File {
        const SHARE_READ_AND_DELETE: u32 = 1 | 4;
        OpenOptions::new().read(true).share_mode(SHARE_READ_AND_DELETE).open(file).unwrap()
    }

    fn there(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn it_is_installed_replaced_and_removed_without_a_trace() {
        let trial = Trial::new();
        let places = &trial.0;
        assert!(!places.taken());
        places.install(&[b"setup".to_vec(), b"one".to_vec(), b"camera".to_vec()], false).unwrap();
        assert!(places.taken());
        assert_eq!(there(&places.folder), ["LICENSE.txt", "THIRD-PARTY.txt", "umbercast.exe", "umbercast_camera.dll", "uninstall.exe"]);
        assert_eq!([fs::read(places.program()).unwrap(), fs::read(places.folder.join("umbercast_camera.dll")).unwrap(), fs::read(places.folder.join("uninstall.exe")).unwrap()], [&b"one"[..], b"camera", b"setup"]);
        assert!(places.menu.is_file() && !places.desktop.exists());
        let entry = |name| registry::get(&places.key, name).unwrap();
        assert_eq!((entry("DisplayName"), entry("DisplayVersion")), ("Umbercast".into(), VERSION.into()));
        assert_eq!(entry("UninstallString"), format!("\"{}\"", places.folder.join("uninstall.exe").display()));

        places.install(&[b"setup".to_vec(), b"two".to_vec(), b"camera".to_vec()], true).unwrap();
        assert_eq!((fs::read(places.program()).unwrap(), there(&places.folder).len()), (b"two".to_vec(), 5), "nothing of the old one is left");
        assert!(places.desktop.is_file());

        fs::create_dir_all(places.settings.join("scenes")).unwrap();
        assert_eq!(places.remove(false), Ok(vec![]));
        assert!(!places.folder.exists() && !places.menu.exists() && !places.desktop.exists() && !places.taken());
        assert_eq!(registry::get(&places.key, "DisplayName"), None);
        assert!(places.settings.exists(), "nobody asked to delete them");
        places.install(&[vec![], vec![], vec![]], true).unwrap();
        assert_eq!(places.remove(true), Ok(vec![]));
        assert!(!places.settings.exists());
    }

    #[test]
    fn it_replaces_the_one_with_the_name_before() {
        let trial = Trial::new();
        let (before, carried) = (trial.before(), [b"setup".to_vec(), b"new".to_vec(), vec![]]);
        assert!(trial.0.clone().instead_of(before.clone()).before.is_none(), "there is none");
        before.install(&[vec![], b"old".to_vec(), vec![]], true).unwrap();
        assert_eq!(there(&before.folder), ["LICENSE.txt", "THIRD-PARTY.txt", "rustyobs.exe", "rustyobs_camera.dll", "uninstall.exe"]);
        fs::create_dir_all(before.settings.join("scenes")).unwrap();

        let places = trial.0.clone().instead_of(before.clone());
        assert_eq!(places.folder, before.folder.with_file_name("Umbercast"), "beside it");
        let runs = hold(&before.program());
        assert_eq!(places.install(&carried, false), Err("RustyObs is open. Close it, then try again.".into()));
        assert!(before.taken() && !places.taken());
        drop(runs);
        places.install(&carried, true).unwrap();
        assert!(places.taken() && places.menu.is_file() && places.desktop.is_file());
        assert!(!before.folder.exists() && !before.menu.exists() && !before.desktop.exists() && before.entered().is_none());
        assert!(before.settings.join("scenes").exists(), "the program takes them over");
        assert_eq!(places.remove(false), Ok(vec![]));
    }

    #[test]
    fn a_folder_that_somebody_looks_into_for_a_moment_is_removed_too() {
        let trial = Trial::new();
        trial.0.install(&[vec![], vec![], vec![]], false).unwrap();
        // As a virus protection does.
        const A_FOLDER: u32 = 0x0200_0000;
        let looks = OpenOptions::new().read(true).share_mode(3).custom_flags(A_FOLDER).open(&trial.0.folder).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(looks);
        });
        assert_eq!(trial.0.remove(true), Ok(vec![]));
        assert!(!trial.0.folder.exists());
    }

    #[test]
    fn what_others_put_into_the_folder_stays() {
        let trial = Trial::new();
        trial.0.install(&[vec![], vec![], vec![]], false).unwrap();
        let own = trial.0.folder.join("my recording.mkv");
        fs::write(&own, "film").unwrap();
        assert_eq!(trial.0.remove(true), Ok(vec![]));
        assert_eq!(there(&trial.0.folder), ["my recording.mkv"]);
    }

    #[test]
    fn a_program_that_runs_is_neither_replaced_nor_removed() {
        let trial = Trial::new();
        let (places, carried) = (&trial.0, [vec![], b"program".to_vec(), vec![]]);
        places.install(&carried, false).unwrap();
        let runs = hold(&places.program());
        let open = "Umbercast is open. Close it, then try again.";
        assert_eq!((places.install(&carried, false), places.remove(true)), (Err(open.into()), Err(open.into())));
        assert_eq!(there(&places.folder).len(), 5);
        drop(runs);
        assert_eq!(places.remove(false), Ok(vec![]));
    }

    #[test]
    fn a_camera_that_is_in_use_is_replaced() {
        let trial = Trial::new();
        let places = &trial.0;
        places.install(&[vec![], vec![], b"old".to_vec()], false).unwrap();
        let camera = places.folder.join("umbercast_camera.dll");
        let _call = hold(&camera);
        places.install(&[vec![], vec![], b"new".to_vec()], false).unwrap();
        assert_eq!(fs::read(&camera).unwrap(), b"new");
    }

    #[test]
    fn it_is_only_removed_from_where_it_was_installed() {
        let trial = Trial::new();
        trial.0.install(&[vec![], vec![], vec![]], false).unwrap();
        let mut other = trial.0.clone();
        other.folder = trial.0.folder.with_file_name("Built by myself");
        fs::create_dir_all(&other.folder).unwrap();
        fs::write(other.program(), "mine").unwrap();
        assert_eq!(other.remove(true), Err(format!("Umbercast is not installed in {}.", other.folder.display())));
        assert!(other.program().is_file() && trial.0.taken() && trial.0.menu.is_file());
    }

    #[test]
    fn it_always_has_a_folder_of_its_own() {
        let trial = Trial::new();
        let mut places = trial.0.clone();
        places.choose("D:\\".into());
        assert_eq!(places.folder, Path::new("D:\\Umbercast"));
        places.choose("D:\\Programs\\umbercast".into());
        assert_eq!(places.folder, Path::new("D:\\Programs\\umbercast"));
        places.choose("D:\\Programs".into());
        assert_eq!(places.folder, Path::new("D:\\Programs\\Umbercast"));
    }
}
