//! Everything a tool can change, the question to ask first, and doing it.

use std::path::PathBuf;

use super::clean::{self, Target};
use super::process::{self, Process};
use super::services::{self, Operation};
use super::startup::{self, Entry};
use super::{Effect, empty, hosts, note, power, print};
use crate::os;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    EndProcess(Process),
    /// A program and what it started, the program itself first.
    EndTree(Vec<Process>),
    /// Ask its windows to close, as clicking X does.
    CloseProcess(Process),
    Service {
        name: String,
        operation: Operation,
    },
    ClearPrintQueue,
    ShutDown {
        minutes: u32,
    },
    Sleep {
        minutes: u32,
    },
    CancelPower,
    SaveNote {
        file: PathBuf,
        text: String,
    },
    Print {
        file: String,
        /// `None` is the default printer.
        printer: Option<String>,
    },
    SetStartup {
        entry: Entry,
        enabled: bool,
    },
    EditHosts,
    DeleteEmpty {
        root: PathBuf,
        folders: Vec<PathBuf>,
    },
    Clean {
        target: Target,
        size: u64,
    },
    #[cfg(feature = "tool-img2pdf")]
    MakePdf {
        images: Vec<PathBuf>,
        output: PathBuf,
    },
    #[cfg(feature = "tool-dupes")]
    RecycleDuplicate {
        file: PathBuf,
        /// Must still exist with the same content.
        twin: PathBuf,
    },
    #[cfg(feature = "tool-smb")]
    Disconnect {
        name: String,
    },
    /// Let phones on this network reach the program.
    #[cfg(feature = "tool-phone")]
    OpenFirewall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub ask: String,
    pub detail: String,
    pub button: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub message: String,
    pub then: Option<Effect>,
}

impl Done {
    pub(super) fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), then: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The Windows error code, or 0.
    pub code: u32,
    pub message: String,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self { code: 0, message: message.into() }
    }

    pub fn windows(what: &str, code: u32) -> Self {
        Self { code, message: format!("{what}: {}", os::describe(code)) }
    }

    pub(super) fn io(what: &str, error: &std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(code) => Self::windows(what, code as u32),
            None => Self::new(format!("{what}: {error}")),
        }
    }

    /// Would administrator rights help?
    pub fn is_denied(&self) -> bool {
        matches!(self.code, 5 | 740)
    }
}

pub type Outcome = Result<Done, Failure>;

impl Task {
    /// `Some` for everything that loses data or work, or changes the system in
    /// a way that is hard to notice.
    pub fn question(&self) -> Option<Question> {
        let ask = |ask: String, detail: String, button| Some(Question { ask, detail, button });
        match self {
            Self::EndProcess(p) => ask(
                format!("End {}?", p.name),
                format!("PID {}. Unsaved work in it will be lost.", p.pid),
                "End process",
            ),
            Self::EndTree(all) => ask(
                format!("End {} and what it started?", all.first().map_or("", |p| &p.name)),
                format!("{} processes: {}. Unsaved work in them will be lost.", all.len(), named(all)),
                "End all",
            ),
            Self::Service { name, operation: Operation::Stop } => ask(
                format!("Stop the service {name}?"),
                "Services that depend on it stop as well.".into(),
                "Stop",
            ),
            Self::Service { name, operation: Operation::Restart } => ask(
                format!("Restart the service {name}?"),
                "Services that depend on it restart as well.".into(),
                "Restart",
            ),
            Self::ClearPrintQueue => ask(
                "Clear the print queue?".into(),
                "All waiting documents, on every printer, are deleted.".into(),
                "Clear queue",
            ),
            Self::ShutDown { minutes } => ask(
                format!("Shut down in {}?", power::duration(*minutes)),
                "Unsaved work will be lost at that time. Type “cancel” to stop it.".into(),
                "Schedule",
            ),
            Self::Sleep { minutes } => ask(
                format!("Sleep in {}?", power::duration(*minutes)),
                "Works while RustyDash keeps running. Type “cancel” to stop it.".into(),
                "Schedule",
            ),
            Self::EditHosts => ask(
                "Edit the hosts file?".into(),
                "A backup is made first, then Notepad opens as administrator.".into(),
                "Back up, edit",
            ),
            Self::DeleteEmpty { root, folders } => ask(
                format!("Delete {} empty folders?", folders.len()),
                root.to_string_lossy().into_owned(),
                "Delete",
            ),
            Self::Clean { target, size } => ask(
                format!("Delete {} of {}?", os::size(*size), target.name()),
                target.warning().into(),
                "Delete",
            ),
            #[cfg(feature = "tool-dupes")]
            Self::RecycleDuplicate { file, .. } => ask(
                "Move this copy to the Recycle Bin?".into(),
                file.to_string_lossy().into_owned(),
                "Move to bin",
            ),
            #[cfg(feature = "tool-smb")]
            Self::Disconnect { name } => ask(
                "Disconnect this share?".into(),
                format!("{name}. It must not have open files."),
                "Disconnect",
            ),
            #[cfg(feature = "tool-phone")]
            Self::OpenFirewall => ask(
                "Let phones on this network connect?".into(),
                "Adds a rule to the Windows firewall, for this program only.".into(),
                "Allow",
            ),
            #[cfg(feature = "tool-img2pdf")]
            Self::MakePdf { .. } => None,
            Self::Service { operation: Operation::Start, .. }
            | Self::CloseProcess(_)
            | Self::CancelPower
            | Self::SaveNote { .. }
            | Self::Print { .. }
            | Self::SetStartup { .. } => None,
        }
    }

    /// Do it. May take a while; call from a background thread.
    pub fn execute(&self) -> Outcome {
        match self {
            Self::EndProcess(p) => process::end(p),
            Self::EndTree(all) => process::end_tree(all),
            Self::CloseProcess(p) => process::close(p),
            Self::Service { name, operation } => services::control(name, *operation),
            Self::ClearPrintQueue => services::clear_print_queue(),
            Self::ShutDown { minutes } => power::schedule_shutdown(*minutes),
            Self::Sleep { minutes } => power::schedule_sleep(*minutes),
            Self::CancelPower => power::cancel_all(),
            Self::SaveNote { file, text } => note::save(file, text, &os::Moment::now()),
            Self::Print { file, printer } => print::send(file, printer.as_deref()),
            Self::SetStartup { entry, enabled } => startup::set(entry, *enabled),
            Self::EditHosts => hosts::edit(),
            Self::DeleteEmpty { folders, .. } => empty::delete(folders),
            Self::Clean { target, .. } => clean::run(*target),
            #[cfg(feature = "tool-img2pdf")]
            Self::MakePdf { images, output } => {
                super::img2pdf::create(images, output, super::img2pdf::Paper::A4)
            }
            #[cfg(feature = "tool-dupes")]
            Self::RecycleDuplicate { file, twin } => super::dupes::recycle(file, twin),
            #[cfg(feature = "tool-smb")]
            Self::Disconnect { name } => super::smb::disconnect(name),
            #[cfg(feature = "tool-phone")]
            Self::OpenFirewall => crate::phone::open_firewall(),
        }
    }

    /// The task as arguments for `rustydash --task`, which runs it as
    /// administrator. `None` for tasks that never need that.
    pub fn arguments(&self) -> Option<Vec<String>> {
        let list = |items: &[&str]| Some(items.iter().map(|s| (*s).to_owned()).collect());
        match self {
            Self::EndTree(all) => {
                let each =
                    all.iter().flat_map(|p| [p.pid.to_string(), p.created.to_string(), p.name.clone()]);
                Some(std::iter::once("end-tree".to_owned()).chain(each).collect())
            }
            Self::EndProcess(p) => list(&["end", &p.pid.to_string(), &p.created.to_string(), &p.name]),
            Self::Service { name, operation } => list(&["service", operation.word(), name]),
            Self::ClearPrintQueue => list(&["clear-print-queue"]),
            #[cfg(feature = "tool-phone")]
            Self::OpenFirewall => list(&["open-firewall"]),
            Self::Clean { target, .. } => list(&["clean", target.word()]),
            Self::SetStartup { entry, enabled } => list(&[
                "startup",
                if *enabled { "enable" } else { "disable" },
                entry.place.word(),
                &entry.name,
            ]),
            _ => None,
        }
    }

    /// The reverse. Accepts nothing but the tasks above.
    pub fn from_arguments(arguments: &[&str]) -> Option<Self> {
        let process = |pid: &str, created: &str, name: &str| {
            Some(Process { pid: pid.parse().ok()?, created: created.parse().ok()?, name: name.into() })
        };
        Some(match arguments {
            ["end", pid, created, name] => Self::EndProcess(process(pid, created, name)?),
            ["end-tree", all @ ..] => match all.as_chunks::<3>() {
                (all @ [_, ..], []) => {
                    Self::EndTree(all.iter().map(|[a, b, c]| process(a, b, c)).collect::<Option<_>>()?)
                }
                _ => return None,
            },
            ["service", operation, name] => {
                Self::Service { name: (*name).into(), operation: Operation::from_word(operation)? }
            }
            #[cfg(feature = "tool-phone")]
            ["open-firewall"] => Self::OpenFirewall,
            ["clear-print-queue"] => Self::ClearPrintQueue,
            ["clean", target] => Self::Clean { target: Target::from_word(target)?, size: 0 },
            ["startup", state @ ("enable" | "disable"), place, name] => {
                Self::SetStartup { entry: Entry::find(place, name)?, enabled: *state == "enable" }
            }
            _ => return None,
        })
    }
}

/// `chrome.exe ×14, helper.exe`; the question has one line for it.
fn named(all: &[Process]) -> String {
    let mut groups: Vec<(&str, usize)> = Vec::new();
    for process in all {
        match groups.iter_mut().find(|(name, _)| *name == process.name) {
            Some((_, count)) => *count += 1,
            None => groups.push((&process.name, 1)),
        }
    }
    let mut names: Vec<String> = groups
        .iter()
        .take(4)
        .map(|(name, count)| if *count == 1 { (*name).to_owned() } else { format!("{name} ×{count}") })
        .collect();
    if groups.len() > names.len() {
        names.push("…".into());
    }
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process() -> Process {
        Process { pid: 12, created: 345, name: "a b.exe".into() }
    }

    #[test]
    fn everything_destructive_asks_first() {
        let service = |operation| Task::Service { name: "Spooler".into(), operation };
        for task in [
            Task::EndProcess(process()),
            Task::EndTree(vec![process()]),
            service(Operation::Stop),
            service(Operation::Restart),
            Task::ClearPrintQueue,
            Task::ShutDown { minutes: 5 },
            Task::Sleep { minutes: 5 },
            Task::EditHosts,
            Task::DeleteEmpty { root: "x".into(), folders: vec!["x".into()] },
            Task::Clean { target: Target::Temp, size: 5 },
            #[cfg(feature = "tool-dupes")]
            Task::RecycleDuplicate { file: "a".into(), twin: "b".into() },
            #[cfg(feature = "tool-smb")]
            Task::Disconnect { name: "Z:".into() },
        ] {
            assert!(task.question().is_some(), "{task:?}");
        }
        assert!(service(Operation::Start).question().is_none());
    }

    #[test]
    fn administrator_tasks_survive_the_command_line() {
        for task in [
            Task::EndProcess(process()),
            Task::EndTree(vec![process(), Process { pid: 13, ..process() }]),
            Task::Service { name: "Print Spooler".into(), operation: Operation::Restart },
            Task::ClearPrintQueue,
            Task::Clean { target: Target::WindowsTemp, size: 0 },
            #[cfg(feature = "tool-phone")]
            Task::OpenFirewall,
        ] {
            let arguments = task.arguments().unwrap();
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            assert_eq!(Task::from_arguments(&arguments), Some(task));
        }
    }

    #[test]
    fn the_question_names_what_ends() {
        let named = |name: &str| Process { name: name.into(), ..process() };
        let mut all = vec![named("a.exe"), named("b.exe"), named("a.exe")];
        let detail = |all: &Vec<Process>| Task::EndTree(all.clone()).question().unwrap().detail;
        assert_eq!(detail(&all), "3 processes: a.exe ×2, b.exe. Unsaved work in them will be lost.");
        all.extend(["c", "d", "e"].map(named));
        assert!(detail(&all).starts_with("6 processes: a.exe ×2, b.exe, c, d, …."), "{}", detail(&all));
    }

    #[test]
    fn nothing_else_runs_as_administrator() {
        assert_eq!(Task::EditHosts.arguments(), None);
        for bad in [
            &["cmd", "/c"][..],
            &[],
            &["service", "delete", "x"],
            &["clean", r"C:\"],
            &["end", "x", "0", "n"],
            &["end-tree"],
            &["end-tree", "1", "2"],
            &["end-tree", "1", "2", "a.exe", "x", "2", "b.exe"],
        ] {
            assert_eq!(Task::from_arguments(bad), None, "{bad:?}");
        }
    }
}
