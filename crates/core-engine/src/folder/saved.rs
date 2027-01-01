//! Saved indexes: folders whose contents are remembered on disk, each in a file
//! of its own, so that a later search does not have to read them again.
//!
//! An index is made and deleted on request only. It is read into memory when
//! it is searched, and brought up to date in the background when it is used
//! after some time. Until that is complete the old one goes on answering, and
//! a server that is away never empties it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::walk::{Catalog, Running, Walk};
use crate::index::{is_within, path_key, same_name};

/// Changes with the format, `Kind` included. Other files are read again.
const MAGIC: &[u8; 8] = b"RDFOLDR1";
const EXTENSION: &str = "folder";
/// More than the longest path needs.
const HEADER_SPACE: u64 = 128 * 1024;
/// Compressed piece by piece, so that all processors can help.
const PIECE: usize = 4 * 1024 * 1024;
/// An index may be this many times older than reading it takes: one that
/// takes a second is renewed often, one that takes half an hour once a day.
const PATIENCE: u32 = 50;
const YOUNGEST: Duration = Duration::from_secs(5 * 60);
const OLDEST: Duration = Duration::from_secs(24 * 60 * 60);
/// Before asking a server again that did not answer.
const RETRY: Duration = Duration::from_secs(5 * 60);

#[derive(Serialize, Deserialize, Clone)]
struct Header {
    root: String,
    /// Seconds since 1970 when reading began.
    made: u64,
    milliseconds: u64,
    items: u64,
    unreadable: u64,
}

/// One saved index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub id: u64,
    pub root: String,
    pub items: usize,
    /// What it takes on disk.
    pub bytes: u64,
    pub made: SystemTime,
    took: Duration,
    /// Differs after every change.
    version: u64,
}

impl Saved {
    /// `path` as seen from the root; empty for the root itself.
    pub(super) fn relative<'p>(&self, path: &'p str) -> &'p str {
        path[self.root.trim_end_matches('\\').len()..].trim_start_matches('\\')
    }

    pub fn age(&self) -> Duration {
        self.made.elapsed().unwrap_or_default()
    }

    fn is_old(&self) -> bool {
        self.age() > (self.took * PATIENCE).clamp(YOUNGEST, OLDEST)
    }
}

/// An index being made or renewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub id: u64,
    pub root: String,
    pub items: usize,
    /// There is none yet.
    pub is_new: bool,
}

/// How something ended that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Ready { root: String, items: usize, is_new: bool },
    Failed { root: String, problem: String, is_new: bool },
}

struct Work {
    progress: Progress,
    running: Arc<Running>,
    /// Nobody asked for it, so nobody is told.
    is_quiet: bool,
    ticket: u64,
}

#[derive(Default)]
struct State {
    /// `None` until somebody looks.
    saved: Option<Vec<Saved>>,
    works: Vec<Work>,
    events: Vec<Event>,
    /// Indexes that could not be renewed lately.
    failed: Vec<(u64, Instant)>,
}

pub struct Library {
    directory: PathBuf,
    state: Mutex<State>,
    versions: AtomicU64,
    /// Numbers of pieces of work, never used twice.
    tickets: AtomicU64,
    on_change: Box<dyn Fn() + Send + Sync>,
}

fn id_of(root: &str) -> u64 {
    path_key(root.trim_end_matches('\\'))
}

impl Library {
    /// `on_change` is called when a list, a progress or an event is new.
    pub fn new(directory: PathBuf, on_change: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            directory,
            state: Mutex::default(),
            versions: AtomicU64::new(1),
            tickets: AtomicU64::new(0),
            on_change: Box::new(on_change),
        })
    }

    /// Goes up whenever an index was added, renewed or deleted.
    pub fn version(&self) -> u64 {
        self.versions.load(Ordering::Acquire)
    }

    fn next_version(&self) -> u64 {
        self.versions.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, Ordering::Relaxed)
    }

    fn file(&self, id: u64) -> PathBuf {
        self.directory.join(format!("{id:016x}.{EXTENSION}"))
    }

    fn with<T>(&self, use_it: impl FnOnce(&mut State, &mut Vec<Saved>) -> T) -> T {
        let mut state = self.state.lock();
        let mut saved = state.saved.take().unwrap_or_else(|| self.look());
        let result = use_it(&mut state, &mut saved);
        state.saved = Some(saved);
        result
    }

    /// Which indexes there are on disk.
    fn look(&self) -> Vec<Saved> {
        let Ok(files) = std::fs::read_dir(&self.directory) else { return Vec::new() };
        let mut saved: Vec<Saved> = files
            .flatten()
            .filter_map(|file| {
                let path = file.path();
                match path.extension()?.to_str()? {
                    EXTENSION => {}
                    // Left behind when the program ended while writing.
                    "new" => {
                        let _ = std::fs::remove_file(&path);
                        return None;
                    }
                    _ => return None,
                }
                let (header, _) = read_header(&path)?;
                let id = id_of(&header.root);
                (path == self.file(id))
                    .then(|| describe(header, id, file.metadata().map_or(0, |m| m.len()), 1))
            })
            .collect();
        sort(&mut saved);
        saved
    }

    /// Every saved index, by path.
    pub fn list(&self) -> Vec<Saved> {
        self.with(|_, saved| saved.clone())
    }

    pub fn get(&self, id: u64) -> Option<Saved> {
        self.with(|_, saved| saved.iter().find(|s| s.id == id).cloned())
    }

    /// The index that knows this folder: its own, or one of a folder above.
    pub fn covering(&self, path: &str) -> Option<Saved> {
        self.with(|_, saved| {
            let covers = saved.iter().filter(|s| is_within(path, &s.root));
            covers.max_by_key(|s| s.root.len()).cloned()
        })
    }

    /// What is being read for this folder right now.
    pub fn progress(&self, path: &str) -> Option<Progress> {
        let state = self.state.lock();
        let covers = state.works.iter().filter(|w| is_within(path, &w.progress.root));
        let work = covers.max_by_key(|w| w.progress.root.len())?;
        Some(work.now())
    }

    pub fn works(&self) -> Vec<Progress> {
        self.state.lock().works.iter().map(Work::now).collect()
    }

    pub fn events(&self) -> Vec<Event> {
        std::mem::take(&mut self.state.lock().events)
    }

    /// Make an index of this folder, or renew it. `running` is a reading of it
    /// that has been started already.
    pub(super) fn create(self: &Arc<Self>, root: &str, running: Option<Arc<Running>>) {
        self.start(root, running, false);
    }

    /// Read everything again.
    pub fn update(self: &Arc<Self>, id: u64) {
        if let Some(saved) = self.get(id) {
            self.start(&saved.root, None, false);
        }
    }

    /// The index is being used: renew it if it has become old.
    pub(super) fn refresh(self: &Arc<Self>, saved: &Saved) {
        if !saved.is_old() {
            return;
        }
        let has_failed = {
            let mut state = self.state.lock();
            state.failed.retain(|(_, at)| at.elapsed() < RETRY);
            state.failed.iter().any(|(id, _)| *id == saved.id)
        };
        if !has_failed {
            self.start(&saved.root, None, true);
        }
    }

    fn start(self: &Arc<Self>, root: &str, running: Option<Arc<Running>>, is_quiet: bool) {
        let id = id_of(root);
        let ticket = self.ticket();
        let running = self.with(|state, saved| {
            if let Some(work) = state.works.iter_mut().find(|w| w.progress.id == id) {
                work.is_quiet &= is_quiet;
                return None;
            }
            let running = running.unwrap_or_else(|| Arc::new(Walk::start(root.into(), true)));
            let is_new = !saved.iter().any(|s| s.id == id);
            let progress = Progress { id, root: root.into(), items: 0, is_new };
            state.works.push(Work { progress, running: running.clone(), is_quiet, ticket });
            Some(running)
        });
        if let Some(running) = running {
            let library = self.clone();
            std::thread::Builder::new()
                .name("folder index".into())
                .spawn(move || library.work(id, ticket, &running))
                .expect("the OS can start a thread");
            (self.on_change)();
        }
    }

    /// Wait for the reading to end and keep what it found.
    fn work(&self, id: u64, ticket: u64, running: &Running) {
        let walk = &running.0;
        let is_wanted = |state: &State| state.works.iter().any(|w| w.ticket == ticket);
        while !walk.is_done() {
            std::thread::sleep(Duration::from_millis(50));
            if !is_wanted(&self.state.lock()) {
                return;
            }
        }
        let problem = walk.problem.lock().clone().or_else(|| walk.lost());
        let written = match problem {
            Some(problem) => Err(problem),
            None => {
                let header = Header {
                    root: walk.root.clone(),
                    made: walk.began.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
                    milliseconds: walk.milliseconds.load(Ordering::Relaxed),
                    items: walk.catalog.read().entries.len() as u64,
                    unreadable: walk.unreadable.load(Ordering::Relaxed) as u64,
                };
                self.write(id, ticket, &header, &walk.catalog.read()).map(|bytes| (header, bytes))
            }
        };
        self.with(|state, saved| {
            let Some(at) = state.works.iter().position(|w| w.ticket == ticket) else {
                // It was cancelled or deleted in the meantime.
                let _ = std::fs::remove_file(self.temporary(id, ticket));
                return;
            };
            let work = state.works.remove(at);
            let root = work.progress.root;
            let done = written.and_then(|(header, bytes)| {
                let kept = std::fs::rename(self.temporary(id, ticket), self.file(id));
                kept.map(|()| (header, bytes)).map_err(|e| e.to_string())
            });
            let event = match done {
                Ok((header, bytes)) => {
                    let items = header.items as usize;
                    saved.retain(|s| s.id != id);
                    saved.push(describe(header, id, bytes, self.next_version()));
                    sort(saved);
                    state.failed.retain(|(failed, _)| *failed != id);
                    Event::Ready { root, items, is_new: work.progress.is_new }
                }
                Err(problem) => {
                    let _ = std::fs::remove_file(self.temporary(id, ticket));
                    state.failed.push((id, Instant::now()));
                    Event::Failed { root, problem, is_new: work.progress.is_new }
                }
            };
            if !work.is_quiet {
                state.events.push(event);
            }
        });
        (self.on_change)();
    }

    /// Stop making or renewing; an index that exists already stays.
    pub fn stop(&self, id: u64) {
        self.state.lock().works.retain(|w| w.progress.id != id);
        (self.on_change)();
    }

    /// Remove the index. The folder itself is not touched.
    pub fn delete(&self, id: u64) -> std::io::Result<()> {
        let result = self.with(|state, saved| {
            state.works.retain(|w| w.progress.id != id);
            match std::fs::remove_file(self.file(id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            saved.retain(|s| s.id != id);
            self.next_version();
            Ok(())
        });
        (self.on_change)();
        result
    }

    /// What is known about `path`, which is the root of the index or below it.
    /// `None` if the file is damaged or that folder is not in it.
    pub(super) fn open(&self, saved: &Saved, path: &str) -> Option<Running> {
        let (header, catalog) = self.load(saved)?;
        let relative = saved.relative(path);
        let catalog = if relative.is_empty() { catalog } else { catalog.below(relative)? };
        Some(Running(Arc::new(Walk::finished(path.into(), catalog, header.unreadable as usize))))
    }

    fn load(&self, saved: &Saved) -> Option<(Header, Catalog)> {
        let file = self.file(saved.id);
        let (header, start) = read_header(&file)?;
        let bytes = std::fs::read(&file).ok()?;
        let unpacked = || {
            let pieces: Vec<&[u8]> = postcard::from_bytes(bytes.get(start..)?).ok()?;
            let unpack = |piece: &&[u8]| miniz_oxide::inflate::decompress_to_vec_zlib(piece).ok();
            let pieces: Option<Vec<Vec<u8>>> = pieces.par_iter().map(unpack).collect();
            postcard::from_bytes(&pieces?.concat()).ok()
        };
        let catalog = unpacked();
        if catalog.is_none() {
            // Useless, and the next reading would find it again.
            let _ = self.delete(saved.id);
        }
        Some((header, catalog?))
    }

    /// One folder of an index has been read again on its own: put it there.
    pub(super) fn replace(self: &Arc<Self>, saved: Saved, running: Arc<Running>) {
        let library = self.clone();
        std::thread::spawn(move || {
            let walk = &running.0;
            let relative = saved.relative(&walk.root);
            let Some((mut header, old)) = library.load(&saved) else { return };
            let Some(catalog) = old.with(relative, &walk.catalog.read()) else { return };
            header.items = catalog.entries.len() as u64;
            let ticket = library.ticket();
            let written = library.write(saved.id, ticket, &header, &catalog);
            let temporary = library.temporary(saved.id, ticket);
            library.with(|_, list| {
                let current = list.iter_mut().find(|s| s.id == saved.id && s.version == saved.version);
                // A whole new one is better still.
                let (Some(current), Ok(bytes)) = (current, written) else {
                    let _ = std::fs::remove_file(&temporary);
                    return;
                };
                if std::fs::rename(&temporary, library.file(saved.id)).is_ok() {
                    *current = describe(header, saved.id, bytes, library.next_version());
                }
            });
            (library.on_change)();
        });
    }

    fn temporary(&self, id: u64, ticket: u64) -> PathBuf {
        self.directory.join(format!("{id:016x}-{ticket}.new"))
    }

    fn write(&self, id: u64, ticket: u64, header: &Header, catalog: &Catalog) -> Result<u64, String> {
        let encode = || -> postcard::Result<Vec<u8>> {
            let body = postcard::to_allocvec(catalog)?;
            let pack = |piece: &[u8]| miniz_oxide::deflate::compress_to_vec_zlib(piece, 3);
            let pieces: Vec<Vec<u8>> = body.par_chunks(PIECE).map(pack).collect();
            let pieces: Vec<&[u8]> = pieces.iter().map(Vec::as_slice).collect();
            let start = postcard::to_extend(header, MAGIC.to_vec())?;
            postcard::to_extend(&pieces, start)
        };
        let bytes = encode().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.directory).map_err(|e| e.to_string())?;
        std::fs::write(self.temporary(id, ticket), &bytes).map_err(|e| e.to_string())?;
        Ok(bytes.len() as u64)
    }
}

impl Work {
    fn now(&self) -> Progress {
        Progress { items: self.running.0.catalog.read().entries.len(), ..self.progress.clone() }
    }
}

fn sort(saved: &mut [Saved]) {
    saved.sort_by_cached_key(|s| s.root.to_lowercase());
}

fn describe(header: Header, id: u64, bytes: u64, version: u64) -> Saved {
    Saved {
        id,
        root: header.root,
        items: header.items as usize,
        bytes,
        made: UNIX_EPOCH + Duration::from_secs(header.made),
        took: Duration::from_millis(header.milliseconds),
        version,
    }
}

/// The header, and where the rest begins.
fn read_header(file: &Path) -> Option<(Header, usize)> {
    let mut bytes = Vec::new();
    std::fs::File::open(file).ok()?.take(HEADER_SPACE).read_to_end(&mut bytes).ok()?;
    let body = bytes.strip_prefix(MAGIC)?;
    let (header, rest) = postcard::take_from_bytes(body).ok()?;
    Some((header, bytes.len() - rest.len()))
}

impl Catalog {
    /// Only what is below this folder, as if it had been read alone.
    fn below(&self, relative: &str) -> Option<Self> {
        let depth = self.folders.iter().find(|f| same_name(&f.path, relative))?.depth;
        let mut part = Self::default();
        part.take(self, |path, old| {
            is_within(path, relative)
                .then(|| (path[relative.len()..].trim_start_matches('\\').into(), old - depth))
        });
        Some(part)
    }

    /// The same, with other contents of this folder.
    fn with(&self, relative: &str, new: &Self) -> Option<Self> {
        let depth = self.folders.iter().find(|f| same_name(&f.path, relative))?.depth;
        let mut all = Self::default();
        all.take(self, |path, depth| (!is_within(path, relative)).then(|| (path.into(), depth)));
        all.take(new, |path, below| Some((super::walk::join(relative, path).into(), below + depth)));
        Some(all)
    }

    /// Copy folders, with the path and depth that `place` gives them, and what
    /// is directly inside them.
    fn take(&mut self, from: &Self, place: impl Fn(&str, u16) -> Option<(Box<str>, u16)>) {
        const NOT_TAKEN: u32 = u32::MAX;
        let ids: Vec<u32> = from
            .folders
            .iter()
            .map(|folder| {
                let Some((path, depth)) = place(&folder.path, folder.depth) else { return NOT_TAKEN };
                self.folders.push(super::walk::Folder { path, depth });
                self.folders.len() as u32 - 1
            })
            .collect();
        for entry in &from.entries {
            let folder = ids[entry.folder as usize];
            if folder != NOT_TAKEN {
                let mut entry = *entry;
                let name = from.name(&entry);
                entry.folder = folder;
                self.push(name, entry);
            }
        }
    }
}
