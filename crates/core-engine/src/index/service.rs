//! Background thread that builds the index and keeps it current.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use notify::{RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

use super::scan::Scope;
#[cfg(windows)]
use super::usn::{Checkpoint, Journal};
use super::{Change, Index};
use crate::config::IndexConfig;

const POLL: Duration = Duration::from_millis(1000);
/// While nobody is looking. Changes wait in the journal or queue meanwhile.
const POLL_IDLE: Duration = Duration::from_secs(5);
const SAVE_EVERY: Duration = Duration::from_secs(300);
/// For roots that can be neither journaled nor watched.
const RESCAN_EVERY: Duration = Duration::from_secs(900);
/// Past this many queued changes one full scan is cheaper than single updates.
const MAX_QUEUED: usize = 50_000;
/// With the first name of the program, so that older snapshots stay readable.
const SNAPSHOT_MAGIC: &[u8; 8] = b"APEXIDX1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Updates {
    Journal,
    Watcher,
    /// Neither is available for at least one root; rescanned periodically.
    Periodic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Scanning,
    Ready(Updates),
}

enum Command {
    Rebuild,
    Configure(IndexConfig),
    Active(bool),
    Shutdown,
}

struct Shared {
    index: RwLock<Index>,
    status: Mutex<Status>,
    scanned: AtomicUsize,
    cancel: AtomicBool,
}

/// Handle to the indexer. Dropping it saves the snapshot and stops the thread.
pub struct Indexer {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Indexer {
    /// `on_change` runs on the indexer thread whenever contents or status change.
    pub fn start(config: &IndexConfig, snapshot: PathBuf, on_change: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            index: RwLock::default(),
            status: Mutex::new(Status::Scanning),
            scanned: AtomicUsize::new(0),
            cancel: AtomicBool::new(false),
        });
        let (commands, receiver) = unbounded();
        let mut worker = Worker {
            active: true,
            shared: shared.clone(),
            scope: Scope::new(config),
            use_journal: config.use_usn_journal,
            snapshot,
            on_change: Box::new(on_change),
            commands: receiver,
        };
        let thread = std::thread::Builder::new()
            .name("indexer".into())
            .spawn(move || worker.run())
            .expect("the OS can start a thread");
        Self { shared, commands, thread: Some(thread) }
    }

    pub fn index(&self) -> &RwLock<Index> {
        &self.shared.index
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().clone()
    }

    /// Entries seen by the scan in progress.
    pub fn scanned(&self) -> usize {
        self.shared.scanned.load(Ordering::Relaxed)
    }

    pub fn rebuild(&self) {
        self.send(Command::Rebuild);
    }

    pub fn configure(&self, config: IndexConfig) {
        self.send(Command::Configure(config));
    }

    /// Say whether results are on screen. Becoming active catches up at once.
    pub fn set_active(&self, active: bool) {
        // Not through `send`: this must not cancel a scan.
        let _ = self.commands.send(Command::Active(active));
    }

    fn send(&self, command: Command) {
        // Cancel first. The other way round, the worker may already have taken
        // the command, and what gets cancelled is the scan it asked for.
        self.shared.cancel.store(true, Ordering::SeqCst);
        let _ = self.commands.send(command);
    }
}

impl Drop for Indexer {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        // A scan may have begun in between, and nobody needs it any more.
        self.shared.cancel.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    active: bool,
    shared: Arc<Shared>,
    scope: Scope,
    use_journal: bool,
    snapshot: PathBuf,
    on_change: Box<dyn Fn() + Send>,
    commands: Receiver<Command>,
}

/// Change sources for the current set of roots.
struct Sources {
    #[cfg(windows)]
    journals: BTreeMap<char, Journal>,
    /// Keeps the OS watches alive.
    _watcher: Option<notify::RecommendedWatcher>,
    events: Receiver<notify::Result<notify::Event>>,
    updates: Updates,
}

#[cfg(windows)]
type Checkpoints = BTreeMap<char, Checkpoint>;
#[cfg(not(windows))]
type Checkpoints = BTreeMap<char, ()>;

impl Worker {
    fn run(&mut self) {
        let mut use_snapshot = true;
        // Each pass covers one configuration or rebuild request.
        while self.session(use_snapshot) {
            use_snapshot = false;
        }
    }

    fn set_status(&self, status: Status) {
        *self.shared.status.lock() = status;
        (self.on_change)();
    }

    /// Returns false once shutdown was requested.
    fn session(&mut self, use_snapshot: bool) -> bool {
        self.shared.cancel.store(false, Ordering::Relaxed);
        self.shared.scanned.store(0, Ordering::Relaxed);
        self.set_status(Status::Scanning);

        // Start listening before scanning so that nothing slips in between.
        let mut sources = self.open_sources();
        let mut current = false;
        if use_snapshot && let Some((index, checkpoints)) = self.load_snapshot() {
            // Old results beat none while a rescan runs.
            self.shared.index.write().replace_files(index);
            (self.on_change)();
            current = sources.resume(&checkpoints);
        }
        if !current {
            let index = self.scope.scan_all(&self.shared.scanned, &self.shared.cancel);
            if !self.shared.cancel.load(Ordering::Relaxed) {
                self.shared.index.write().replace_files(index);
            }
        }
        if !self.shared.cancel.load(Ordering::Relaxed) {
            self.apply(&mut sources);
            self.set_status(Status::Ready(sources.updates));
            self.save_snapshot(&sources);
        }
        self.follow(&mut sources)
    }

    fn follow(&mut self, sources: &mut Sources) -> bool {
        let mut last_save = Instant::now();
        let last_scan = last_save;
        let mut unsaved = false;
        loop {
            match self.commands.recv_timeout(if self.active { POLL } else { POLL_IDLE }) {
                Ok(Command::Active(active)) => {
                    self.active = active;
                    if !active {
                        continue;
                    }
                }
                Ok(Command::Rebuild) => return true,
                Ok(Command::Configure(config)) => {
                    self.scope = Scope::new(&config);
                    self.use_journal = config.use_usn_journal;
                    return true;
                }
                Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                    if unsaved {
                        self.save_snapshot(sources);
                    }
                    return false;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            match self.apply(sources) {
                Applied::Nothing => {}
                Applied::Changes => {
                    unsaved = true;
                    (self.on_change)();
                }
                Applied::LostTrack => return true,
            }
            if sources.updates == Updates::Periodic && last_scan.elapsed() > RESCAN_EVERY {
                return true;
            }
            if unsaved && last_save.elapsed() > SAVE_EVERY {
                self.save_snapshot(sources);
                (last_save, unsaved) = (Instant::now(), false);
            }
        }
    }

    fn apply(&self, sources: &mut Sources) -> Applied {
        let Some(changes) = sources.changes() else { return Applied::LostTrack };
        if changes.len() > MAX_QUEUED {
            return Applied::LostTrack;
        }
        let in_scope = |path: &str| self.scope.roots.iter().any(|r| super::is_within(path, r));
        let mut relevant = false;
        for change in &changes {
            let (Change::Path(path) | Change::Folder(path)) = change;
            if !in_scope(path) {
                continue;
            }
            relevant = true;
            match change {
                Change::Path(_) => self.scope.refresh(path, &self.shared.cancel, &self.shared.index),
                Change::Folder(_) => self.scope.refresh_folder(path, &self.shared.cancel, &self.shared.index),
            }
        }
        if relevant { Applied::Changes } else { Applied::Nothing }
    }

    fn open_sources(&self) -> Sources {
        let mut updates = Updates::Journal;
        #[cfg(windows)]
        let mut journals = BTreeMap::new();
        let mut watched: Vec<&String> = Vec::new();
        for root in &self.scope.roots {
            #[cfg(windows)]
            if self.use_journal
                && let [letter, b':', ..] = root.as_bytes()
            {
                let letter = char::from(letter.to_ascii_uppercase());
                if journals.contains_key(&letter) {
                    continue;
                }
                if let Ok(journal) = Journal::open(letter) {
                    journals.insert(letter, journal);
                    continue;
                }
            }
            watched.push(root);
        }

        let (sender, events) = unbounded();
        let mut watcher = None;
        if !watched.is_empty() {
            updates = Updates::Watcher;
            watcher = notify::recommended_watcher(move |event| {
                let _ = sender.send(event);
            })
            .ok();
            for root in watched {
                let ok = watcher
                    .as_mut()
                    .is_some_and(|w| w.watch(Path::new(root), RecursiveMode::Recursive).is_ok());
                if !ok {
                    updates = Updates::Periodic;
                }
            }
        }
        Sources {
            #[cfg(windows)]
            journals,
            _watcher: watcher,
            events,
            updates,
        }
    }

    fn load_snapshot(&self) -> Option<(Index, Checkpoints)> {
        let bytes = std::fs::read(&self.snapshot).ok()?;
        let body = bytes.strip_prefix(SNAPSHOT_MAGIC)?;
        let (saved, body): (Header, _) = postcard::take_from_bytes(body).ok()?;
        if saved.fingerprint != self.scope.fingerprint {
            return None;
        }
        let mut index: Index = postcard::from_bytes(body).ok()?;
        index.rebuild_lookup();
        Some((index, saved.checkpoints))
    }

    /// The snapshot is only a cache, so failing to write it is not an error.
    fn save_snapshot(&self, sources: &Sources) {
        let header =
            Header { fingerprint: self.scope.fingerprint.clone(), checkpoints: sources.checkpoints() };
        let encode = || -> postcard::Result<Vec<u8>> {
            let bytes = postcard::to_extend(&header, SNAPSHOT_MAGIC.to_vec())?;
            postcard::to_extend(&*self.shared.index.read(), bytes)
        };
        let Ok(bytes) = encode() else { return };
        let temporary = self.snapshot.with_extension("new");
        if let Some(parent) = self.snapshot.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&temporary, bytes).is_ok() {
            let _ = std::fs::rename(&temporary, &self.snapshot);
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    fingerprint: String,
    checkpoints: Checkpoints,
}

enum Applied {
    Nothing,
    Changes,
    LostTrack,
}

impl Sources {
    /// Continue every journal from a snapshot. False means a scan is needed.
    fn resume(&mut self, checkpoints: &Checkpoints) -> bool {
        #[cfg(windows)]
        {
            self.updates == Updates::Journal
                && self.journals.iter_mut().all(|(letter, journal)| {
                    checkpoints.get(letter).is_some_and(|c| journal.resume(*c).is_ok())
                })
        }
        #[cfg(not(windows))]
        {
            let _ = checkpoints;
            false
        }
    }

    fn checkpoints(&self) -> Checkpoints {
        #[cfg(windows)]
        return self.journals.iter().map(|(letter, journal)| (*letter, journal.checkpoint())).collect();
        #[cfg(not(windows))]
        return Checkpoints::new();
    }

    /// `None` when changes were lost and only a full scan can recover.
    fn changes(&mut self) -> Option<Vec<Change>> {
        let mut changes = Vec::new();
        #[cfg(windows)]
        for journal in self.journals.values_mut() {
            changes.extend(journal.changes().ok()?);
        }
        for event in self.events.try_iter() {
            let event = event.ok()?;
            if event.need_rescan() {
                return None;
            }
            if matches!(
                event.kind,
                notify::EventKind::Create(_)
                    | notify::EventKind::Remove(_)
                    | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                    | notify::EventKind::Any
            ) {
                changes.extend(
                    event.paths.iter().filter_map(|p| p.to_str()).map(|p| Change::Path(p.to_owned())),
                );
            }
        }
        Some(changes)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::filters::Filter;
    use std::collections::HashMap;
    use std::fs;

    fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn has(indexer: &Indexer, name: &str) -> bool {
        let index = indexer.index().read();
        index.search(name, &Filter::default(), 50, &HashMap::new()).iter().any(|h| h.name == name)
    }

    fn ready(indexer: &Indexer) -> bool {
        matches!(indexer.status(), Status::Ready(_))
    }

    fn live_updates(use_usn_journal: bool) {
        let dir = tempfile::tempdir().unwrap();
        // Journal paths are canonical; the temp path may use 8.3 names.
        let root = dir.path().canonicalize().unwrap();
        let root = PathBuf::from(root.to_str().unwrap().trim_start_matches(r"\\?\"));
        let files = root.join("files");
        fs::create_dir(&files).unwrap();
        fs::write(files.join("before.txt"), "").unwrap();
        let config = IndexConfig { roots: vec![files.clone()], use_usn_journal, ..IndexConfig::default() };
        let snapshot = root.join("index.bin");

        let indexer = Indexer::start(&config, snapshot.clone(), || {});
        wait_until("first scan", || ready(&indexer));
        eprintln!("journal requested: {use_usn_journal}, status: {:?}", indexer.status());
        assert!(has(&indexer, "before.txt"));
        if !use_usn_journal {
            assert_eq!(indexer.status(), Status::Ready(Updates::Watcher));
        }

        fs::create_dir(files.join("sub")).unwrap();
        fs::write(files.join("sub/created.txt"), "").unwrap();
        wait_until("created file", || has(&indexer, "created.txt"));
        fs::rename(files.join("sub"), files.join("renamed")).unwrap();
        wait_until("renamed folder", || has(&indexer, "renamed") && !has(&indexer, "sub"));
        wait_until("contents of the renamed folder", || has(&indexer, "created.txt"));
        // Out of sight, and caught up with as soon as it is needed.
        indexer.set_active(false);
        fs::write(files.join("hidden.txt"), "").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        indexer.set_active(true);
        let start = Instant::now();
        wait_until("change made while inactive", || has(&indexer, "hidden.txt"));
        assert!(start.elapsed() < POLL_IDLE / 2);
        fs::remove_file(files.join("before.txt")).unwrap();
        wait_until("deleted file", || !has(&indexer, "before.txt"));

        // Changes made while the app is not running are picked up on restart.
        drop(indexer);
        assert!(snapshot.exists());
        fs::write(files.join("offline.txt"), "").unwrap();
        fs::remove_dir_all(files.join("renamed")).unwrap();
        let indexer = Indexer::start(&config, snapshot, || {});
        wait_until("restart", || ready(&indexer));
        assert!(has(&indexer, "offline.txt") && !has(&indexer, "created.txt"));

        let empty = root.join("empty");
        fs::create_dir(&empty).unwrap();
        indexer.configure(IndexConfig { roots: vec![empty], ..config });
        wait_until("new roots", || ready(&indexer) && indexer.index().read().is_empty());
    }

    /// A request must stop the scan before it, never the one it asks for.
    #[test]
    fn every_change_of_folders_is_carried_out() {
        let dir = tempfile::tempdir().unwrap();
        let folders = ["one", "two"].map(|name| {
            let folder = dir.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join(format!("{name}.txt")), "").unwrap();
            folder
        });
        let config = |i: usize| IndexConfig {
            roots: vec![folders[i % 2].clone()],
            use_usn_journal: false,
            ..IndexConfig::default()
        };
        let indexer = Indexer::start(&config(0), dir.path().join("index.bin"), || {});
        for i in 1..150 {
            indexer.configure(config(i));
            let name = ["one.txt", "two.txt"][i % 2];
            wait_until("the other folder", || ready(&indexer) && has(&indexer, name));
        }
    }

    #[test]
    fn follows_changes_with_journal_when_permitted() {
        live_updates(true);
    }

    #[test]
    fn follows_changes_with_watcher() {
        live_updates(false);
    }
}
