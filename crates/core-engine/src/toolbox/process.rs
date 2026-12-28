//! Finding, naming and ending processes.

use std::collections::HashMap;

use windows_sys::Win32::Foundation::{FILETIME, HWND, LPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, IsProcessCritical, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

use super::task::Outcome;
use super::{Done, Effect, Failure, Row, Task};
use crate::os::{self, Handle};

/// Ending one of these stops Windows or signs the user out. Service hosts are
/// here because one can hold many services; `svc` handles those.
const PROTECTED: &[&str] = &[
    "system",
    "registry",
    "secure system",
    "memory compression",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "fontdrvhost.exe",
    "dwm.exe",
];

/// Process ids are reused, so the start time belongs to the identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// 0 when Windows does not tell us.
    pub created: u64,
    pub name: String,
}

fn open(pid: u32, access: u32) -> Option<Handle> {
    // SAFETY: no pointers; a bad id just fails.
    Handle::new(unsafe { OpenProcess(access, 0, pid) })
}

fn created(process: &Handle) -> u64 {
    let mut times = [FILETIME::default(); 4];
    let [start, exit, kernel, user] = &mut times;
    // SAFETY: four valid, separate FILETIMEs.
    if unsafe { GetProcessTimes(process.0, start, exit, kernel, user) } == 0 {
        return 0;
    }
    u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime)
}

/// Program names of all running processes.
pub fn names() -> HashMap<u32, String> {
    let mut found = HashMap::new();
    // SAFETY: `entry` has its size set, as the API requires.
    unsafe {
        let Some(snapshot) = Handle::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        while more != 0 {
            let name = if entry.th32ProcessID == 0 { "Idle".into() } else { os::narrow(&entry.szExeFile) };
            found.insert(entry.th32ProcessID, name);
            more = Process32NextW(snapshot.0, &mut entry);
        }
    }
    found
}

pub fn path(pid: u32) -> Option<String> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: `length` is the size of the buffer in characters.
    let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut length) };
    (ok != 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]))
}

pub fn identify(pid: u32, name: &str) -> Process {
    let created = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).map_or(0, |p| created(&p));
    Process { pid, created, name: name.into() }
}

pub fn is_protected(process: &Process) -> bool {
    if process.pid <= 4
        || process.pid == std::process::id()
        || PROTECTED.iter().any(|p| process.name.eq_ignore_ascii_case(p))
    {
        return true;
    }
    let mut critical = 0;
    open(process.pid, PROCESS_QUERY_LIMITED_INFORMATION)
        // SAFETY: writes one BOOL.
        .is_some_and(|p| unsafe { IsProcessCritical(p.0, &mut critical) } != 0 && critical != 0)
}

/// Add what can be done with a process to a row's menu.
pub fn choices(mut row: Row, process: &Process) -> Row {
    row = row.more("Copy process ID", Effect::Copy(process.pid.to_string()));
    if let Some(path) = path(process.pid) {
        row = row.more("Show program in folder", Effect::Reveal(path));
    }
    if !is_protected(process) {
        row = row
            .more("Close its windows", Effect::Do(Task::CloseProcess(process.clone())))
            .more("End process…", Effect::Do(Task::EndProcess(process.clone())));
    }
    row
}

/// Is this id still the process that was shown?
fn verify(process: &Process) -> Result<(), Failure> {
    let gone = || Failure::new(format!("{} is no longer running", process.name));
    let name = names().remove(&process.pid).ok_or_else(gone)?;
    if !name.eq_ignore_ascii_case(&process.name) {
        return Err(gone());
    }
    let now = identify(process.pid, &name).created;
    if process.created != 0 && now != 0 && now != process.created { Err(gone()) } else { Ok(()) }
}

pub fn end(process: &Process) -> Outcome {
    if is_protected(process) {
        return Err(Failure::new(format!("{} is part of Windows and stays", process.name)));
    }
    verify(process)?;
    let what = format!("Could not end {}", process.name);
    let handle = open(process.pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE)
        .ok_or_else(|| Failure::windows(&what, os::last_error()))?;
    // SAFETY: the handle has the rights both calls need.
    unsafe {
        if TerminateProcess(handle.0, 1) == 0 {
            return Err(Failure::windows(&what, os::last_error()));
        }
        // Files and ports are free only once it is really gone.
        WaitForSingleObject(handle.0, 3000);
    }
    Ok(Done::new(format!("Ended {}", process.name)))
}

struct Search {
    pid: u32,
    windows: Vec<HWND>,
}

unsafe extern "system" fn collect(window: HWND, search: LPARAM) -> i32 {
    // SAFETY: `search` is the pointer passed to EnumWindows below, which is
    // alive and not otherwise used during the call.
    unsafe {
        let search = &mut *(search as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == search.pid && IsWindowVisible(window) != 0 && GetWindow(window, GW_OWNER).is_null() {
            search.windows.push(window);
        }
    }
    1
}

pub fn close(process: &Process) -> Outcome {
    verify(process)?;
    let mut search = Search { pid: process.pid, windows: Vec::new() };
    // SAFETY: the callback only runs during this call.
    unsafe { EnumWindows(Some(collect), (&raw mut search) as LPARAM) };
    if search.windows.is_empty() {
        return Err(Failure::new(format!("{} has no window to close", process.name)));
    }
    for window in search.windows {
        // SAFETY: a stale handle just makes the call fail.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    }
    Ok(Done::new(format!("Asked {} to close", process.name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    fn sleeper() -> (std::process::Child, Process) {
        let child = Command::new(os::system_program("PING.EXE"))
            .args(["-n", "30", "127.0.0.1"])
            .creation_flags(0x0800_0000)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let process = identify(child.id(), "PING.EXE");
        (child, process)
    }

    #[test]
    fn ends_exactly_the_process_that_was_shown() {
        let (mut child, process) = sleeper();
        assert!(process.created != 0 && !is_protected(&process));
        assert!(path(process.pid).unwrap().to_lowercase().ends_with("ping.exe"));
        let reused = Process { created: process.created + 1, ..process.clone() };
        assert!(end(&reused).unwrap_err().message.contains("no longer"));
        assert!(end(&Process { name: "other.exe".into(), ..process.clone() }).is_err());
        assert!(child.try_wait().unwrap().is_none(), "must still run");
        assert!(close(&process).unwrap_err().message.contains("no window"));
        assert_eq!(end(&process).unwrap().message, "Ended PING.EXE");
        assert!(!child.wait().unwrap().success());
    }

    #[test]
    fn windows_itself_is_protected() {
        for (pid, name) in [(4, "System"), (900, "LSASS.exe"), (std::process::id(), "me.exe")] {
            let process = Process { pid, created: 0, name: name.into() };
            assert!(is_protected(&process) && end(&process).is_err(), "{name}");
        }
    }
}
