//! `lock`: who keeps a file or folder open, from the Windows Restart Manager.

use std::collections::HashSet;
use std::path::Path;

use windows_sys::Win32::System::RestartManager::{
    RM_PROCESS_INFO, RmCritical, RmEndSession, RmGetList, RmRegisterResources, RmService, RmStartSession,
};

use super::process::{self, Process, choices};
use super::{Ask, Effect, Output, Row, Tone, walk};
use crate::os::{self, wide};

/// The Restart Manager gets slow with many files.
const MAX_FILES: usize = 3000;
const BEING_USED: i32 = 32;

struct Session(u32);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: owned by construction.
        unsafe { RmEndSession(self.0) };
    }
}

struct Holder {
    process: Process,
    app: String,
    kind: i32,
}

/// Processes that have one of the files open.
fn holders(files: &[String]) -> Result<Vec<Holder>, u32> {
    let mut id = 0;
    let mut key = [0u16; 33];
    // SAFETY: the key buffer has the documented size.
    let code = unsafe { RmStartSession(&mut id, 0, key.as_mut_ptr()) };
    if code != 0 {
        return Err(code);
    }
    let session = Session(id);
    let names: Vec<Vec<u16>> = files.iter().map(|f| wide(f)).collect();
    let pointers: Vec<*const u16> = names.iter().map(|n| n.as_ptr()).collect();
    // SAFETY: `pointers` refers to NUL-terminated strings that are still alive.
    let code = unsafe {
        let none = std::ptr::null();
        RmRegisterResources(session.0, pointers.len() as u32, pointers.as_ptr(), 0, none, 0, std::ptr::null())
    };
    if code != 0 {
        return Err(code);
    }
    let mut room = 16u32;
    loop {
        let mut found = vec![RM_PROCESS_INFO::default(); room as usize];
        let (mut needed, mut count, mut reasons) = (0, room, 0);
        // SAFETY: `count` is the number of elements in `found`.
        match unsafe { RmGetList(session.0, &mut needed, &mut count, found.as_mut_ptr(), &mut reasons) } {
            0 => {
                found.truncate(count as usize);
                let names = process::names();
                return Ok(found
                    .iter()
                    .map(|info| {
                        let (pid, start) = (info.Process.dwProcessId, info.Process.ProcessStartTime);
                        let app = os::narrow(&info.strAppName);
                        Holder {
                            process: Process {
                                pid,
                                created: u64::from(start.dwHighDateTime) << 32
                                    | u64::from(start.dwLowDateTime),
                                name: names.get(&pid).cloned().unwrap_or_else(|| app.clone()),
                            },
                            app,
                            kind: info.ApplicationType,
                        }
                    })
                    .collect());
            }
            234 if needed > room => room = needed + 8,
            code => return Err(code),
        }
    }
}

/// When the Restart Manager fails: is the file open at all?
fn is_in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(path);
    open.is_err_and(|e| e.raw_os_error() == Some(BEING_USED))
}

fn holder_row(holder: &Holder) -> Row {
    let Holder { process, app, kind } = holder;
    let mut detail = format!("{} · PID {}", process.name, process.pid);
    if *kind == RmService {
        detail.push_str(" · service");
    } else if *kind == RmCritical {
        detail.push_str(" · part of Windows, ends with a restart");
    }
    let row = Row::new(app.clone(), detail).tone(Tone::Warning);
    let row = choices(row, process);
    if *kind == RmService {
        return row.more("Find the service", Effect::Input(format!("svc {app}")));
    }
    // Enter opens the gentle way first; "End process" is in the menu.
    match row.more.iter().find(|c| c.label.starts_with("Close")).cloned() {
        Some(close) => row.enter("Close it", close.effect),
        None => {
            let pid = process.pid.to_string();
            row.enter("Copy PID", Effect::Copy(pid))
        }
    }
}

pub fn lock(ask: &Ask) -> Output {
    if ask.query.is_empty() {
        return Output::hint(r"lock D:\file.xlsx", "A file, a folder, or the name of one");
    }
    let candidates = ask.files();
    let Some(target) = candidates.first() else {
        return Output::hint(r"lock D:\file.xlsx", "No such file or folder found");
    };
    let path = Path::new(target);
    let mut files = Vec::new();
    let mut complete = true;
    if path.is_dir() {
        ask.working("Checking the files in this folder");
        let enough = std::cell::Cell::new(false);
        walk::files(path, false, &|| enough.get() || (ask.cancelled)(), &mut |entry, _| {
            if files.len() < MAX_FILES {
                files.push(entry.path().to_string_lossy().into_owned());
            } else {
                enough.set(true);
            }
        });
        complete = !enough.get();
    } else {
        files.push(target.clone());
    }
    let mut listed = HashSet::new();
    let mut rows = match holders(&files) {
        Ok(found) => {
            listed.extend(found.iter().map(|h| h.process.pid));
            found.iter().map(holder_row).collect()
        }
        Err(code) => {
            let used = files.iter().find(|f| is_in_use(Path::new(f)));
            vec![match used {
                Some(file) => Row::new("In use, but Windows does not say by which program", file.clone())
                    .tone(Tone::Warning),
                None => Row::new("Could not ask Windows", os::describe(code)).tone(Tone::Warning),
            }]
        }
    };
    if path.is_dir() {
        // Programs that run from the folder keep it from being deleted, too.
        let inside: Vec<Row> = process::names()
            .into_iter()
            .filter(|(pid, _)| !listed.contains(pid))
            .filter_map(|(pid, name)| {
                let program = process::path(pid)?;
                crate::index::is_within(&program, target).then(|| {
                    let process = process::identify(pid, &name);
                    choices(Row::new(name, format!("Runs from this folder · PID {pid}")), &process)
                        .tone(Tone::Warning)
                })
            })
            .collect();
        rows.extend(inside);
    }
    if rows.is_empty() {
        let note = if complete { String::new() } else { format!(" (first {MAX_FILES} files)") };
        rows.push(Row::new(format!("No program has it open{note}"), target.clone()).tone(Tone::Good));
        if path.is_dir() {
            rows.push(Row::new(
                "Still cannot delete it?",
                "A terminal or Explorer window may be inside this folder; Windows does not list those",
            ));
        }
    }
    for other in candidates.iter().skip(1).take(5) {
        rows.push(Row::new("Or check", other.clone()).enter("Check", Effect::Input(format!("lock {other}"))));
    }
    Output::rows(rows).status(target.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn finds_this_process_as_the_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("open.txt");
        std::fs::write(&path, "x").unwrap();
        let free = run_once(&mut lock, path.to_str().unwrap(), false);
        assert_eq!(free.rows[0].tone, Tone::Good, "{:?}", free.rows);
        let held = std::fs::File::open(&path).unwrap();
        for target in [path.as_path(), dir.path()] {
            let rows = run_once(&mut lock, target.to_str().unwrap(), false).rows;
            let own = format!("PID {}", std::process::id());
            assert!(rows.iter().any(|r| r.detail.contains(&own)), "{rows:?}");
        }
        drop(held);
    }

    /// Their ids may begin alike: 12 and 1234.
    #[test]
    fn every_program_that_runs_from_a_folder_is_listed() {
        use std::os::windows::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("waits.exe");
        std::fs::copy(os::system_program("PING.EXE"), &program).unwrap();
        let mut running: Vec<_> = (0..12)
            .map(|_| {
                std::process::Command::new(&program)
                    .args(["-n", "30", "127.0.0.1"])
                    .creation_flags(0x0800_0000)
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        let rows = run_once(&mut lock, dir.path().to_str().unwrap(), false).rows;
        let ids: Vec<u32> = running.iter().map(std::process::Child::id).collect();
        for child in &mut running {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        for id in ids {
            let listed = rows.iter().filter(|r| r.detail.split(" · ").any(|d| d == format!("PID {id}")));
            assert_eq!(listed.count(), 1, "{id}: {rows:?}");
        }
    }

    #[test]
    fn the_fallback_notices_open_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("open.txt");
        std::fs::write(&path, "x").unwrap();
        assert!(!is_in_use(&path));
        let held = std::fs::File::open(&path).unwrap();
        assert!(is_in_use(&path));
        drop(held);
    }

    #[test]
    fn missing_files_give_a_hint() {
        assert!(run_once(&mut lock, r"C:\no\such.file", false).hint);
        assert!(run_once(&mut lock, "", false).hint);
    }
}
