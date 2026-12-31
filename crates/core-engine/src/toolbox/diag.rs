//! `diag`: everything about one running program on one page, read once when it
//! is asked for.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::network::{self, State};
use super::process::{self, Listed, Process, choices, details, identify, is_parent, is_protected};
use super::{Ask, Effect, Output, Row, Task, Tone, power, services};
use crate::os::{self, Rights};

/// Rows of one kind.
const SHOWN: usize = 30;

/// All processes, by who started whom.
struct Family {
    all: HashMap<u32, Listed>,
    children: HashMap<u32, Vec<u32>>,
}

struct Descendant {
    process: Process,
    /// The id of what started it.
    parent: u32,
    /// Windows told enough to know that it belongs here.
    is_certain: bool,
    /// It may be ended together with the program it comes from.
    is_free: bool,
}

impl Family {
    fn new() -> Self {
        let all = process::all();
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&pid, listed) in &all {
            if pid != 0 && pid != listed.parent {
                children.entry(listed.parent).or_default().push(pid);
            }
        }
        children.values_mut().for_each(|c| c.sort_unstable());
        Self { all, children }
    }

    fn get(&self, pid: u32) -> Option<Process> {
        Some(identify(pid, &self.all.get(&pid)?.name))
    }

    /// What started it, if that still runs, and whether that is certain.
    fn parent(&self, child: &Process) -> Option<(Process, bool)> {
        let parent = self.get(self.all.get(&child.pid)?.parent).filter(|p| p.pid != child.pid)?;
        let is_certain = is_parent(&parent, child)?;
        Some((parent, is_certain))
    }

    /// What it started, what those started, and so on.
    fn descendants(&self, root: &Process) -> Vec<Descendant> {
        let mut found: Vec<Descendant> = Vec::new();
        let mut seen = HashSet::from([root.pid]);
        let mut next = vec![(root.clone(), true, !is_protected(root))];
        while !next.is_empty() {
            let mut younger = Vec::new();
            for (parent, was_certain, was_free) in &next {
                for &pid in self.children.get(&parent.pid).into_iter().flatten() {
                    let Some(process) = self.get(pid) else { continue };
                    let Some(certain) = is_parent(parent, &process) else { continue };
                    if !seen.insert(pid) {
                        continue;
                    }
                    let is_certain = certain && *was_certain;
                    let is_free = *was_free && is_certain && !is_protected(&process);
                    younger.push((process.clone(), is_certain, is_free));
                    found.push(Descendant { process, parent: parent.pid, is_certain, is_free });
                }
            }
            next = younger;
        }
        found
    }

    /// Processes with this in their name, without those that another one of
    /// the same name started: a browser is one program, not twenty.
    fn named(&self, wanted: &str) -> Vec<Process> {
        let wanted = wanted.to_lowercase();
        let mut found: Vec<Process> = self
            .all
            .iter()
            .filter(|(pid, listed)| **pid != 0 && listed.name.to_lowercase().contains(&wanted))
            .filter_map(|(pid, _)| self.get(*pid))
            .filter(|p| self.parent(p).is_none_or(|(parent, _)| !parent.name.eq_ignore_ascii_case(&p.name)))
            .collect();
        // The name as it was typed before longer ones.
        let is_exact = |p: &Process| {
            let name = p.name.to_lowercase();
            name == wanted || name.strip_suffix(".exe") == Some(&wanted)
        };
        found.sort_by_key(|p| (!is_exact(p), p.name.to_lowercase(), p.pid));
        found
    }
}

pub fn diag(ask: &Ask) -> Output {
    if ask.query.is_empty() {
        return Output::hint("diag chrome", "A program name, or a process ID");
    }
    let family = Family::new();
    if let Ok(pid) = ask.query.parse::<u32>() {
        return match family.get(pid) {
            Some(process) => page(&family, &process),
            None => Output::problem(format!("No process has the ID {pid}"), "It may have ended"),
        };
    }
    let found = family.named(ask.query);
    match &found[..] {
        [] => Output::problem(format!("No running program matches “{}”", ask.query), ""),
        [process] => page(&family, process),
        _ => list(&family, &found),
    }
}

fn list(family: &Family, found: &[Process]) -> Output {
    let services = services::list();
    let rows = found.iter().take(SHOWN * 2).map(|process| {
        let mut detail = format!("PID {}", process.pid);
        let held: Vec<&str> =
            services.iter().filter(|s| s.pid == process.pid).map(|s| s.display.as_str()).collect();
        let started = family.descendants(process).len();
        if !held.is_empty() {
            detail = format!("{detail} · {}", held.join(", "));
        } else if started > 0 {
            detail = format!(
                "{detail} · {}",
                counted(started, "process started by it", "processes started by it")
            );
        }
        choices(Row::new(process.name.clone(), detail).enter("Diagnose", details(process.pid)), process)
    });
    Output::rows(rows.collect()).status(counted(found.len(), "program", "programs"))
}

fn page(family: &Family, process: &Process) -> Output {
    let started = family.descendants(process);
    let mut rows = vec![head(process, &started)];
    rows.push(match process::path(process.pid) {
        Some(path) => Row::new("Program", path.clone()).enter("Show in folder", Effect::Reveal(path)),
        None => Row::new("Program", "Windows tells its folder only to an administrator"),
    });
    match family.parent(process) {
        Some((parent, is_certain)) => {
            rows.push(relative(format!("Started by {}", parent.name), &parent, is_certain));
        }
        None if process.pid > 4 => {
            rows.push(Row::new("What started it has ended", "Common, and no fault"));
        }
        None => {}
    }
    rows.extend(services::list().iter().filter(|s| s.pid == process.pid).map(services::row));
    let (listening, connected): (Vec<_>, Vec<_>) =
        network::of_process(process.pid).into_iter().partition(network::Socket::is_listening);
    limited(&mut rows, &listening, |socket| {
        let port = socket.local.port();
        Row::new(format!("Port {port}"), socket.describe()).copy(port.to_string())
    });
    limited(&mut rows, &started, |child| {
        let by = family.all.get(&child.parent).filter(|_| child.parent != process.pid);
        let title = match by {
            Some(by) => format!("{} started {}", by.name, child.process.name),
            None => format!("Started {}", child.process.name),
        };
        relative(title, &child.process, child.is_certain)
    });
    limited(&mut rows, &connected, |socket| {
        let State::Connected(to) = socket.state else { return Row::new(socket.describe(), "") };
        Row::new(format!("Connected to {to}"), format!("{} · port {}", socket.protocol, socket.local.port()))
            .copy(to.ip().to_string())
    });
    // This page is what "Diagnose" would open.
    let own = details(process.pid);
    for row in &mut rows {
        row.more.retain(|c| c.effect != own);
    }
    Output::rows(rows).status(format!("{} · PID {}", process.name, process.pid))
}

fn head(process: &Process, started: &[Descendant]) -> Row {
    let rights = match os::rights(process.pid) {
        Some(Rights::System) => "runs with the rights of Windows itself",
        Some(Rights::Administrator) => "runs as administrator",
        Some(Rights::Normal) => "runs with normal rights",
        Some(Rights::Restricted) => "runs with restricted rights",
        None => "rights unknown",
    };
    let mut detail = format!("PID {} · {rights}", process.pid);
    if let Some(age) = age(process.created) {
        let minutes = (age.as_secs() / 60).min(u64::from(u32::MAX)) as u32;
        detail += &match minutes {
            0 => " · started just now".to_owned(),
            1..2880 => format!(" · running for {}", power::duration(minutes)),
            _ => format!(" · running for {} days", minutes / 1440),
        };
    }
    let row = Row::new(process.name.clone(), detail).enter("Copy PID", Effect::Copy(process.pid.to_string()));
    let mut row = choices(row, process);
    let tree: Vec<Process> = std::iter::once(process.clone())
        .chain(started.iter().filter(|d| d.is_free).map(|d| d.process.clone()))
        .collect();
    // Everything the user opened comes from Explorer.
    if tree.len() > 1 && !is_protected(process) && !process.name.eq_ignore_ascii_case("explorer.exe") {
        row = row.more("End it and what it started…", Effect::Do(Task::EndTree(tree)));
    }
    row
}

/// Time since a moment as Windows counts it: 100 ns steps since 1601.
fn age(created: u64) -> Option<Duration> {
    const TO_1970: u64 = 11_644_473_600;
    let since_1970 = Duration::from_millis(created / 10_000).checked_sub(Duration::from_secs(TO_1970))?;
    SystemTime::now().duration_since(UNIX_EPOCH + since_1970).ok()
}

fn relative(title: String, process: &Process, is_certain: bool) -> Row {
    let doubt = if is_certain { "" } else { " · not certain" };
    let row = Row::new(title, format!("PID {}{doubt}", process.pid));
    choices(row.enter("Diagnose", details(process.pid)), process)
}

/// Add the first rows of one kind, and how many are left out.
fn limited<T>(rows: &mut Vec<Row>, items: &[T], row: impl Fn(&T) -> Row) {
    rows.extend(items.iter().take(SHOWN).map(row));
    if let Some(more) = items.len().checked_sub(SHOWN).filter(|n| *n > 0) {
        rows.push(Row::new(format!("… and {more} more"), "").tone(Tone::Plain));
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    /// A shell that runs `ping`: a program that started another one.
    fn shell() -> (Child, Process, Process) {
        let mut child = Command::new(os::system_program("cmd.exe"))
            .args(["/c", "ping -n 30 127.0.0.1 & rem"])
            .creation_flags(0x0800_0000)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..200 {
            let family = Family::new();
            let shell = family.get(child.id()).unwrap();
            let ping = family
                .descendants(&shell)
                .into_iter()
                .find(|d| d.process.name.eq_ignore_ascii_case("ping.exe"));
            if let Some(ping) = ping {
                assert!(ping.is_certain && ping.is_free && ping.parent == shell.pid);
                return (child, shell, ping.process);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("ping did not start");
    }

    #[test]
    fn shows_and_ends_a_program_with_what_it_started() {
        let (mut child, shell, ping) = shell();
        let rows = run_once(&mut diag, &shell.pid.to_string(), false).rows;
        assert_eq!(rows[0].title, "cmd.exe");
        assert!(rows[0].detail.contains("started just now"), "{}", rows[0].detail);
        assert!(rows[1].detail.to_lowercase().ends_with(r"system32\cmd.exe"));
        assert_eq!(rows[2].effect, details(std::process::id()), "{rows:?}");
        assert!(rows.iter().any(|r| r.title.eq_ignore_ascii_case("Started ping.exe")));
        assert!(rows[0].more.iter().all(|c| c.label != "Diagnose"), "it is this page");
        let Some(Effect::Do(Task::EndTree(tree))) =
            rows[0].more.iter().find(|c| c.label.starts_with("End it")).map(|c| c.effect.clone())
        else {
            panic!("{:?}", rows[0].more)
        };
        assert_eq!(tree[0], shell);
        assert!(tree.contains(&ping));
        Task::EndTree(tree).execute().unwrap();
        assert!(!child.wait().unwrap().success());
        let gone = run_once(&mut diag, &ping.pid.to_string(), false);
        assert!(gone.rows[0].title.starts_with("No process") || gone.rows[0].title != ping.name);
    }

    #[test]
    fn its_own_ports_and_rights_are_found() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let _there = std::net::TcpStream::connect(address).unwrap();
        let rows = run_once(&mut diag, &std::process::id().to_string(), false).rows;
        let port = format!("Port {}", address.port());
        let row = rows.iter().find(|r| r.title == port).unwrap();
        assert_eq!(row.detail, "TCP listening, this PC only");
        assert!(rows.iter().any(|r| r.title == format!("Connected to {address}")), "{rows:?}");
        assert!(!rows[0].detail.contains("unknown"), "{}", rows[0].detail);
        // Ending the program from inside itself makes no sense.
        assert!(rows[0].more.iter().all(|c| !c.label.starts_with("End")), "{:?}", rows[0].more);
    }

    #[test]
    fn services_show_in_the_process_that_runs_them() {
        let family = Family::new();
        let hosts = family.named("svchost");
        assert!(hosts.len() > 5, "one process of the same name did not start the others");
        let rows = list(&family, &hosts).rows;
        assert!(rows.iter().all(|r| r.more.iter().all(|c| !c.label.starts_with("End"))));
        let service = services::list().into_iter().find(|s| s.display == "Remote Procedure Call (RPC)");
        let Some(service) = service else { return };
        let rows = run_once(&mut diag, &service.pid.to_string(), false).rows;
        assert!(rows.iter().any(|r| r.title == service.display), "{rows:?}");
        assert!(
            rows.iter().any(|r| r.title == "Started by services.exe" && !r.detail.contains("not certain"))
        );
    }

    #[test]
    fn unknown_programs_are_reported() {
        assert!(run_once(&mut diag, "", false).hint);
        assert_eq!(run_once(&mut diag, "no-such-program-xyz", false).rows[0].tone, Tone::Warning);
        assert_eq!(
            run_once(&mut diag, "4294967295", false).rows[0].title,
            "No process has the ID 4294967295"
        );
    }
}
