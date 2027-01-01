//! Searching one folder, on a local drive or a network share.
//!
//! The folder is read once, and every letter typed after that is answered from
//! memory. Results appear while reading is still going on. Nothing runs before
//! the first question, and the memory is freed soon after the last one.
//!
//! A folder with a saved index is not read first: see `saved`.

pub mod contents;
mod forms;
mod pdf;
mod query;
pub mod saved;
mod walk;

use std::cmp::Reverse;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, unbounded};
use parking_lot::Mutex;
use rayon::prelude::*;

use crate::browse;
use crate::filters::Kind;
use crate::index::{self, Hit};
use crate::os;
use contents::{Place, Text};
#[cfg(feature = "tool-phone")]
pub(crate) use query::dos_time;
use query::{Conditions, Matcher};
pub use query::{Order, Query, What, date};
use saved::{Library, Saved};
use walk::{Catalog, Running, Walk, join};

/// Entries compared before looking whether something else is wanted.
const SLICE: usize = 128 * 1024;
const CHUNK: usize = 4096;
const TICK: Duration = Duration::from_millis(40);
/// Keep quiet about "nothing found yet" for this long.
const PATIENCE: Duration = Duration::from_millis(150);
/// Reading files starts when typing pauses.
const PAUSE: Duration = Duration::from_millis(180);
/// How long the folder stays in memory after the window has closed.
const KEEP: Duration = Duration::from_secs(60);

pub struct Reply {
    pub generation: u64,
    pub hits: Vec<Hit>,
    pub status: Status,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub running: bool,
    /// Why the folder cannot be read at all.
    pub problem: Option<String>,
    pub items: usize,
    pub matches: usize,
    /// Files looked into.
    pub read: usize,
    pub unreadable: usize,
    pub elapsed: Duration,
}

enum Command {
    Ask {
        generation: u64,
        query: Query,
        reload: bool,
    },
    /// Make a saved index of this folder.
    Save(String),
    Rest,
}

type OnReply = Arc<dyn Fn(Reply) + Send + Sync>;

/// The folder meant by typed text: absolute, without variables or dots.
pub fn root(input: &str) -> Option<String> {
    let path = browse::expand(input, |name| std::env::var(name).ok())?;
    let path = std::path::absolute(&path).ok()?.into_os_string().into_string().ok()?;
    let short = path.trim_end_matches('\\');
    // "D:" alone would mean the current folder of that drive.
    Some(if short.ends_with(':') { format!("{short}\\") } else { short.into() }).filter(|p| p.len() > 2)
}

pub struct FolderSearch {
    commands: Option<Sender<Command>>,
    on_reply: OnReply,
    library: Arc<Library>,
}

impl FolderSearch {
    pub fn new(library: Arc<Library>, on_reply: impl Fn(Reply) + Send + Sync + 'static) -> Self {
        Self { commands: None, on_reply: Arc::new(on_reply), library }
    }

    /// Search, replacing the previous question. `reload` reads the folder again.
    pub fn ask(&mut self, generation: u64, query: Query, reload: bool) {
        self.send(Command::Ask { generation, query, reload });
    }

    /// Make a saved index of this folder. What was read of it so far is used,
    /// and it goes on behind a hidden window.
    pub fn save(&mut self, root: &str) {
        self.send(Command::Save(root.into()));
    }

    fn send(&mut self, mut command: Command) {
        if let Some(commands) = &self.commands {
            match commands.send(command) {
                Ok(()) => return,
                // It ended after a rest.
                Err(unsent) => command = unsent.0,
            }
        }
        let (sender, receiver) = unbounded();
        let _ = sender.send(command);
        self.commands = Some(sender);
        let (on_reply, library) = (self.on_reply.clone(), self.library.clone());
        std::thread::Builder::new()
            .name("folder search".into())
            .spawn(move || {
                Worker {
                    commands: receiver,
                    on_reply,
                    library,
                    seen: None,
                    loaded: None,
                    loading: None,
                    job: None,
                    answered: None,
                }
                .run()
            })
            .expect("the OS can start a thread");
    }

    /// The window is hidden: stop, and forget everything a little later.
    pub fn rest(&self) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Rest);
        }
    }
}

struct Worker {
    commands: Receiver<Command>,
    on_reply: OnReply,
    library: Arc<Library>,
    /// The saved index that was last considered for the folder.
    seen: Option<Saved>,
    /// Answers questions, and may still be growing.
    loaded: Option<Arc<Running>>,
    /// A newer reading of the same folder, which replaces it when complete.
    loading: Option<Arc<Running>>,
    job: Option<Job>,
    /// The last finished question, asked again after a reload.
    answered: Option<(u64, Query)>,
}

/// One question being answered.
struct Job {
    generation: u64,
    query: Query,
    order: Order,
    conditions: Conditions,
    matcher: Matcher,
    started: Instant,
    /// Entries looked at so far.
    at: usize,
    best: Vec<Candidate>,
    matches: usize,
    reader: Option<Reader>,
    sent: Option<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct Candidate {
    entry: u32,
    score: u32,
}

impl Worker {
    fn run(mut self) {
        let mut resting = false;
        loop {
            let command = if resting {
                self.commands.recv_timeout(KEEP)
            } else if self.job.is_some() || self.loading.is_some() {
                match self.commands.try_recv() {
                    Ok(command) => Ok(command),
                    Err(TryRecvError::Empty) => Err(RecvTimeoutError::Timeout),
                    Err(TryRecvError::Disconnected) => Err(RecvTimeoutError::Disconnected),
                }
            } else {
                self.commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match command {
                Ok(Command::Rest) => {
                    self.job = None;
                    self.answered = None;
                    self.loading = None;
                    // An unfinished reading would go on behind a hidden window.
                    self.loaded.take_if(|l| !l.0.is_done());
                    resting = true;
                }
                Ok(Command::Ask { generation, query, reload }) => {
                    // Things may have changed while the window was closed.
                    self.ask(generation, query, reload, resting);
                    resting = false;
                }
                Ok(Command::Save(root)) => {
                    let running = self
                        .loaded
                        .clone()
                        .filter(|w| w.0.root == root && w.0.subfolders && w.0.problem.lock().is_none());
                    self.library.create(&root, running);
                }
                Err(RecvTimeoutError::Timeout) if !resting => self.step(),
                Err(_) => return,
            }
        }
    }

    fn ask(&mut self, generation: u64, query: Query, reload: bool, rested: bool) {
        let fits = |w: &Arc<Running>| w.0.root == query.root && w.0.subfolders == query.subfolders;
        let start = || Some(Arc::new(Walk::start(query.root.clone(), query.subfolders)));
        self.loading.take_if(|w| !fits(w));
        // A folder that could not be read is tried again.
        let mut usable = self.loaded.as_ref().is_some_and(|w| fits(w) && w.0.problem.lock().is_none());
        // One folder alone is read faster than an index of it.
        let saved = if query.subfolders { self.library.covering(&query.root) } else { None };
        if let Some(saved) = &saved
            && (!usable || self.seen.as_ref() != Some(saved))
            && let Some(walk) = self.library.open(saved, &query.root)
        {
            self.loaded = Some(Arc::new(walk));
            usable = true;
        }
        self.seen = saved;
        if !usable {
            self.loaded = start();
            self.loading = None;
        } else if let Some(saved) = &self.seen {
            // The index is renewed in its own time; only this part is, if the
            // folder is somewhere below.
            if !reload {
                self.library.refresh(saved);
            } else if saved.relative(&query.root).is_empty() {
                self.library.update(saved.id);
            } else if self.loading.is_none() {
                self.loading = start();
            }
        } else if (reload || rested) && self.loading.is_none() {
            self.loading = start();
        }
        self.job = Some(Job::new(generation, query));
    }

    fn step(&mut self) {
        if self.loading.as_ref().is_some_and(|w| w.0.is_done()) {
            // Unless the server has gone away in the meantime.
            if let Some(new) = self.loading.take().filter(|w| w.0.problem.lock().is_none()) {
                if let Some(saved) = self
                    .seen
                    .clone()
                    .filter(|s| index::is_within(&new.0.root, &s.root) && !s.relative(&new.0.root).is_empty())
                    && new.0.subfolders
                    && new.0.lost().is_none()
                {
                    self.library.replace(saved, new.clone());
                }
                self.loaded = Some(new);
                if let Some(job) = &mut self.job {
                    job.restart();
                } else if let Some((generation, query)) = self.answered.take() {
                    self.job = Some(Job::new(generation, query));
                }
            }
        }
        let (Some(job), Some(walk)) = (&mut self.job, &self.loaded) else {
            std::thread::sleep(TICK);
            return;
        };
        let (finished, reply) = job.step(&walk.0, &self.commands);
        if let Some(reply) = reply {
            (self.on_reply)(reply);
        }
        if finished {
            self.answered = self.job.take().map(|j| (j.generation, j.query));
        }
    }
}

impl Job {
    fn new(generation: u64, query: Query) -> Self {
        let conditions = Conditions::new(&query);
        let matcher = Matcher::new(if query.contents { "" } else { &conditions.text });
        Self {
            generation,
            order: if query.order == Order::Match { conditions.natural_order() } else { query.order },
            query,
            conditions,
            matcher,
            started: Instant::now(),
            at: 0,
            best: Vec::new(),
            matches: 0,
            reader: None,
            sent: None,
        }
    }

    fn restart(&mut self) {
        *self = Self::new(self.generation, self.query.clone());
    }

    /// Do a little, and report when there is something new to show.
    fn step(&mut self, walk: &Arc<Walk>, commands: &Receiver<Command>) -> (bool, Option<Reply>) {
        let text = if self.query.contents { Text::new(&self.conditions.text) } else { None };
        // "Done" first: whatever was found before it is then visible below.
        let is_read = walk.is_done();
        let finished = if self.query.contents && text.is_some() {
            if self.reader.is_none() {
                if self.started.elapsed() < PAUSE {
                    std::thread::sleep(Duration::from_millis(10));
                    return (false, None);
                }
                let conditions = Conditions::new(&self.query);
                self.reader =
                    text.map(|text| Reader::start(walk.clone(), conditions, text, self.query.limit));
            }
            let finished = self.reader.as_ref().is_some_and(Reader::is_done);
            self.matches = self.reader.as_ref().map_or(0, |r| r.0.found.lock().len());
            finished
        } else {
            let length = walk.catalog.read().entries.len();
            while self.at < length && commands.is_empty() {
                let to = length.min(self.at + SLICE);
                self.look_at(&walk.catalog.read(), self.at..to);
                self.at = to;
            }
            is_read && self.at == length
        };
        let elapsed = self.started.elapsed();
        let items = walk.catalog.read().entries.len();
        let state = (items, self.matches);
        let is_early = self.matches == 0 && elapsed < PATIENCE;
        if !finished && (self.sent == Some(state) || is_early || !commands.is_empty()) {
            std::thread::sleep(Duration::from_millis(5));
            return (false, None);
        }
        let first = self.sent.replace(state).is_none();
        let reply = Reply {
            generation: self.generation,
            hits: self.hits(walk),
            status: Status {
                running: !finished,
                problem: walk.problem.lock().clone(),
                items,
                matches: self.matches,
                read: self.reader.as_ref().map_or(0, |r| r.0.read.load(Ordering::Relaxed)),
                unreadable: walk.unreadable.load(Ordering::Relaxed),
                elapsed,
            },
        };
        if !finished {
            // Often enough to look live, rarely enough to leave time for reading.
            std::thread::sleep(if first { Duration::from_millis(15) } else { TICK });
        }
        (finished, Some(reply))
    }

    fn look_at(&mut self, catalog: &Catalog, range: std::ops::Range<usize>) {
        // Without any wish, the folder itself is shown, not all that is in it.
        let only_top = self.conditions.is_empty() && self.order == Order::Match;
        let (conditions, matcher) = (&self.conditions, &self.matcher);
        let from = range.start;
        let found: Vec<Candidate> = catalog.entries[range]
            .par_chunks(CHUNK)
            .enumerate()
            .flat_map_iter(|(chunk, entries)| {
                let mut matcher = matcher.clone();
                let first = (from + chunk * CHUNK) as u32;
                (first..).zip(entries).filter_map(move |(index, entry)| {
                    if (only_top && entry.folder != 0) || !conditions.accept(entry, catalog.name(entry)) {
                        return None;
                    }
                    matcher.score(catalog, entry).map(|score| Candidate { entry: index, score })
                })
            })
            .collect();
        self.matches += found.len();
        self.best.extend(found);
        self.sort(catalog);
    }

    /// Keep the best, in order.
    fn sort(&mut self, catalog: &Catalog) {
        let order = self.order;
        let key = |c: &Candidate| {
            let entry = &catalog.entries[c.entry as usize];
            let first = match order {
                Order::Match => u64::from(c.score),
                Order::Newest => entry.modified,
                Order::Largest => entry.size,
                Order::Name => 0,
            };
            let depth = if order == Order::Name { 0 } else { catalog.folders[entry.folder as usize].depth };
            (Reverse(first), depth, entry.kind != Kind::Folder)
        };
        let compare = |a: &Candidate, b: &Candidate| {
            let name = |c: &Candidate| catalog.name(&catalog.entries[c.entry as usize]);
            key(a).cmp(&key(b)).then_with(|| {
                let (a, b) = (name(a), name(b));
                a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
            })
        };
        let limit = self.query.limit;
        if self.best.len() > limit && limit > 0 {
            self.best.select_nth_unstable_by(limit - 1, compare);
            self.best.truncate(limit);
        }
        self.best.sort_unstable_by(compare);
    }

    fn hits(&mut self, walk: &Walk) -> Vec<Hit> {
        let catalog = walk.catalog.read();
        if let Some(reader) = &self.reader {
            let mut found: Vec<(Candidate, Place)> = reader
                .0
                .found
                .lock()
                .iter()
                .map(|(entry, place)| (Candidate { entry: *entry, score: 0 }, place.clone()))
                .collect();
            if self.order != Order::Match {
                self.best = found.iter().map(|(c, _)| *c).collect();
                self.sort(&catalog);
                let position = |c: &Candidate| self.best.iter().position(|b| b.entry == c.entry);
                found.sort_by_key(|(c, _)| position(c));
            }
            return found
                .into_iter()
                .map(|(c, place)| {
                    let at = if place.line > 0 { format!("{}: ", place.line) } else { String::new() };
                    let folder = &catalog.folders[catalog.entries[c.entry as usize].folder as usize].path;
                    let folder =
                        if folder.is_empty() { String::new() } else { format!("{}  ·  ", end_of(folder)) };
                    hit(walk, &catalog, c, format!("{folder}{at}{}", place.text), Vec::new())
                })
                .collect();
        }
        let best = self.best.clone();
        best.into_iter()
            .map(|c| {
                let entry = &catalog.entries[c.entry as usize];
                let mut detail = vec![catalog.folders[entry.folder as usize].path.to_string()];
                if entry.kind != Kind::Folder {
                    detail.push(os::size(entry.size));
                }
                detail.push(query::date(entry.modified));
                detail.retain(|d| !d.is_empty());
                let highlight = self.matcher.highlight(catalog.name(entry));
                hit(walk, &catalog, c, detail.join("  ·  "), highlight)
            })
            .collect()
    }
}

/// The last part of a long path, so that there is room for more.
fn end_of(path: &str) -> String {
    let long = path.chars().count().saturating_sub(32);
    if long == 0 { path.into() } else { format!("…{}", path.chars().skip(long).collect::<String>()) }
}

fn path_of(walk: &Walk, catalog: &Catalog, entry: u32) -> String {
    let entry = &catalog.entries[entry as usize];
    join(&join(&walk.root, &catalog.folders[entry.folder as usize].path), catalog.name(entry))
}

fn hit(walk: &Walk, catalog: &Catalog, found: Candidate, detail: String, highlight: Vec<u32>) -> Hit {
    let entry = &catalog.entries[found.entry as usize];
    Hit {
        name: catalog.name(entry).into(),
        path: path_of(walk, catalog, found.entry),
        kind: entry.kind,
        score: found.score,
        highlight,
        detail,
    }
}

/// Threads that look inside files, while the folder may still be being read.
struct Reader(Arc<Reading>);

struct Reading {
    walk: Arc<Walk>,
    conditions: Conditions,
    text: Text,
    limit: usize,
    next: AtomicUsize,
    read: AtomicUsize,
    threads: AtomicUsize,
    cancelled: AtomicBool,
    found: Mutex<Vec<(u32, Place)>>,
}

impl Reader {
    fn start(walk: Arc<Walk>, conditions: Conditions, text: Text, limit: usize) -> Self {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let threads = if walk.is_remote { 24 } else { cores.clamp(2, 16) };
        let reading = Arc::new(Reading {
            walk,
            conditions,
            text,
            limit,
            next: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            threads: AtomicUsize::new(threads),
            cancelled: AtomicBool::new(false),
            found: Mutex::new(Vec::new()),
        });
        for _ in 0..threads {
            let reading = reading.clone();
            std::thread::spawn(move || {
                reading.work();
                reading.threads.fetch_sub(1, Ordering::Release);
            });
        }
        Self(reading)
    }

    fn is_done(&self) -> bool {
        self.0.threads.load(Ordering::Acquire) == 0
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Reading {
    fn work(&self) {
        let mut buffer = Vec::new();
        let is_cancelled = || self.cancelled.load(Ordering::Relaxed);
        while !is_cancelled() {
            let Some((index, path, name, size)) = self.next_file() else { return };
            let place = self.text.find_in(&walk::extended(&path), &name, size, &mut buffer, &is_cancelled);
            self.read.fetch_add(1, Ordering::Relaxed);
            // One huge line must not stay in memory until the end.
            if buffer.capacity() > 8 * 1024 * 1024 {
                buffer = Vec::new();
            }
            if let Some(place) = place {
                let mut found = self.found.lock();
                if found.len() >= self.limit {
                    self.cancelled.store(true, Ordering::Relaxed);
                    return;
                }
                found.push((index, place));
            }
        }
    }

    fn next_file(&self) -> Option<(u32, String, String, u64)> {
        loop {
            let is_read = self.walk.is_done();
            {
                let catalog = self.walk.catalog.read();
                loop {
                    let index = self.next.load(Ordering::Relaxed);
                    let Some(entry) = catalog.entries.get(index) else { break };
                    if self
                        .next
                        .compare_exchange(index, index + 1, Ordering::Relaxed, Ordering::Relaxed)
                        .is_err()
                    {
                        continue;
                    }
                    let name = catalog.name(entry);
                    if entry.is_local
                        && entry.size > 0
                        && contents::is_searchable(entry.kind, name)
                        && self.conditions.accept(entry, name)
                    {
                        let path = path_of(&self.walk, &catalog, index as u32);
                        return Some((index as u32, path, name.into(), entry.size));
                    }
                }
            }
            if is_read || self.cancelled.load(Ordering::Relaxed) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn query(root: &Path, text: &str) -> Query {
        Query {
            root: super::root(root.to_str().unwrap()).unwrap(),
            text: text.into(),
            what: What::All,
            subfolders: true,
            contents: false,
            order: Order::Match,
            limit: 100,
        }
    }

    struct Asked {
        library: Arc<Library>,
        search: FolderSearch,
        replies: Receiver<Reply>,
        generation: u64,
    }

    impl Asked {
        fn new() -> Self {
            Self::with(&std::env::temp_dir().join("rustydash no indexes"))
        }

        /// With saved indexes in this folder.
        fn with(indexes: &Path) -> Self {
            let (sender, replies) = unbounded();
            let library = Library::new(indexes.into(), || {});
            let search = FolderSearch::new(library.clone(), move |reply| {
                let _ = sender.send(reply);
            });
            Self { library, search, replies, generation: 0 }
        }

        /// The next thing that is reported about an index.
        fn event(&self) -> saved::Event {
            let start = Instant::now();
            loop {
                if let Some(event) = self.library.events().pop() {
                    return event;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "no news");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn save(&mut self, root: &Path) -> Saved {
            let root = super::root(root.to_str().unwrap()).unwrap();
            self.search.save(&root);
            assert!(matches!(self.event(), saved::Event::Ready { is_new: true, .. }));
            self.library.covering(&root).unwrap()
        }

        fn last(&mut self, query: Query, reload: bool) -> Reply {
            self.generation += 1;
            self.search.ask(self.generation, query, reload);
            self.wait()
        }

        fn wait(&self) -> Reply {
            loop {
                let reply = self.replies.recv_timeout(Duration::from_secs(20)).unwrap();
                if reply.generation == self.generation && !reply.status.running {
                    return reply;
                }
            }
        }

        fn names(&mut self, query: Query) -> Vec<String> {
            let mut names: Vec<_> = self.last(query, false).hits.into_iter().map(|h| h.name).collect();
            names.sort();
            names
        }
    }

    fn sample() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["Reports/2026/old", "تقارير", "empty"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        for (file, text) in [
            ("readme.txt", "The budget is in the reports folder"),
            ("Reports/budget 2025.xlsx", ""),
            ("Reports/2026/budget.pdf", "budget"),
            ("Reports/2026/old/big.log", &"x".repeat(300_000)),
            ("تقارير/خطة.txt", "ميزانية السنة\nالأهداف"),
        ] {
            fs::write(dir.path().join(file), text).unwrap();
        }
        dir
    }

    #[test]
    fn names_filters_and_depth() {
        let dir = sample();
        let mut asked = Asked::new();
        let ask = |text: &str| query(dir.path(), text);
        assert_eq!(asked.names(ask("budget")), ["budget 2025.xlsx", "budget.pdf"]);
        assert_eq!(asked.names(ask("pdf:")), ["budget.pdf"]);
        assert_eq!(asked.names(ask("*.log")), ["big.log"]);
        assert_eq!(asked.names(ask("size:>200kb")), ["big.log"]);
        assert_eq!(asked.names(ask("budget 2026")), ["budget.pdf"], "a word may name the folder");
        assert_eq!(asked.names(ask("\"budget 2\"")), ["budget 2025.xlsx"]);
        assert_eq!(asked.names(ask("خطه")), ["خطة.txt"]);
        assert_eq!(asked.names(ask("date:<2000")), [""; 0]);
        assert_eq!(asked.names(ask("")), ["Reports", "empty", "readme.txt", "تقارير"]);
        let folders = Query { what: What::Folders, ..ask("") };
        assert_eq!(asked.names(folders), ["2026", "Reports", "empty", "old", "تقارير"]);
        let shallow = Query { subfolders: false, ..ask("budget") };
        assert_eq!(asked.names(shallow), [""; 0]);
        assert_eq!(asked.last(ask("size:>0"), false).hits[0].name, "big.log", "largest first");
        let largest = asked.last(Query { order: Order::Largest, what: What::Files, ..ask("") }, false);
        assert_eq!(largest.hits[0].name, "big.log");
        assert!(largest.hits[0].path.ends_with(r"Reports\2026\old\big.log"));
        assert!(
            largest.hits[0].detail.starts_with(r"Reports\2026\old  ·  293 KB  ·  20"),
            "{}",
            largest.hits[0].detail
        );
        assert_eq!((largest.status.items, largest.status.matches), (10, 5));
    }

    #[test]
    fn inside_files() {
        let dir = sample();
        let mut asked = Asked::new();
        let inside = |text: &str| Query { contents: true, ..query(dir.path(), text) };
        let reply = asked.last(inside("BUDGET is"), false);
        assert_eq!(reply.hits.len(), 1);
        assert_eq!(
            (&*reply.hits[0].name, &*reply.hits[0].detail),
            ("readme.txt", "1: The budget is in the reports folder")
        );
        assert_eq!(asked.last(inside("الاهداف"), false).hits[0].detail, "تقارير  ·  2: الأهداف");
        assert!(asked.last(inside("code: budget"), false).hits.is_empty());
        // Too short to read files for: lists the files that would be read.
        assert_eq!(asked.last(inside("x"), false).status.read, 0);
    }

    #[test]
    fn rereads_on_request_and_after_a_rest() {
        let dir = sample();
        let mut asked = Asked::new();
        assert!(asked.names(query(dir.path(), "newcomer")).is_empty());
        fs::write(dir.path().join("empty/newcomer.txt"), "").unwrap();
        assert!(asked.names(query(dir.path(), "newcomer")).is_empty(), "answered from memory");
        asked.last(query(dir.path(), "newcomer"), true);
        // The answer from memory comes first, then the one from the disk.
        assert_eq!(asked.wait().hits.len(), 1);
        fs::remove_file(dir.path().join("empty/newcomer.txt")).unwrap();
        asked.search.rest();
        asked.last(query(dir.path(), "newcomer"), false);
        assert_eq!(asked.wait().hits.len(), 0);
    }

    #[test]
    fn a_saved_index_answers_without_reading() {
        let (dir, indexes) = (sample(), tempfile::tempdir().unwrap());
        let mut asked = Asked::with(indexes.path());
        assert_eq!(asked.names(query(dir.path(), "budget")).len(), 2);
        let saved = asked.save(dir.path());
        assert_eq!((saved.items, saved.relative(&saved.root)), (10, ""));
        // Another start of the program, and something it was not told about.
        fs::write(dir.path().join("Reports/budget new.txt"), "").unwrap();
        let mut asked = Asked::with(indexes.path());
        assert_eq!(asked.library.list().len(), 1);
        let reply = asked.last(query(dir.path(), "budget"), false);
        assert_eq!((reply.hits.len(), reply.status.items), (2, 10), "as it was saved");
        assert!(reply.hits[0].path.starts_with(dir.path().to_str().unwrap()));
        let largest = asked.last(query(dir.path(), "size:>200kb"), false);
        assert_eq!(largest.hits[0].detail.split("  ·  ").nth(1), Some("293 KB"), "sizes are saved too");
        // A folder below is answered from it as well, as if it were alone.
        let below = asked.last(query(&dir.path().join("reports"), "budget"), false);
        assert_eq!((below.hits.len(), below.status.items), (2, 5));
        assert!(below.hits.iter().any(|h| h.path.ends_with(r"reports\2026\budget.pdf")));
        assert!(below.hits.iter().any(|h| h.detail.starts_with("2026  ·  ")));
        // Without subfolders the disk is asked.
        let alone = Query { subfolders: false, ..query(&dir.path().join("Reports"), "budget") };
        assert_eq!(asked.names(alone).len(), 2);
        // And files are always read as they are now.
        fs::write(dir.path().join("readme.txt"), "nothing special here, but longer").unwrap();
        let inside = |text: &str| Query { contents: true, ..query(dir.path(), text) };
        assert_eq!(asked.last(inside("special"), false).hits.len(), 1);
    }

    #[test]
    fn a_saved_index_is_renewed() {
        let (dir, indexes) = (sample(), tempfile::tempdir().unwrap());
        let mut asked = Asked::with(indexes.path());
        let saved = asked.save(dir.path());
        assert_eq!(asked.names(query(dir.path(), "newcomer")).len(), 0);
        fs::write(dir.path().join("Reports/newcomer.txt"), "").unwrap();
        asked.last(query(dir.path(), "newcomer"), true);
        assert!(matches!(asked.event(), saved::Event::Ready { is_new: false, items: 11, .. }));
        // The same question, now that there is something new.
        assert_eq!(asked.names(query(dir.path(), "newcomer")), ["newcomer.txt"]);

        // Only the folder below is read again, and lands in the same index.
        let below = dir.path().join("Reports");
        fs::write(below.join("2026/second newcomer.txt"), "").unwrap();
        fs::write(dir.path().join("empty/third newcomer.txt"), "").unwrap();
        fs::remove_file(below.join("newcomer.txt")).unwrap();
        let version = asked.library.version();
        asked.last(query(&below, "newcomer"), true);
        assert_eq!(asked.wait().hits[0].name, "second newcomer.txt");
        let start = Instant::now();
        while asked.library.version() == version && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut later = Asked::with(indexes.path());
        assert_eq!(later.names(query(dir.path(), "newcomer")), ["second newcomer.txt"]);
        assert_eq!(later.names(query(dir.path(), "budget 2026")), ["budget.pdf"]);
        assert_eq!(later.library.get(saved.id).unwrap().items, 11);
    }

    #[test]
    fn indexes_are_separate_and_can_be_deleted() {
        let (one, two, indexes) = (sample(), sample(), tempfile::tempdir().unwrap());
        let mut asked = Asked::with(indexes.path());
        let whole = asked.save(one.path());
        let other = asked.save(two.path());
        let part = asked.save(&one.path().join("Reports"));
        assert_eq!(asked.library.list().len(), 3);
        // The closest one counts.
        assert_eq!(asked.library.covering(&part.root).map(|s| s.id), Some(part.id));
        asked.library.delete(part.id).unwrap();
        assert_eq!(asked.library.covering(&part.root).map(|s| s.id), Some(whole.id));
        asked.library.delete(whole.id).unwrap();
        assert_eq!(asked.library.covering(&part.root), None);
        assert_eq!(fs::read_dir(indexes.path()).unwrap().count(), 1);
        assert!(asked.library.get(other.id).is_some());
        // Searching goes on, and the files themselves are all there.
        assert_eq!(asked.names(query(one.path(), "budget")).len(), 2);
    }

    #[test]
    fn a_folder_that_is_away_keeps_its_index() {
        let (dir, indexes) = (sample(), tempfile::tempdir().unwrap());
        let mut asked = Asked::with(indexes.path());
        let (here, away) = (dir.path().join("Reports"), dir.path().join("away"));
        let saved = asked.save(&here);
        fs::rename(&here, &away).unwrap();
        let mut asked = Asked::with(indexes.path());
        asked.last(query(&here, "budget"), true);
        assert!(matches!(asked.event(), saved::Event::Failed { is_new: false, .. }));
        assert_eq!(asked.names(query(&here, "budget")).len(), 2);
        assert_eq!(asked.library.get(saved.id).unwrap().items, saved.items);
        // Nothing is kept of a folder that was never there.
        asked.search.save(r"C:\rustydash no such folder");
        assert!(matches!(asked.event(), saved::Event::Failed { is_new: true, .. }));
        assert_eq!(asked.library.list().len(), 1);
    }

    #[test]
    fn a_damaged_index_is_not_used() {
        let (dir, indexes) = (sample(), tempfile::tempdir().unwrap());
        Asked::with(indexes.path()).save(dir.path());
        let file = fs::read_dir(indexes.path()).unwrap().next().unwrap().unwrap().path();
        let mut bytes = fs::read(&file).unwrap();
        let middle = bytes.len() - 60;
        bytes[middle] ^= 0x55;
        fs::write(&file, bytes).unwrap();
        fs::write(indexes.path().join("0000-1.new"), "left behind").unwrap();
        let mut asked = Asked::with(indexes.path());
        assert_eq!(asked.names(query(dir.path(), "budget")).len(), 2);
        assert!(asked.library.list().is_empty());
        assert_eq!(fs::read_dir(indexes.path()).unwrap().count(), 0);
    }

    #[test]
    fn problems_are_explained() {
        let mut asked = Asked::new();
        let missing = std::env::temp_dir().join("rustydash no such folder");
        let reply = asked.last(query(&missing, "x"), false);
        assert!(reply.status.problem.is_some() && reply.hits.is_empty());
        // And tried again, not remembered.
        fs::create_dir(&missing).unwrap();
        assert_eq!(asked.last(query(&missing, "x"), false).status.problem, None);
        fs::remove_dir(&missing).unwrap();
    }

    #[test]
    fn links_are_listed_but_not_followed() {
        let dir = sample();
        let link = dir.path().join("empty").join("loop");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/j"])
            .arg(&link)
            .arg(dir.path())
            .output();
        assert!(made.unwrap().status.success());
        let mut asked = Asked::new();
        assert_eq!(asked.names(query(dir.path(), "loop")), ["loop"]);
        assert_eq!(asked.names(query(dir.path(), "budget")).len(), 2);
        fs::remove_dir(link).unwrap();
    }

    #[test]
    fn roots() {
        assert_eq!(root("c:").as_deref(), Some(r"c:\"));
        assert_eq!(root(r#""C:\a b\..\c\""#).as_deref(), Some(r"C:\c"));
        assert_eq!(root("//nas/files/").as_deref(), Some(r"\\nas\files"));
        assert_eq!(root(r"\\nas").as_deref(), Some(r"\\nas"));
        assert_eq!((root("reports"), root("")), (None, None));
    }
}
