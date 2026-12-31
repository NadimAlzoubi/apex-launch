//! Downloads over several connections at once.
//!
//! Each layer knows nothing of the ones above it:
//!
//! | File | Task |
//! | --- | --- |
//! | `net` | one request, through the HTTP client of Windows |
//! | `probe` | size, ranges, identity and name of the file |
//! | `plan` | who fetches which bytes, and who takes over from whom |
//! | `climb` | how many connections are worth it |
//! | `limits` | connections of the whole program, shared fairly |
//! | `store` | the unfinished file and the record to continue from |
//! | `verify` | SHA-256 of the result |
//! | `run` | brings them together for one download |
//!
//! Like the rest of the program this uses threads, not `async`: at most
//! 32 connections wait at a time, and without points of suspension no
//! lock can be held across one. Locks are held for a few instructions, never
//! during network or disk work and never while the callback runs.

mod climb;
mod limits;
pub(crate) mod net;
mod plan;
mod probe;
mod run;
mod store;
#[cfg(test)]
mod tests;
mod verify;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

pub use plan::Segment;
pub use verify::{hex, parse as parse_sha256};

use crate::desk::name_of;
use crate::hash::Digest;
use limits::Slots;
use net::Client;
use store::{Place, Record};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Connections for one file; `None` finds out how many are worth it.
    pub connections: Option<usize>,
    /// Connections of all downloads together.
    pub all_connections: usize,
    /// A connection is not worth fewer bytes than this.
    pub smallest: u64,
    /// How often in a row nothing may arrive before a download gives up.
    pub tries: u32,
    /// Before the second try; doubled each time.
    pub pause: Duration,
    /// How long a server may be silent.
    pub patience: Duration,
    /// Between two records on the disk.
    pub save_every: Duration,
    /// How long a number of connections is tried before more are added.
    pub climb_every: Duration,
    /// Between two reports of progress.
    pub report_every: Duration,
}

/// More than this helps nobody and looks like an attack to servers.
pub const MOST_CONNECTIONS: usize = 32;

impl Default for Options {
    fn default() -> Self {
        Self {
            connections: None,
            all_connections: MOST_CONNECTIONS,
            smallest: 256 << 10,
            tries: 8,
            pause: Duration::from_millis(500),
            patience: Duration::from_secs(20),
            save_every: Duration::from_secs(2),
            climb_every: Duration::from_secs(2),
            report_every: Duration::from_millis(200),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub folder: PathBuf,
    /// What the finished file must be.
    pub sha256: Option<Digest>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    BadAddress,
    /// The server said no, with this HTTP status.
    Refused(u16),
    /// No connection, or it broke too often.
    Network(String),
    Untrusted(String),
    /// The file on the server changes again and again.
    KeepsChanging,
    /// Bytes that are needed.
    NoRoom(u64),
    Disk(String),
    /// The SHA-256 that was found instead.
    WrongHash(String),
}

impl std::error::Error for Error {}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadAddress => write!(f, "This is not a web address"),
            Self::Refused(404 | 410) => write!(f, "The file is not on the server"),
            Self::Refused(401 | 403) => write!(f, "The server does not allow this download"),
            Self::Refused(code) => write!(f, "The server answered with error {code}"),
            Self::Network(why) => write!(f, "No connection: {why}"),
            Self::Untrusted(why) => write!(f, "The connection is not safe: {why}"),
            Self::KeepsChanging => write!(f, "The file on the server keeps changing"),
            Self::NoRoom(bytes) => write!(f, "The drive needs {} of free space", crate::os::size(*bytes)),
            Self::Disk(why) => write!(f, "Not saved: {why}"),
            Self::WrongHash(_) => {
                write!(f, "The SHA-256 is different: the file is damaged or not the right one")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Asking the server about the file.
    Looking,
    Running,
    /// Nothing arrives; the next try is at this time.
    Waiting(Instant),
    Verifying,
    Paused,
    Failed(Error),
    Finished,
    /// Given up; nothing is left on the disk.
    Cancelled,
}

impl State {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Looking | Self::Running | Self::Waiting(_) | Self::Verifying)
    }
}

/// What the callback hears about. It must return quickly and may call back in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Numbers have changed; a few times a second.
    Progress,
    /// See `View::state`.
    State(State),
    /// The file on the server is a different one now, so it starts again.
    StartedOver,
}

/// Everything there is to show, as of now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub id: u64,
    pub url: String,
    pub name: String,
    /// The finished file, or the unfinished one until then.
    pub path: Option<PathBuf>,
    pub folder: PathBuf,
    pub state: State,
    pub size: Option<u64>,
    pub done: u64,
    /// Bytes per second over the last seconds.
    pub speed: u64,
    pub connections: usize,
    /// False when the server sends the file only from its beginning.
    pub has_ranges: bool,
    pub segments: Vec<Segment>,
    /// Bytes that were there from an earlier run.
    pub resumed: u64,
    /// How often a connection took over work from another one.
    pub steals: usize,
    /// Checked bytes while verifying.
    pub checked: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Run,
    Pause,
    Cancel,
}

struct Control {
    command: Command,
    /// A thread works on it.
    is_alive: bool,
    /// The last result had the wrong hash; the next try begins at zero.
    is_spoiled: bool,
}

struct Job {
    id: u64,
    request: Request,
    place: Place,
    control: Mutex<Control>,
    /// Signalled at every command and at the end of the thread.
    changed: Condvar,
    view: Mutex<View>,
}

impl Job {
    /// Should the work stop here?
    fn is_stopped(&self) -> bool {
        self.control.lock().command != Command::Run
    }
}

type Notify = dyn Fn(u64, Event) + Send + Sync;

struct Shared {
    options: Options,
    /// The choice for one file; can change while the program runs.
    connections: Mutex<Option<usize>>,
    slots: Arc<Slots>,
    client: Mutex<Option<Arc<Client>>>,
    records: PathBuf,
    notify: Box<Notify>,
}

impl Shared {
    /// Made at the first download, so that the program starts without it.
    fn client(&self) -> Result<Arc<Client>, net::Fault> {
        let mut client = self.client.lock();
        if let Some(client) = &*client {
            return Ok(client.clone());
        }
        let new = Arc::new(Client::new(self.options.all_connections, self.options.patience)?);
        *client = Some(new.clone());
        Ok(new)
    }

    fn set_state(&self, job: &Job, state: State) {
        {
            let mut view = job.view.lock();
            if view.state == state {
                return;
            }
            view.state = state.clone();
            if !matches!(state, State::Running) {
                view.speed = 0;
                view.connections = 0;
            }
        }
        (self.notify)(job.id, Event::State(state));
    }
}

/// All downloads of the program.
pub struct Engine {
    shared: Arc<Shared>,
    jobs: Mutex<Vec<Arc<Job>>>,
    next: AtomicU64,
}

impl Engine {
    /// `records` is a folder for what is needed to continue later. Unfinished
    /// downloads of earlier runs are there at once, paused.
    pub fn new(
        options: Options,
        records: &Path,
        notify: impl Fn(u64, Event) + Send + Sync + 'static,
    ) -> Self {
        let mut options = options;
        options.all_connections = options.all_connections.max(1);
        let engine = Self {
            shared: Arc::new(Shared {
                slots: Slots::new(options.all_connections),
                connections: Mutex::new(options.connections),
                options,
                client: Mutex::new(None),
                records: records.into(),
                notify: Box::new(notify),
            }),
            jobs: Mutex::default(),
            next: AtomicU64::new(1),
        };
        for (place, record) in store::records(records) {
            engine.add(place, &record);
        }
        engine
    }

    fn add(&self, place: Place, record: &Record) -> Arc<Job> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let job = Arc::new(Job {
            id,
            request: Request {
                url: record.url.clone(),
                folder: record.folder.clone(),
                sha256: record.sha256,
            },
            place,
            control: Mutex::new(Control { command: Command::Pause, is_alive: false, is_spoiled: false }),
            changed: Condvar::new(),
            view: Mutex::new(View {
                id,
                url: record.url.clone(),
                name: record.name.clone(),
                path: Some(record.part.clone()).filter(|p| !p.as_os_str().is_empty()),
                folder: record.folder.clone(),
                state: State::Paused,
                size: record.identity.size,
                done: record.done(),
                speed: 0,
                connections: 0,
                has_ranges: true,
                segments: Vec::new(),
                resumed: 0,
                steals: 0,
                checked: 0,
            }),
        });
        self.jobs.lock().push(job.clone());
        job
    }

    /// For downloads that start or continue from now on; see [`Options`].
    pub fn set_connections(&self, connections: Option<usize>) {
        *self.shared.connections.lock() = connections;
    }

    /// Start a download, or go on with the unfinished one of the same address.
    pub fn start(&self, request: Request) -> Result<u64, Error> {
        let url = web_address(&request.url).ok_or(Error::BadAddress)?;
        let same = self.jobs.lock().iter().find_map(|job| {
            let is_same = job.request.url == url
                && job.request.folder == request.folder
                && (request.sha256.is_none() || request.sha256 == job.request.sha256)
                && !matches!(job.view.lock().state, State::Finished | State::Cancelled);
            is_same.then_some(job.id)
        });
        if let Some(id) = same {
            self.resume(id);
            return Ok(id);
        }
        let job = self.add(
            Place::new(&self.shared.records),
            &Record {
                name: url.clone(),
                url,
                folder: request.folder,
                part: PathBuf::new(),
                identity: probe::Identity::default(),
                missing: Vec::new(),
                sha256: request.sha256,
            },
        );
        self.resume(job.id);
        Ok(job.id)
    }

    fn job(&self, id: u64) -> Option<Arc<Job>> {
        self.jobs.lock().iter().find(|j| j.id == id).cloned()
    }

    /// All downloads, the oldest first.
    pub fn views(&self) -> Vec<View> {
        let jobs = self.jobs.lock().clone();
        jobs.iter().map(|j| j.view.lock().clone()).collect()
    }

    pub fn view(&self, id: u64) -> Option<View> {
        self.job(id).map(|j| j.view.lock().clone())
    }

    fn command(&self, id: u64, command: Command) {
        let Some(job) = self.job(id) else { return };
        if matches!(job.view.lock().state, State::Finished | State::Cancelled) {
            return;
        }
        let must_start = {
            let mut control = job.control.lock();
            // Nothing takes back that it was given up.
            if control.command == Command::Cancel {
                return;
            }
            control.command = command;
            let must_start = command != Command::Pause && !control.is_alive;
            control.is_alive |= must_start;
            must_start
        };
        job.changed.notify_all();
        if must_start {
            // At once: whoever asks next must not still see the pause.
            if command == Command::Run {
                self.shared.set_state(&job, State::Looking);
            }
            let shared = self.shared.clone();
            std::thread::spawn(move || run::work(&shared, &job));
        }
    }

    /// Stop, but keep everything for later.
    pub fn pause(&self, id: u64) {
        self.command(id, Command::Pause);
    }

    /// Go on after a pause, an error or a restart of the program.
    pub fn resume(&self, id: u64) {
        self.command(id, Command::Run);
    }

    /// Give up and delete what was downloaded so far.
    pub fn cancel(&self, id: u64) {
        self.command(id, Command::Cancel);
    }

    /// Take a finished or cancelled download off the list. The file stays.
    pub fn forget(&self, id: u64) {
        self.jobs
            .lock()
            .retain(|j| j.id != id || !matches!(j.view.lock().state, State::Finished | State::Cancelled));
    }

    pub fn is_active(&self) -> bool {
        self.jobs.lock().iter().any(|j| j.view.lock().state.is_active())
    }

    /// Pause everything and wait until it is recorded, at most this long.
    pub fn close(&self, patience: Duration) {
        let jobs = self.jobs.lock().clone();
        for job in &jobs {
            self.pause(job.id);
        }
        let end = Instant::now() + patience;
        for job in jobs {
            let mut control = job.control.lock();
            while control.is_alive && !job.changed.wait_until(&mut control, end).timed_out() {}
        }
    }
}

/// `http` and `https` only, without spaces.
pub fn web_address(text: &str) -> Option<String> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://")?;
    let is_web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    let is_clean = !text.contains(|c: char| c.is_whitespace() || c.is_control());
    let has_host = rest.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '[');
    (is_web && is_clean && has_host).then(|| text.to_owned())
}

/// The server, for display.
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.rsplit('@').next().unwrap_or(host)
}

fn disk(error: &std::io::Error) -> Error {
    Error::Disk(match error.raw_os_error() {
        Some(code) => crate::os::describe(code as u32),
        None => error.to_string(),
    })
}

/// Put the complete file in its place, under a name that is still free.
fn finish(part: &Path, folder: &Path, name: &str) -> Result<PathBuf, Error> {
    crate::desk::mark_as_foreign(part);
    let mut tries = 0;
    loop {
        let place = crate::desk::free_place(folder, name);
        match crate::desk::rename::move_file(part, &place) {
            Ok(()) => return Ok(place),
            // Taken since the look, or a virus scanner is still reading.
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(disk(&error)),
        }
    }
}

/// For messages.
pub fn title(view: &View) -> String {
    match &view.path {
        Some(path) if view.state == State::Finished => name_of(path),
        _ => view.name.clone(),
    }
}
