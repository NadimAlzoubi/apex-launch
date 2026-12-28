//! `clean`: delete temporary files and caches that programs recreate.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, process, walk};
use crate::os;

/// Younger temporary files may belong to a running installer.
const MIN_AGE: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Temp,
    WindowsTemp,
    UpdateCache,
    Chrome,
    Edge,
    Brave,
    Firefox,
}

impl Target {
    const ALL: [Self; 7] = [
        Self::Temp,
        Self::WindowsTemp,
        Self::UpdateCache,
        Self::Chrome,
        Self::Edge,
        Self::Brave,
        Self::Firefox,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Self::Temp => "temp",
            Self::WindowsTemp => "windows-temp",
            Self::UpdateCache => "update-cache",
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Brave => "brave",
            Self::Firefox => "firefox",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.word() == word)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Temp => "your temporary files",
            Self::WindowsTemp => "Windows temporary files",
            Self::UpdateCache => "downloaded Windows updates",
            Self::Chrome => "Chrome cache",
            Self::Edge => "Edge cache",
            Self::Brave => "Brave cache",
            Self::Firefox => "Firefox cache",
        }
    }

    pub fn warning(self) -> &'static str {
        match self {
            Self::Temp | Self::WindowsTemp => {
                "Only files older than one day. They do not go to the Recycle Bin."
            }
            Self::UpdateCache => "Windows downloads pending updates again. Not undoable.",
            _ => "Passwords, history and tabs stay. Pages load slower the first time.",
        }
    }

    fn is_temp(self) -> bool {
        matches!(self, Self::Temp | Self::WindowsTemp)
    }

    fn browser(self) -> Option<&'static str> {
        match self {
            Self::Chrome => Some("chrome.exe"),
            Self::Edge => Some("msedge.exe"),
            Self::Brave => Some("brave.exe"),
            Self::Firefox => Some("firefox.exe"),
            _ => None,
        }
    }

    fn min_age(self) -> Duration {
        if self.is_temp() { MIN_AGE } else { Duration::ZERO }
    }

    /// The folders whose contents go. Only fixed places, never user input.
    fn folders(self) -> Vec<PathBuf> {
        let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return Vec::new() };
        let chromium = |data: &str| chromium_caches(&local.join(data));
        let found = match self {
            // Not %TEMP%, which could point anywhere.
            Self::Temp => vec![local.join("Temp")],
            Self::WindowsTemp => vec![os::windows_folder().join("Temp")],
            Self::UpdateCache => vec![os::windows_folder().join(r"SoftwareDistribution\Download")],
            Self::Chrome => chromium(r"Google\Chrome\User Data"),
            Self::Edge => chromium(r"Microsoft\Edge\User Data"),
            Self::Brave => chromium(r"BraveSoftware\Brave-Browser\User Data"),
            Self::Firefox => walk::entries(&local.join(r"Mozilla\Firefox\Profiles"))
                .filter(|(_, is_dir)| *is_dir)
                .map(|(profile, _)| profile.path().join("cache2"))
                .collect(),
        };
        found.into_iter().filter(|f| f.is_dir()).collect()
    }
}

fn chromium_caches(data: &Path) -> Vec<PathBuf> {
    walk::entries(data)
        .filter(|(entry, is_dir)| {
            let name = entry.file_name().to_string_lossy().into_owned();
            *is_dir && (name == "Default" || name.starts_with("Profile "))
        })
        .flat_map(|(profile, _)| ["Cache", "Code Cache", "GPUCache"].map(|c| profile.path().join(c)))
        .collect()
}

fn is_old(modified: std::io::Result<SystemTime>, min_age: Duration) -> bool {
    // A time in the future gives an error: leave such files alone.
    min_age.is_zero() || modified.is_ok_and(|m| m.elapsed().is_ok_and(|age| age >= min_age))
}

fn measure(folder: &Path, min_age: Duration, cancelled: &dyn Fn() -> bool) -> u64 {
    let mut total = 0;
    walk::files(folder, false, cancelled, &mut |_, metadata| {
        if is_old(metadata.modified(), min_age) {
            total += metadata.len();
        }
    });
    total
}

/// Delete old files below `folder` and the subfolders this leaves empty.
/// Whatever is in use stays. Returns the bytes freed and the files kept.
fn delete_contents(folder: &Path, min_age: Duration) -> (u64, usize) {
    let (mut freed, mut kept) = (0, 0);
    for (entry, is_dir) in walk::entries(folder) {
        let Ok(metadata) = entry.metadata() else { continue };
        if is_dir {
            let inside = delete_contents(&entry.path(), min_age);
            freed += inside.0;
            kept += inside.1;
            if is_old(metadata.modified(), min_age) {
                // Fails when something is still inside, as it should.
                let _ = std::fs::remove_dir(entry.path());
            }
        } else if is_old(metadata.modified(), min_age) {
            match std::fs::remove_file(entry.path()) {
                Ok(()) => freed += metadata.len(),
                Err(_) => kept += 1,
            }
        }
    }
    (freed, kept)
}

fn running_browser(target: Target) -> bool {
    target.browser().is_some_and(|b| process::names().values().any(|n| n.eq_ignore_ascii_case(b)))
}

pub fn run(target: Target) -> Outcome {
    if running_browser(target) {
        return Err(Failure::new(format!("Close the browser first, then clean the {}", target.name())));
    }
    if matches!(target, Target::WindowsTemp | Target::UpdateCache) && !os::is_elevated() {
        return Err(Failure::windows(target.name(), 5));
    }
    let (mut freed, mut kept) = (0, 0);
    for folder in target.folders() {
        let done = delete_contents(&folder, target.min_age());
        freed += done.0;
        kept += done.1;
    }
    let note = if kept > 0 { format!(", {kept} files in use stayed") } else { String::new() };
    Ok(Done::new(format!("Freed {}{note}", os::size(freed))))
}

pub fn clean(ask: &Ask) -> Output {
    let wanted = ask.query.to_lowercase();
    let targets = Target::ALL.into_iter().filter(|t| match wanted.as_str() {
        "" => true,
        "temp" | "tmp" => t.is_temp(),
        "cache" => !t.is_temp(),
        other => t.word().contains(other),
    });
    let targets: Vec<(Target, Vec<PathBuf>)> =
        targets.map(|t| (t, t.folders())).filter(|(_, folders)| !folders.is_empty()).collect();
    if targets.is_empty() {
        return Output::hint("clean temp", "Or: clean cache, clean chrome, clean update");
    }
    let mut rows: Vec<Row> = targets.iter().map(|(t, _)| Row::new(title(*t), "Measuring…")).collect();
    let mut total = 0;
    (ask.report)(Output::rows(rows.clone()));
    for ((target, folders), row) in targets.iter().zip(0..) {
        let size: u64 = folders.iter().map(|f| measure(f, target.min_age(), &ask.cancelled)).sum();
        if (ask.cancelled)() {
            break;
        }
        total += size;
        rows[row] = result(*target, size, &folders[0]);
        (ask.report)(Output::rows(rows.clone()).status(format!("{} can be freed", os::size(total))));
    }
    Output::rows(rows).status(format!("{} can be freed", os::size(total)))
}

fn title(target: Target) -> String {
    let name = target.name();
    name[..1].to_uppercase() + &name[1..]
}

fn result(target: Target, size: u64, folder: &Path) -> Row {
    let mut detail = os::size(size);
    if running_browser(target) {
        detail.push_str(" · close the browser first");
    } else if matches!(target, Target::WindowsTemp | Target::UpdateCache) {
        detail.push_str(" · asks for administrator rights");
    }
    let folder = Effect::Open(folder.to_string_lossy().into_owned());
    let row = Row::new(title(target), detail);
    if size == 0 {
        return row.enter("Open folder", folder);
    }
    row.enter("Clean", Effect::Do(Task::Clean { target, size })).more("Open folder", folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn age(path: &Path, hours: u64) {
        let time = SystemTime::now() - Duration::from_secs(hours * 3600);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn only_old_files_go() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("sub/old.tmp"), dir.path().join("sub/new.tmp"));
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        for path in [&old, &new] {
            std::fs::write(path, "12345").unwrap();
        }
        age(&old, 30);
        assert_eq!(measure(dir.path(), MIN_AGE, &|| false), 5);
        assert_eq!(delete_contents(dir.path(), MIN_AGE), (5, 0));
        assert!(!old.exists() && new.exists());
        assert_eq!(delete_contents(dir.path(), Duration::ZERO), (5, 0));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(dir.path().exists(), "the folder itself stays");
    }

    #[test]
    fn files_in_use_and_links_stay() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (used, treasure) = (dir.path().join("used"), outside.path().join("treasure"));
        std::fs::write(&used, "x").unwrap();
        std::fs::write(&treasure, "x").unwrap();
        // A junction, which needs no special rights.
        let link = dir.path().join("link");
        let made = std::process::Command::new(os::system_program("cmd.exe"))
            .args(["/c", "mklink", "/J"])
            .args([&link, outside.path()])
            .output()
            .unwrap();
        assert!(made.status.success());
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&used).unwrap();
        assert_eq!(delete_contents(dir.path(), Duration::ZERO), (0, 1));
        assert!(treasure.exists(), "links must not be followed");
        drop(held);
        std::fs::remove_dir(link).unwrap();
    }

    #[test]
    fn targets_are_fixed_places() {
        for target in Target::ALL {
            assert_eq!(Target::from_word(target.word()), Some(target));
            for folder in target.folders() {
                assert!(folder.is_absolute() && folder.components().count() >= 3, "{folder:?}");
            }
        }
    }
}
