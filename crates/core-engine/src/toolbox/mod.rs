//! Small support tools, called by typing their name: `port 8080`, `ip`, `qr x`.
//!
//! Nothing here runs until its name is typed. `Toolbox` starts one worker
//! thread on first use, the worker builds a tool on its first call, and both
//! are gone again as soon as the launcher is hidden.
//!
//! Tools only look. Whatever changes something is a [`Task`], which the caller
//! runs after asking the [`Question`] that belongs to it.

mod clean;
mod desk;
mod diag;
mod empty;
mod env;
mod help;
mod hosts;
pub(crate) mod network;
mod note;
mod password;
mod power;
mod print;
pub mod process;
mod services;
mod startup;
mod task;
pub(crate) mod walk;

#[cfg(feature = "tool-bench")]
mod bench;
#[cfg(feature = "tool-devices")]
mod devices;
#[cfg(feature = "tool-disk")]
mod disk;
#[cfg(feature = "tool-dupes")]
mod dupes;
#[cfg(feature = "tool-img2pdf")]
pub(crate) mod img2pdf;
#[cfg(feature = "tool-net-live")]
mod live;
#[cfg(feature = "tool-lock")]
mod lock;
#[cfg(feature = "tool-scan")]
pub(crate) mod neighbors;
#[cfg(feature = "tool-qr")]
pub(crate) mod qr;
#[cfg(feature = "tool-smb")]
mod smb;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use parking_lot::Mutex;

use crate::browse;
use crate::rank::Ranker;

pub use help::help_texts;
pub use task::{Done, Failure, Question, Task};

/// What a tool is given.
pub struct Ask<'a> {
    /// The text after the name.
    pub query: &'a str,
    /// Enter was pressed on "Start": do the slow part now.
    pub started: bool,
    pub env: &'a Environment,
    /// Show something before the tool is done.
    pub report: &'a dyn Fn(Output),
    /// The input changed or the launcher was hidden; stop as soon as possible.
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
}

pub type Find = Box<dyn Fn(&str) -> Vec<String> + Send + Sync>;

/// What the tools need from the app.
pub struct Environment {
    /// Best indexed files for a name.
    pub find: Find,
    pub notes: Mutex<PathBuf>,
    /// Where the program keeps its own files.
    pub data: PathBuf,
}

pub trait Tool: Send {
    fn run(&mut self, ask: &Ask) -> Output;
}

impl<F: FnMut(&Ask) -> Output + Send> Tool for F {
    fn run(&mut self, ask: &Ask) -> Output {
        self(ask)
    }
}

/// A tool as listed; constructing one costs nothing.
pub struct Spec {
    pub name: &'static str,
    pub also: &'static [&'static str],
    pub usage: &'static str,
    pub about: &'static str,
    /// At most four characters.
    pub icon: &'static str,
    /// Run again after this long, for as long as it is on screen.
    live: Option<Duration>,
    build: fn() -> Box<dyn Tool>,
}

impl Spec {
    /// Whether it keeps measuring while it is on screen.
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }
}

const fn spec(
    name: &'static str,
    also: &'static [&'static str],
    usage: &'static str,
    about: &'static str,
    icon: &'static str,
    build: fn() -> Box<dyn Tool>,
) -> Spec {
    Spec { name, also, usage, about, icon, live: None, build }
}

/// Every tool in this build.
pub static SPECS: &[Spec] = &[
    #[cfg(feature = "tool-pdf")]
    spec("pdf", &[], "pdf merge", "Merge, split, compress, sign and protect PDF files", "PDF", || {
        Box::new(desk::pdf)
    }),
    #[cfg(feature = "tool-download")]
    spec(
        "get",
        &["download", "تنزيل", "تحميل", "نزل"],
        "get https://…",
        "Download a file over several connections, and continue it later",
        "GET",
        || Box::new(desk::get),
    ),
    spec("rename", &["تسمية"], "rename", "Rename many files at once, with undo", "ABC", || {
        Box::new(desk::rename)
    }),
    #[cfg(feature = "tool-phone")]
    spec(
        "phone",
        &["send", "receive", "remote", "screen", "هاتف", "جوال", "ارسال", "إرسال", "شاشة", "الشاشة", "تحكم"],
        "phone",
        "Files of this PC on a phone and back, its screen, and scanning",
        "QR",
        || Box::new(desk::phone),
    ),
    spec(
        "sqlite",
        &["db", "قاعدة"],
        r"sqlite D:\data.db",
        "Open, search, change and export SQLite databases",
        "DB",
        || Box::new(desk::sqlite),
    ),
    spec("port", &["منفذ"], "port 8080", "Which program uses a port", "PORT", || Box::new(network::port)),
    spec(
        "diag",
        &["تشخيص"],
        "diag chrome",
        "Everything about a running program: ports, services, what it started",
        "DIAG",
        || Box::new(diag::diag),
    ),
    spec("ip", &[], "ip", "Addresses, adapters and gateway of this PC", "IP", || Box::new(network::ip)),
    #[cfg(feature = "tool-net-live")]
    spec(
        "speed",
        &["سرعة", "السرعة", "نت", "انترنت", "إنترنت"],
        "speed",
        "Download and upload speed of the network, with a graph",
        "NET",
        || Box::new(desk::speed),
    ),
    #[cfg(feature = "tool-net-live")]
    Spec {
        live: Some(Duration::from_secs(1)),
        ..spec("net", &["netstat"], "net", "Live upload, download and busiest programs", "NET", || {
            Box::new(live::Net::default())
        })
    },
    spec("ping", &["بنق"], "ping server", "Is a computer reachable, and how fast", "PING", || {
        Box::new(network::ping)
    }),
    spec("ssh", &[], "ssh alias", "Connect to a host from ~/.ssh/config", "SSH", || Box::new(network::ssh)),
    #[cfg(feature = "tool-scan")]
    spec("arp", &[], "arp", "Devices this PC has talked to: IP, MAC, vendor", "ARP", || {
        Box::new(neighbors::arp)
    }),
    #[cfg(feature = "tool-scan")]
    spec("scan", &[], "scan", "Find all devices on the local network", "ARP", || Box::new(neighbors::scan)),
    #[cfg(feature = "tool-smb")]
    spec("smb", &[], r"smb \\server\share", "Test, open or disconnect a network share", "SMB", || {
        Box::new(smb::smb)
    }),
    #[cfg(feature = "tool-lock")]
    spec(
        "lock",
        &["unlock"],
        r"lock D:\file.xlsx",
        "Which program keeps a file or folder open",
        "LOCK",
        || Box::new(lock::lock),
    ),
    spec(
        "svc",
        &["service", "خدمة"],
        "svc spooler",
        "Start, stop or restart a Windows service",
        "SVC",
        || Box::new(services::svc),
    ),
    spec(
        "startup",
        &["autostart"],
        "startup",
        "Programs and services that start with Windows",
        "RUN",
        || Box::new(startup::startup),
    ),
    spec("spool", &["spooler"], "spool", "Clear a stuck print queue", "PRN", || Box::new(services::spool)),
    spec("print", &["طباعة"], "print report.pdf", "Send a file to a printer", "PRN", || {
        Box::new(print::print)
    }),
    spec("shutdown", &[], "shutdown 30m", "Shut down later", "OFF", || Box::new(power::shutdown)),
    spec("sleep", &[], "sleep 1h", "Sleep later", "OFF", || Box::new(power::sleep)),
    spec("cancel", &[], "cancel", "Cancel a scheduled shutdown or sleep", "OFF", || Box::new(power::cancel)),
    spec("pw", &["password"], "pw 24", "Random password", "PW", || Box::new(password::pw)),
    spec("note", &["ملاحظة"], "note text", "Save a note with the time", "NOTE", || {
        Box::new(note::note)
    }),
    #[cfg(feature = "tool-qr")]
    spec("qr", &[], "qr https://example.com", "Show text as a QR code", "QR", || Box::new(qr::qr)),
    #[cfg(feature = "tool-img2pdf")]
    spec("img2pdf", &[], r"img2pdf D:\Scans", "Merge images into one PDF", "PDF", || {
        Box::new(img2pdf::img2pdf)
    }),
    #[cfg(feature = "tool-disk")]
    spec("disk", &["du"], r"disk D:\", "Free space and largest folders", "DISK", || Box::new(disk::disk)),
    #[cfg(feature = "tool-dupes")]
    spec("dupes", &["duplicates"], r"dupes D:\Photos", "Files that exist more than once", "DUP", || {
        Box::new(dupes::dupes)
    }),
    spec("empty", &[], r"empty D:\Projects", "Find and delete empty folders", "DIR", || {
        Box::new(empty::empty)
    }),
    spec("clean", &["cleanup"], "clean temp", "Free up space: temp files, caches", "CLN", || {
        Box::new(clean::clean)
    }),
    #[cfg(feature = "tool-bench")]
    spec("bench", &[], "bench E:", "Read and write speed of a drive", "DISK", || Box::new(bench::bench)),
    spec("env", &[], "env temp", "Environment variables", "ENV", || Box::new(env::env)),
    spec("pathcheck", &[], "pathcheck", "Duplicate and broken entries in PATH", "ENV", || {
        Box::new(env::path_check)
    }),
    spec("hosts", &[], "hosts", "Show or edit the hosts file, with a backup", "HOST", || {
        Box::new(hosts::hosts)
    }),
    #[cfg(feature = "tool-devices")]
    spec("com", &["serial"], "com", "Serial (COM) ports", "COM", || Box::new(devices::com)),
    #[cfg(feature = "tool-devices")]
    spec("usb", &[], "usb", "Connected USB devices", "USB", || Box::new(devices::usb)),
    spec("?", &["hotkey", "hotkeys", "cheet", "cheat"], "?", "All shortcuts and tools", "?", || {
        Box::new(help::help)
    }),
];

pub fn find(name: &str) -> Option<&'static Spec> {
    SPECS
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name) || s.also.iter().any(|a| a.eq_ignore_ascii_case(name)))
}

/// The tool named by the first word, and the rest of the line.
pub fn parse(input: &str) -> Option<(&'static Spec, &str)> {
    let input = input.trim();
    let (name, query) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    find(name).map(|spec| (spec, query.trim()))
}

/// Tools to suggest while something else is typed.
pub fn suggest(text: &str) -> Vec<(&'static Spec, u32)> {
    let text = text.trim();
    if text.chars().count() < 2 {
        return Vec::new();
    }
    let ranker = Ranker::new(text);
    let mut found: Vec<_> = SPECS
        .iter()
        .filter_map(|spec| {
            let name = std::iter::once(&spec.name).chain(spec.also).filter_map(|n| ranker.keyword(n)).max();
            let about = ranker.keyword(spec.about).map(|s| s.saturating_sub(60));
            Some((spec, name.max(about)?))
        })
        .collect();
    found.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    found
}

/// What happens to a row or menu entry when it is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Nothing,
    Copy(String),
    /// Copy, but keep it out of every clipboard history.
    CopySecret(String),
    CopyPicture(Picture),
    /// Open a file, folder or address.
    Open(String),
    /// Show in its folder.
    Reveal(String),
    /// Continue with this input, and start it when it needs starting.
    Input(String),
    /// Run the slow part of the current tool.
    Start,
    Program {
        file: String,
        arguments: String,
        admin: bool,
    },
    Do(Task),
    /// Open the page for this work, with these files.
    Work(crate::desk::Job, Vec<PathBuf>),
    /// Open the list of downloads, and add this one.
    #[cfg(feature = "tool-download")]
    Download(Option<(String, Option<[u8; 32]>)>),
    /// Open the page that connects a phone, offering these files.
    #[cfg(feature = "tool-phone")]
    Phone(Vec<PathBuf>),
    /// Open the page for databases, with this one.
    Database(Option<PathBuf>),
    /// Open the page with the speed of the network.
    #[cfg(feature = "tool-net-live")]
    Speed,
    /// Give files their old names back.
    UndoRename,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Good,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub effect: Effect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    pub detail: String,
    pub tone: Tone,
    /// Enter.
    pub effect: Effect,
    /// What Enter does, for the footer.
    pub verb: &'static str,
    /// Tab.
    pub more: Vec<Choice>,
}

impl Row {
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            tone: Tone::Plain,
            effect: Effect::Nothing,
            verb: "",
            more: Vec::new(),
        }
    }

    pub fn enter(mut self, verb: &'static str, effect: Effect) -> Self {
        (self.verb, self.effect) = (verb, effect);
        self
    }

    pub fn copy(self, text: impl Into<String>) -> Self {
        self.enter("Copy", Effect::Copy(text.into()))
    }

    pub fn more(mut self, label: impl Into<String>, effect: Effect) -> Self {
        self.more.push(Choice { label: label.into(), effect });
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

/// Square black and white modules, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub size: usize,
    pub dark: Vec<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    pub rows: Vec<Row>,
    /// Shown in the footer instead of the index status.
    pub status: Option<String>,
    pub picture: Option<Picture>,
    /// Only a hint about how to use the tool. Ordinary results for the same
    /// words are then more useful and go first.
    pub hint: bool,
}

impl Output {
    pub fn rows(rows: Vec<Row>) -> Self {
        Self { rows, ..Self::default() }
    }

    pub fn one(row: Row) -> Self {
        Self::rows(vec![row])
    }

    pub fn hint(title: &str, detail: &str) -> Self {
        Self { hint: true, ..Self::one(Row::new(title, detail)) }
    }

    pub fn status(mut self, status: impl Into<String>) -> Self {
        self.status = Some(status.into());
        self
    }

    fn problem(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::one(Row::new(title, detail).tone(Tone::Warning))
    }
}

impl Ask<'_> {
    /// The query as a full path, when it is one.
    fn path(&self) -> Option<PathBuf> {
        browse::expand(self.query, |name| std::env::var(name).ok()).map(PathBuf::from)
    }

    /// An existing folder, or what to tell the user instead.
    fn folder(&self, name: &str) -> Result<PathBuf, Output> {
        match self.path() {
            Some(path) if path.is_dir() => Ok(path),
            Some(path) => Err(Output::problem("Folder not found", path.to_string_lossy())),
            None => {
                let spec = find(name).expect("a listed tool");
                Err(Output::hint(spec.usage, spec.about))
            }
        }
    }

    /// The file or folder that was typed, or indexed ones with that name.
    fn files(&self) -> Vec<String> {
        match self.path() {
            Some(path) if path.exists() => vec![path.to_string_lossy().into_owned()],
            Some(_) => Vec::new(),
            None if self.query.is_empty() => Vec::new(),
            None => (self.env.find)(self.query),
        }
    }

    fn working(&self, text: &str) {
        (self.report)(Output::one(Row::new(text, "")).status(text));
    }
}

struct Job {
    generation: u64,
    token: u64,
    spec: &'static Spec,
    query: String,
    started: bool,
}

pub struct Reply {
    pub generation: u64,
    pub output: Output,
    /// False while the tool is still working on it.
    pub finished: bool,
}

type OnReply = dyn Fn(Reply) + Send + Sync;

/// Runs one tool at a time on a thread that exists only while it is needed.
pub struct Toolbox {
    env: Arc<Environment>,
    reply: Arc<OnReply>,
    jobs: Option<Sender<Job>>,
    /// The job that still matters; any other one stops.
    latest: Arc<AtomicU64>,
}

impl Toolbox {
    pub fn new(env: Environment, reply: impl Fn(Reply) + Send + Sync + 'static) -> Self {
        Self { env: Arc::new(env), reply: Arc::new(reply), jobs: None, latest: Arc::default() }
    }

    pub fn environment(&self) -> &Environment {
        &self.env
    }

    pub fn is_running(&self) -> bool {
        self.jobs.is_some()
    }

    pub fn ask(&mut self, generation: u64, spec: &'static Spec, query: &str, started: bool) {
        let token = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        let jobs = self.jobs.get_or_insert_with(|| {
            let (jobs, incoming) = unbounded();
            let (env, reply, latest) = (self.env.clone(), self.reply.clone(), self.latest.clone());
            std::thread::Builder::new()
                .name("tools".into())
                .spawn(move || work(&incoming, &env, &*reply, &latest))
                .expect("the OS can start a thread");
            jobs
        });
        let _ = jobs.send(Job { generation, token, spec, query: query.into(), started });
    }

    /// Stop the current tool; keep the worker for the next one.
    pub fn cancel(&self) {
        self.latest.fetch_add(1, Ordering::Relaxed);
    }

    /// Stop everything and free all tools.
    pub fn close(&mut self) {
        self.cancel();
        self.jobs = None;
    }
}

fn work(jobs: &Receiver<Job>, env: &Environment, reply: &OnReply, latest: &AtomicU64) {
    let mut built: HashMap<&'static str, Box<dyn Tool>> = HashMap::new();
    let mut next = jobs.recv().ok();
    while let Some(mut job) = next {
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        let current = || latest.load(Ordering::Relaxed) == job.token;
        let send = |output, finished| {
            if current() {
                reply(Reply { generation: job.generation, output, finished });
            }
        };
        if current() {
            let tool = built.entry(job.spec.name).or_insert_with(job.spec.build);
            let output = tool.run(&Ask {
                query: &job.query,
                started: job.started,
                env,
                report: &|output| send(output, false),
                cancelled: &|| !current(),
            });
            send(output, true);
        }
        next = match job.spec.live {
            Some(pause) if current() => match jobs.recv_timeout(pause) {
                Ok(newer) => Some(newer),
                Err(RecvTimeoutError::Timeout) => Some(job),
                Err(RecvTimeoutError::Disconnected) => None,
            },
            _ => jobs.recv().ok(),
        };
    }
}

#[cfg(test)]
pub(crate) fn test_environment(folder: &std::path::Path) -> Environment {
    Environment {
        find: Box::new(|_| Vec::new()),
        notes: Mutex::new(folder.join("notes.txt")),
        data: folder.into(),
    }
}

/// Run a tool once, as the worker would.
#[cfg(test)]
pub(crate) fn run_once(tool: &mut dyn Tool, query: &str, started: bool) -> Output {
    let env = test_environment(&std::env::temp_dir());
    tool.run(&Ask { query, started, env: &env, report: &|_| {}, cancelled: &|| false })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn names_are_unique_and_short() {
        let mut names: Vec<_> = SPECS.iter().flat_map(|s| std::iter::once(&s.name).chain(s.also)).collect();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
        for spec in SPECS {
            assert!(!spec.name.contains(' ') && spec.icon.len() <= 4, "{}", spec.name);
            assert_eq!(parse(spec.usage).map(|(s, _)| s.name), Some(spec.name));
        }
    }

    #[test]
    fn parsing() {
        let parsed = |input| parse(input).map(|(spec, query)| (spec.name, query));
        assert_eq!(parsed(" PORT  8080 "), Some(("port", "8080")));
        assert_eq!(parsed("ip"), Some(("ip", "")));
        assert_eq!(parsed("?"), Some(("?", "")));
        assert_eq!(parsed("password 12"), Some(("pw", "12")));
        for other in ["", "ports", "8080 port", "important", "ip4", "ملف"] {
            assert_eq!(parsed(other), None, "{other}");
        }
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggest("shutd")[0].0.name, "shutdown");
        assert!(suggest("queue").iter().any(|(s, _)| s.name == "spool"));
        assert!(suggest("p").is_empty());
        assert!(suggest("invoice 2026").is_empty());
    }

    #[test]
    fn the_worker_exists_only_while_in_use() {
        let (sender, replies) = unbounded();
        let mut toolbox = Toolbox::new(test_environment(&std::env::temp_dir()), move |reply| {
            let _ = sender.send(reply);
        });
        assert!(!toolbox.is_running());
        toolbox.ask(7, find("pw").unwrap(), "16", false);
        let reply = replies.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((reply.generation, reply.output.rows[0].title.len()), (7, 16));
        assert!(reply.finished);
        toolbox.close();
        assert!(!toolbox.is_running());
        // The thread held the only other reference to the environment.
        let start = Instant::now();
        while Arc::strong_count(&toolbox.env) > 1 {
            assert!(start.elapsed() < Duration::from_secs(5), "the worker is still running");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(feature = "tool-net-live")]
    #[test]
    fn live_tools_stop_when_cancelled() {
        let (sender, replies) = unbounded();
        let mut toolbox = Toolbox::new(test_environment(&std::env::temp_dir()), move |reply| {
            let _ = sender.send(reply);
        });
        toolbox.ask(1, find("net").unwrap(), "", false);
        for _ in 0..2 {
            replies.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        toolbox.cancel();
        while replies.try_recv().is_ok() {}
        assert!(replies.recv_timeout(Duration::from_millis(1600)).is_err());
    }
}
