//! `hosts`: what is in the file, and editing it after making a backup.

use std::path::{Path, PathBuf};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone};
use crate::os::{self, Moment};

fn hosts_file() -> PathBuf {
    os::windows_folder().join(r"System32\drivers\etc\hosts")
}

fn backup_folder() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join(r"apex-launch\hosts-backups")
}

#[derive(Debug, PartialEq, Eq)]
struct Mapping {
    address: String,
    name: String,
    /// Also mapped to another address earlier; Windows uses the first.
    shadowed: bool,
}

fn mappings(text: &str) -> Vec<Mapping> {
    let mut found: Vec<Mapping> = Vec::new();
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let mut words = line.split('#').next().unwrap_or_default().split_whitespace();
        let Some(address) = words.next().filter(|a| a.parse::<std::net::IpAddr>().is_ok()) else { continue };
        for name in words {
            let shadowed = found.iter().any(|m| m.name.eq_ignore_ascii_case(name) && m.address != address);
            found.push(Mapping { address: address.into(), name: name.into(), shadowed });
        }
    }
    found
}

/// Copy `file` into `folder` under a new name and make sure the copy is
/// complete. Never replaces an earlier backup.
fn backup(file: &Path, folder: &Path, now: &Moment) -> Result<PathBuf, Failure> {
    let failed = |e| Failure::io("No backup could be made, so nothing was opened", &e);
    let original = std::fs::read(file).map_err(failed)?;
    std::fs::create_dir_all(folder).map_err(failed)?;
    for attempt in 0..100 {
        let suffix = if attempt == 0 { String::new() } else { format!("-{attempt}") };
        let path = folder.join(format!("hosts-{}{suffix}", now.stamp()));
        let mut copy = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(copy) => copy,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(failed(e)),
        };
        std::io::Write::write_all(&mut copy, &original).and_then(|()| copy.sync_all()).map_err(failed)?;
        drop(copy);
        if std::fs::read(&path).map_err(failed)? != original {
            return Err(Failure::new("The backup differs from the original, so nothing was opened"));
        }
        return Ok(path);
    }
    Err(Failure::new("No free name for the backup"))
}

pub fn edit() -> Outcome {
    let file = hosts_file();
    let copy = backup(&file, &backup_folder(), &Moment::now())?;
    let name = copy.file_name().unwrap_or_default().to_string_lossy();
    Ok(Done {
        message: format!("Backup saved as {name}"),
        then: Some(Effect::Program {
            file: os::system_program("notepad.exe"),
            arguments: os::quote(&file.to_string_lossy()),
            admin: true,
        }),
    })
}

pub fn hosts(ask: &Ask) -> Output {
    let file = hosts_file();
    let path = file.to_string_lossy().into_owned();
    let edit = Row::new("Edit the hosts file", "Backup first, then Notepad as administrator")
        .enter("Edit", Effect::Do(Task::EditHosts))
        .more("Show in folder", Effect::Reveal(path));
    let edit = if backup_folder().is_dir() {
        edit.more("Open the backups", Effect::Open(backup_folder().to_string_lossy().into_owned()))
    } else {
        edit
    };
    let text = match std::fs::read(&file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            return Output::rows(vec![
                Row::new("The hosts file cannot be read", e.to_string()).tone(Tone::Warning),
                edit,
            ]);
        }
    };
    let all = mappings(&text);
    let count = all.len();
    let wanted = ask.query.to_lowercase();
    let mut rows = vec![edit];
    rows.extend(
        all.into_iter()
            .filter(|m| m.name.to_lowercase().contains(&wanted) || m.address.contains(&wanted))
            .map(|m| {
                let row =
                    Row::new(m.name.clone(), m.address.clone()).copy(format!("{} {}", m.address, m.name));
                if m.shadowed {
                    let detail = format!("{} · ignored, an earlier line has another address", m.address);
                    Row { detail, ..row }.tone(Tone::Warning)
                } else {
                    row
                }
            }),
    );
    Output::rows(rows).status(format!("{count} entries in the hosts file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Moment = Moment { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5 };

    #[test]
    fn entries_are_read() {
        let found = mappings(
            "\u{FEFF}# comment\n127.0.0.1 a.local b.local # note\r\n\n::1\tc\nnonsense x\n10.0.0.1 A.local\n",
        );
        let short: Vec<_> = found.iter().map(|m| (&*m.address, &*m.name, m.shadowed)).collect();
        assert_eq!(
            short,
            [
                ("127.0.0.1", "a.local", false),
                ("127.0.0.1", "b.local", false),
                ("::1", "c", false),
                ("10.0.0.1", "A.local", true)
            ]
        );
    }

    #[test]
    fn backups_are_exact_and_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (file, folder) = (dir.path().join("hosts"), dir.path().join("backups"));
        std::fs::write(&file, b"\xFF one").unwrap();
        let first = backup(&file, &folder, &NOW).unwrap();
        std::fs::write(&file, "two").unwrap();
        let second = backup(&file, &folder, &NOW).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.file_name().unwrap(), "hosts-20260102-030405");
        assert_eq!(std::fs::read(&first).unwrap(), b"\xFF one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        assert_eq!(std::fs::read(&file).unwrap(), b"two", "the original is untouched");
    }

    #[test]
    fn without_a_backup_nothing_opens() {
        let dir = tempfile::tempdir().unwrap();
        assert!(backup(&dir.path().join("missing"), dir.path(), &NOW).is_err());
        // The folder cannot be created because a file has its name.
        let file = dir.path().join("hosts");
        std::fs::write(&file, "x").unwrap();
        assert!(backup(&file, &file, &NOW).is_err());
    }
}
