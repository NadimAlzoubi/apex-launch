//! `svc` and `spool`.

use std::path::Path;
use std::ptr::null;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW, ENUM_SERVICE_STATUSW,
    EnumDependentServicesW, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
    SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE,
    SC_STATUS_PROCESS_INFO, SERVICE_ACTIVE, SERVICE_CONTROL_STOP, SERVICE_ENUMERATE_DEPENDENTS,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATE_ALL, SERVICE_STATUS,
    SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32, StartServiceW,
};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone, print, process};
use crate::os::{self, wide};
use crate::rank::Ranker;

const SHOWN: usize = 60;
const PATIENCE: Duration = Duration::from_secs(30);
const ALREADY_RUNNING: u32 = 1056;
const NOT_RUNNING: u32 = 1062;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Start,
    Stop,
    Restart,
}

impl Operation {
    pub fn word(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        [Self::Start, Self::Stop, Self::Restart].into_iter().find(|o| o.word() == word)
    }
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager() -> Result<Service, Failure> {
    // SAFETY: null means this computer and its default database.
    let handle = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE) };
    if handle.is_null() {
        return Err(Failure::windows("Services are not available", os::last_error()));
    }
    Ok(Service(handle))
}

pub(super) struct Listed {
    name: String,
    pub display: String,
    state: u32,
    /// 0 when it does not run.
    pub pid: u32,
}

pub(super) fn list() -> Vec<Listed> {
    let Ok(manager) = manager() else { return Vec::new() };
    let mut count = 0;
    let buffer = os::grow(|buffer, size| {
        let (room, mut resume) = (*size, 0);
        // SAFETY: buffer and size match; the counters are valid.
        let ok = unsafe {
            EnumServicesStatusExW(
                manager.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                buffer.cast(),
                room,
                size,
                &mut count,
                &mut resume,
                null(),
            )
        };
        if ok != 0 {
            return 0;
        }
        // Reports only what is missing beyond the part it returned.
        *size = size.saturating_add(room);
        os::last_error()
    });
    let Ok(buffer) = buffer else { return Vec::new() };
    // SAFETY: Windows wrote `count` entries, whose strings are in the buffer.
    unsafe {
        std::slice::from_raw_parts(buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize)
            .iter()
            .map(|s| Listed {
                name: os::from_pointer(s.lpServiceName),
                display: os::from_pointer(s.lpDisplayName),
                state: s.ServiceStatusProcess.dwCurrentState,
                pid: s.ServiceStatusProcess.dwProcessId,
            })
            .collect()
    }
}

pub(super) fn row(service: &Listed) -> Row {
    let running = service.state == SERVICE_RUNNING;
    let state = match service.state {
        SERVICE_RUNNING => format!("running · PID {}", service.pid),
        SERVICE_STOPPED => "stopped".into(),
        _ => "changing or paused".into(),
    };
    let task = |operation| Effect::Do(Task::Service { name: service.name.clone(), operation });
    let row = Row::new(service.display.clone(), format!("{} · {state}", service.name)).tone(if running {
        Tone::Good
    } else {
        Tone::Plain
    });
    let row = if running {
        row.enter("Restart", task(Operation::Restart))
            .more("Restart…", task(Operation::Restart))
            .more("Stop…", task(Operation::Stop))
    } else {
        row.enter("Start", task(Operation::Start)).more("Start", task(Operation::Start))
    };
    let row = if service.pid == 0 { row } else { row.more("Diagnose", process::details(service.pid)) };
    row.more("Copy service name", Effect::Copy(service.name.clone()))
        .more("Open Services", Effect::Open(os::system_program("services.msc")))
}

pub fn svc(ask: &Ask) -> Output {
    let mut ranker = Ranker::new(ask.query);
    let mut found: Vec<(u32, Listed)> = list()
        .into_iter()
        .filter_map(|s| {
            let score = ranker.score(&s.name).max(ranker.score(&s.display))?;
            Some((score, s))
        })
        .collect();
    if found.is_empty() {
        return Output::problem(format!("No service matches “{}”", ask.query), "");
    }
    found.sort_by(|(a, x), (b, y)| {
        let order = |s: &Listed| (s.state != SERVICE_RUNNING, s.display.to_lowercase());
        b.cmp(a).then_with(|| order(x).cmp(&order(y)))
    });
    let running = found.iter().filter(|(_, s)| s.state == SERVICE_RUNNING).count();
    let status = format!("{} services, {running} running", found.len());
    Output::rows(found.iter().take(SHOWN).map(|(_, s)| row(s)).collect()).status(status)
}

fn open(manager: &Service, name: &str, access: u32) -> Result<Service, Failure> {
    let wide_name = wide(name);
    // SAFETY: the name is NUL-terminated.
    let handle = unsafe { OpenServiceW(manager.0, wide_name.as_ptr(), access | SERVICE_QUERY_STATUS) };
    if handle.is_null() {
        return Err(Failure::windows(name, os::last_error()));
    }
    Ok(Service(handle))
}

fn state(service: &Service) -> u32 {
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    let size = size_of::<SERVICE_STATUS_PROCESS>() as u32;
    // SAFETY: the buffer is one SERVICE_STATUS_PROCESS.
    unsafe {
        QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, (&raw mut status).cast(), size, &mut needed)
    };
    status.dwCurrentState
}

fn wait(service: &Service, name: &str, wanted: u32) -> Result<(), Failure> {
    let start = Instant::now();
    while state(service) != wanted {
        // Starting may also end in "stopped", when the service fails at once.
        let failed = wanted == SERVICE_RUNNING
            && state(service) == SERVICE_STOPPED
            && start.elapsed() > Duration::from_secs(2);
        if failed {
            return Err(Failure::new(format!("{name} stopped again right after starting")));
        }
        if start.elapsed() > PATIENCE {
            return Err(Failure::new(format!("{name} did not react within 30 seconds")));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}

fn start(manager: &Service, name: &str) -> Result<(), Failure> {
    let service = open(manager, name, SERVICE_START)?;
    // SAFETY: no arguments are passed.
    if unsafe { StartServiceW(service.0, 0, null()) } == 0 {
        match os::last_error() {
            ALREADY_RUNNING => {}
            code => return Err(Failure::windows(name, code)),
        }
    }
    wait(&service, name, SERVICE_RUNNING)
}

/// Running services that need this one, in the order to stop them.
fn dependents(service: &Service) -> Vec<String> {
    let mut count = 0;
    let buffer = os::grow(|buffer, size| {
        // SAFETY: buffer and size match.
        let ok = unsafe {
            EnumDependentServicesW(service.0, SERVICE_ACTIVE, buffer.cast(), *size, size, &mut count)
        };
        if ok != 0 { 0 } else { os::last_error() }
    });
    let Ok(buffer) = buffer else { return Vec::new() };
    // SAFETY: Windows wrote `count` entries, whose strings are in the buffer.
    unsafe {
        std::slice::from_raw_parts(buffer.as_ptr().cast::<ENUM_SERVICE_STATUSW>(), count as usize)
            .iter()
            .map(|s| os::from_pointer(s.lpServiceName))
            .collect()
    }
}

fn stop_one(manager: &Service, name: &str) -> Result<(), Failure> {
    let service = open(manager, name, SERVICE_STOP)?;
    let mut status = SERVICE_STATUS::default();
    // SAFETY: writes one SERVICE_STATUS.
    if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
        match os::last_error() {
            NOT_RUNNING => {}
            code => return Err(Failure::windows(name, code)),
        }
    }
    wait(&service, name, SERVICE_STOPPED)
}

/// Stop a service and what depends on it. Returns those others.
fn stop(manager: &Service, name: &str) -> Result<Vec<String>, Failure> {
    let others = dependents(&open(manager, name, SERVICE_STOP | SERVICE_ENUMERATE_DEPENDENTS)?);
    for other in &others {
        stop_one(manager, other)?;
    }
    stop_one(manager, name)?;
    Ok(others)
}

fn restart(name: &str, between: impl FnOnce() -> Result<(), Failure>) -> Result<(), Failure> {
    let manager = manager()?;
    // Ask for both rights before stopping anything.
    open(&manager, name, SERVICE_START | SERVICE_STOP)?;
    let others = stop(&manager, name)?;
    let result = between();
    start(&manager, name)?;
    for other in others.iter().rev() {
        start(&manager, other)?;
    }
    result
}

pub fn control(name: &str, operation: Operation) -> Outcome {
    match operation {
        Operation::Start => start(&manager()?, name)?,
        Operation::Stop => drop(stop(&manager()?, name)?),
        Operation::Restart => restart(name, || Ok(()))?,
    }
    let done = match operation {
        Operation::Start => "Started",
        Operation::Stop => "Stopped",
        Operation::Restart => "Restarted",
    };
    Ok(Done::new(format!("{done} {name}")))
}

/// Delete the spool files, and only those. One that stays in use is left, but
/// does not keep the others.
fn delete_jobs(folder: &Path, patience: Duration) -> Result<usize, Failure> {
    let failed = |e| Failure::io("The print queue was not cleared", &e);
    let start = Instant::now();
    let (mut deleted, mut problem) = (0, None);
    for entry in std::fs::read_dir(folder).map_err(failed)?.flatten() {
        let path = entry.path();
        let is_job = path
            .extension()
            .is_some_and(|e| ["spl", "shd", "tmp"].iter().any(|known| e.eq_ignore_ascii_case(known)));
        if is_job && entry.file_type().is_ok_and(|t| t.is_file()) {
            // Helpers of printer drivers end a little later than the spooler.
            loop {
                match std::fs::remove_file(&path) {
                    Ok(()) => deleted += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) if start.elapsed() < patience => {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    Err(e) => problem = Some(e),
                }
                break;
            }
        }
    }
    problem.map_or(Ok(deleted), |e| Err(failed(e)))
}

/// How long its files may stay in use after the spooler has ended.
const HELPERS_END: Duration = Duration::from_secs(8);

pub fn clear_print_queue() -> Outcome {
    let folder = os::windows_folder().join(r"System32\spool\PRINTERS");
    restart("Spooler", || delete_jobs(&folder, HELPERS_END).map(drop))?;
    Ok(Done::new("Print queue cleared, spooler restarted"))
}

pub fn spool(ask: &Ask) -> Output {
    let clear = Row::new("Clear the print queue and restart the spooler", "For documents that are stuck")
        .enter("Clear", Effect::Do(Task::ClearPrintQueue));
    (ask.report)(Output::one(clear.clone()));
    let mut rows = vec![clear];
    rows.extend(list().iter().filter(|s| s.name.eq_ignore_ascii_case("Spooler")).map(row));
    for (printer, jobs) in print::waiting() {
        let plural = if jobs == 1 { "" } else { "s" };
        let row = Row::new(printer, format!("{jobs} document{plural} waiting"));
        rows.push(if jobs > 0 { row.tone(Tone::Warning) } else { row });
    }
    Output::rows(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn lists_and_finds_services() {
        let all = run_once(&mut svc, "", false);
        assert_eq!(all.rows.len(), SHOWN);
        assert!(all.status.unwrap().contains("running"));
        let rows = run_once(&mut svc, "rpcss", false).rows;
        assert!(rows[0].detail.starts_with("RpcSs · running"), "{}", rows[0].detail);
        assert!(rows[0].more.iter().any(|c| c.label == "Diagnose"));
        assert!(run_once(&mut svc, "no-such-service-xyz", false).rows[0].tone == Tone::Warning);
    }

    #[test]
    fn unknown_services_are_reported() {
        let failure = control("no-such-service-xyz", Operation::Start).unwrap_err();
        assert_eq!(failure.code, 1060);
    }

    #[test]
    fn only_spool_files_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["00012.SPL", "00012.SHD", "keep.txt", "keep"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        std::fs::create_dir(dir.path().join("folder.spl")).unwrap();
        assert_eq!(delete_jobs(dir.path(), Duration::ZERO), Ok(2));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
        assert!(delete_jobs(&dir.path().join("missing"), Duration::ZERO).is_err());
    }

    #[test]
    fn a_spool_file_in_use_does_not_keep_the_others() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        for name in ["00001.SPL", "00002.SPL", "00003.SPL"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let hold = || {
            std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.path().join("00001.SPL")).unwrap()
        };
        let held = hold();
        assert!(delete_jobs(dir.path(), Duration::ZERO).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        // Given up after a moment, as by the helper of a printer driver.
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                drop(held);
            });
            assert_eq!(delete_jobs(dir.path(), Duration::from_secs(20)), Ok(1));
        });
    }
}
