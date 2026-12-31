//! `startup`: what starts with Windows. Entries are switched off the way Task
//! Manager does it, so they can be switched on again there or here.

use std::path::{Path, PathBuf};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone};
use crate::os::{self, Hive, Key};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    CommonFolder,
}

impl Place {
    const ALL: [Self; 5] =
        [Self::UserRun, Self::MachineRun, Self::MachineRun32, Self::UserFolder, Self::CommonFolder];

    pub fn word(self) -> &'static str {
        match self {
            Self::UserRun => "user-run",
            Self::MachineRun => "machine-run",
            Self::MachineRun32 => "machine-run32",
            Self::UserFolder => "user-folder",
            Self::CommonFolder => "common-folder",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::UserRun | Self::UserFolder => "you",
            _ => "all users",
        }
    }

    /// Where Windows notes that an entry is switched off.
    fn approval(self) -> (Hive, String) {
        let (hive, key) = match self {
            Self::UserRun => (Hive::User, "Run"),
            Self::MachineRun => (Hive::Machine, "Run"),
            Self::MachineRun32 => (Hive::Machine, "Run32"),
            Self::UserFolder => (Hive::User, "StartupFolder"),
            Self::CommonFolder => (Hive::Machine, "StartupFolder"),
        };
        (hive, format!(r"{APPROVED}\{key}"))
    }

    fn folder(self) -> Option<PathBuf> {
        let base = match self {
            Self::UserFolder => std::env::var_os("APPDATA"),
            Self::CommonFolder => std::env::var_os("ProgramData"),
            _ => None,
        }?;
        Some(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    }

    fn entries(self) -> Vec<Entry> {
        let hive = match self {
            Self::UserRun => Hive::User,
            Self::MachineRun => Hive::Machine,
            Self::MachineRun32 => Hive::Machine32,
            Self::UserFolder | Self::CommonFolder => {
                let files =
                    self.folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten();
                return files
                    .filter(|f| !f.file_name().eq_ignore_ascii_case("desktop.ini"))
                    .map(|f| Entry {
                        place: self,
                        name: f.file_name().to_string_lossy().into_owned(),
                        command: f.path().to_string_lossy().into_owned(),
                    })
                    .collect();
            }
        };
        let values = Key::open(hive, RUN).map(|k| k.values()).unwrap_or_default();
        values
            .into_iter()
            .filter_map(|v| Some(Entry { place: self, command: v.text()?, name: v.name }))
            .filter(|e| !e.name.is_empty() && !e.command.trim().is_empty())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub place: Place,
    pub name: String,
    pub command: String,
}

impl Entry {
    /// An entry that exists right now.
    pub fn find(place: &str, name: &str) -> Option<Self> {
        let place = Place::ALL.into_iter().find(|p| p.word() == place)?;
        place.entries().into_iter().find(|e| e.name == name)
    }

    fn is_enabled(&self) -> bool {
        let (hive, key) = self.place.approval();
        // An odd first byte means "disabled"; no value means "enabled".
        let value = Key::open(hive, &key).and_then(|k| k.value(&self.name));
        value.and_then(|v| v.data.first().copied()).is_none_or(|b| b & 1 == 0)
    }

    fn program(&self) -> PathBuf {
        program(&os::expand_variables(&self.command, |n| std::env::var(n).ok()))
    }
}

/// The program at the start of a command line. Unquoted paths with spaces are
/// read as Windows does: the shortest part that is a file.
fn program(command: &str) -> PathBuf {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split('"').next().unwrap_or_default().into();
    }
    let ends = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]);
    for end in ends {
        for path in [PathBuf::from(&command[..end]), PathBuf::from(format!("{}.exe", &command[..end]))] {
            if path.is_file() {
                return path;
            }
        }
    }
    command.split(' ').next().unwrap_or_default().into()
}

/// Reasons to take a closer look. None of them proves that something is bad.
fn doubt(command: &str, program: &Path, exists: bool) -> Option<&'static str> {
    let (command, path) = (command.to_lowercase(), program.to_string_lossy().to_lowercase());
    let name = program.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if program.is_absolute() && !exists {
        return Some("program is missing");
    }
    if ["\\temp\\", "\\downloads\\", "\\users\\public\\", "$recycle.bin"].iter().any(|p| path.contains(p)) {
        return Some("check this: runs from an unusual folder");
    }
    let host =
        ["powershell", "pwsh", "wscript", "cscript", "mshta", "regsvr32"].iter().any(|h| name.starts_with(h));
    let hidden = command.contains("-enc") || command.contains("http://") || command.contains("https://");
    (host || hidden).then_some("check this: runs a script")
}

fn entry_row(entry: &Entry) -> Row {
    let program = entry.program();
    let enabled = entry.is_enabled();
    let doubt = doubt(&entry.command, &program, program.is_file());
    let state = if enabled { "on" } else { "off" };
    let mut detail = format!("{state} · {}", entry.place.label());
    if let Some(doubt) = doubt {
        detail = format!("{detail} · {doubt}");
    }
    let name = entry.name.trim_end_matches(".lnk");
    let switch = Effect::Do(Task::SetStartup { entry: entry.clone(), enabled: !enabled });
    let tone = match (enabled, doubt) {
        (true, Some(_)) => Tone::Warning,
        (true, None) => Tone::Good,
        _ => Tone::Plain,
    };
    let mut row = Row::new(name, format!("{detail} · {}", entry.command)).tone(tone);
    if program.is_file() {
        row = row.enter("Show in folder", Effect::Reveal(program.to_string_lossy().into_owned()));
    }
    row.more(if enabled { "Turn off at startup" } else { "Turn on at startup" }, switch)
        .more("Copy command", Effect::Copy(entry.command.clone()))
}

/// Services that Windows starts a while after signing in.
fn delayed_services() -> Vec<(String, String)> {
    let services = r"SYSTEM\CurrentControlSet\Services";
    let Some(all) = Key::open(Hive::Machine, services) else { return Vec::new() };
    let number = |key: &Key, name| {
        key.value(name).and_then(|v| Some(u32::from_le_bytes(v.data.get(..4)?.try_into().ok()?)))
    };
    all.subkeys()
        .into_iter()
        .filter_map(|name| {
            let key = Key::open(Hive::Machine, &format!(r"{services}\{name}"))?;
            let delayed = number(&key, "Start") == Some(2) && number(&key, "DelayedAutostart") == Some(1);
            delayed.then(|| (name, key.value("ImagePath").and_then(|v| v.text()).unwrap_or_default()))
        })
        .collect()
}

pub fn startup(ask: &Ask) -> Output {
    let entries: Vec<Entry> = Place::ALL.into_iter().flat_map(Place::entries).collect();
    let mut rows: Vec<Row> = entries.iter().map(entry_row).collect();
    rows.sort_by_key(|r| {
        let order = match r.tone {
            Tone::Warning => 0,
            Tone::Good => 1,
            Tone::Plain => 2,
        };
        (order, r.title.to_lowercase())
    });
    let on = entries.iter().filter(|e| e.is_enabled()).count();
    for (name, command) in delayed_services() {
        rows.push(
            Row::new(name.clone(), format!("delayed service · {command}"))
                .enter("Show service", Effect::Input(format!("svc {name}")))
                .more("Copy command", Effect::Copy(command)),
        );
    }
    let wanted = ask.query.to_lowercase();
    rows.retain(|r| format!("{} {}", r.title, r.detail).to_lowercase().contains(&wanted));
    if rows.is_empty() {
        return Output::one(Row::new("Nothing matches", "“startup” lists everything"));
    }
    Output::rows(rows).status(format!("{} startup programs, {on} on", entries.len()))
}

pub fn set(entry: &Entry, enabled: bool) -> Outcome {
    let (hive, key) = entry.place.approval();
    // The layout Task Manager writes: a flag, then the time of disabling.
    let mut data = [0u8; 12];
    data[0] = if enabled { 2 } else { 3 };
    if !enabled {
        let since_1601 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64 / 100 + 116_444_736_000_000_000);
        data[4..].copy_from_slice(&since_1601.to_le_bytes());
    }
    os::set_binary(hive, &key, &entry.name, &data).map_err(|code| Failure::windows(&entry.name, code))?;
    let state = if enabled { "starts with Windows again" } else { "no longer starts with Windows" };
    Ok(Done::new(format!("{} {state}", entry.name.trim_end_matches(".lnk"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_in_command_lines() {
        assert_eq!(program(r#""C:\a b\x.exe" --hidden"#), PathBuf::from(r"C:\a b\x.exe"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my app.exe");
        std::fs::write(&path, "").unwrap();
        assert_eq!(program(&format!("{} /s", path.display())), path);
        assert_eq!(program(r"C:\none\x.exe /s"), PathBuf::from(r"C:\none\x.exe"));
    }

    #[test]
    fn doubtful_entries() {
        let check = |command: &str, exists| doubt(command, &program(command), exists);
        assert_eq!(check(r#""C:\Program Files\App\app.exe""#, true), None);
        assert_eq!(check(r"C:\gone\app.exe", false), Some("program is missing"));
        assert!(check(r"C:\Users\me\AppData\Local\Temp\a.exe", true).unwrap().contains("folder"));
        assert!(check("powershell -enc AAAA", true).unwrap().contains("script"));
    }

    #[test]
    fn listing_works_and_finds_nothing_made_up() {
        assert!(!delayed_services().is_empty());
        assert_eq!(Entry::find("user-run", "no such entry xyz"), None);
        assert_eq!(Entry::find("elsewhere", "x"), None);
    }

    #[test]
    fn switching_off_and_on() {
        // A name of its own under the current user; removed afterwards.
        let entry = Entry {
            place: Place::UserRun,
            name: format!("rustydash-test-{}", std::process::id()),
            command: "x".into(),
        };
        assert!(entry.is_enabled());
        set(&entry, false).unwrap();
        assert!(!entry.is_enabled());
        set(&entry, true).unwrap();
        assert!(entry.is_enabled());
        let (key, name) = (os::wide(&entry.place.approval().1), os::wide(&entry.name));
        // SAFETY: both strings are NUL-terminated.
        unsafe {
            windows_sys::Win32::System::Registry::RegDeleteKeyValueW(
                windows_sys::Win32::System::Registry::HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
            )
        };
    }
}
