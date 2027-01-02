//! The "In folder" tab: which folder is searched, and how.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use core_engine::filters;
use core_engine::folder::saved::{Event, Library, Saved};
use core_engine::folder::{self, FolderSearch, Order, Query, Reply, Status, What};
use core_engine::keyboard;
use core_engine::os;
use core_engine::toolbox::Question;
use crossbeam_channel::{Receiver, unbounded};

use crate::edit::Edit;
use crate::i18n::tr;
use crate::menu::{Choice, Entry, Menu};
use crate::view::grouped;

/// Rows that are kept; the count of all matches is shown anyway.
const LIMIT: usize = 200;
const REMEMBERED: usize = 8;

/// One setting, as chosen in a menu or by clicking its button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    What(What),
    Subfolders,
    Contents,
    Order(Order),
    /// A filter that is part of the typed text, such as `size:>10mb`. The
    /// second text is empty for "any".
    Word(Word, &'static str),
    /// Opens the choices.
    Ask(Group),
    Index(IndexStep),
}

/// What can be done with saved indexes, which are named by their number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStep {
    /// Of the folder being searched.
    Create,
    /// Opens the choices for one.
    Show(u64),
    /// Lists all of them.
    All,
    Search(u64),
    Update(u64),
    Stop(u64),
    Delete(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    What,
    Order,
    Word(Word),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    Type,
    Size,
    Date,
}

const TYPES: [(&str, &str); 8] = [
    ("Any type", ""),
    ("PDF", "pdf:"),
    ("Documents", "doc:"),
    ("Code", "code:"),
    ("Images", "img:"),
    ("Audio", "audio:"),
    ("Video", "video:"),
    ("Archives", "zip:"),
];
const SIZES: [(&str, &str); 6] = [
    ("Any size", ""),
    ("Under 100 KB", "size:<100kb"),
    ("Over 1 MB", "size:>1mb"),
    ("Over 10 MB", "size:>10mb"),
    ("Over 100 MB", "size:>100mb"),
    ("Over 1 GB", "size:>1gb"),
];
const DATES: [(&str, &str); 6] = [
    ("Any date", ""),
    ("Today", "date:today"),
    ("Yesterday", "date:yesterday"),
    ("Last 7 days", "date:week"),
    ("Last 30 days", "date:month"),
    ("Last 12 months", "date:year"),
];
const WHATS: [(&str, What); 3] =
    [("Files and folders", What::All), ("Files only", What::Files), ("Folders only", What::Folders)];
const ORDERS: [(&str, Order); 4] = [
    ("Best match", Order::Match),
    ("Newest first", Order::Newest),
    ("Largest first", Order::Largest),
    ("Name", Order::Name),
];

impl Word {
    fn values(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Type => &TYPES,
            Self::Size => &SIZES,
            Self::Date => &DATES,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Type => "Type",
            Self::Size => "Size",
            Self::Date => "Date",
        }
    }

    /// The part of a typed word that is this filter: `pdf:` in `pdf:invoice`.
    fn of(self, word: &str) -> Option<&str> {
        let (name, value) = word.split_once(':')?;
        match self {
            Self::Type if name.eq_ignore_ascii_case("ext") => (!value.is_empty()).then_some(word),
            Self::Type => (!filters::parse(&word[..=name.len()]).0.is_empty()).then(|| &word[..=name.len()]),
            _ => name.eq_ignore_ascii_case(self.name()).then_some(word),
        }
    }

    fn current(self, text: &str) -> Option<&str> {
        text.split_whitespace().rev().find_map(|word| self.of(word))
    }

    fn replace(self, text: &str, value: &str) -> String {
        let rest = text.split_whitespace().map(|word| self.of(word).map_or(word, |f| &word[f.len()..]));
        let words: Vec<&str> = std::iter::once(value).chain(rest).filter(|w| !w.is_empty()).collect();
        // Ready for typing on after a filter.
        words.join(" ") + if words.last() == Some(&value) && !value.is_empty() { " " } else { "" }
    }
}

/// How long ago, in the largest unit that fits.
fn ago(age: Duration) -> String {
    match age.as_secs() / 60 {
        0..2 => "just now".into(),
        minutes @ 2..60 => format!("{minutes} min ago"),
        minutes @ 60..1440 => format!("{} h ago", minutes / 60),
        minutes @ 1440..2880 => format!("{} day ago", minutes / 1440),
        minutes => format!("{} days ago", minutes / 1440),
    }
}

pub struct Button {
    pub label: String,
    /// Differs from what a new search starts with.
    pub active: bool,
    pub setting: Setting,
}

pub struct FolderTab {
    engine: FolderSearch,
    library: Arc<Library>,
    /// The state of the library that the results are from.
    version: u64,
    replies: Receiver<Reply>,
    pub path: Edit,
    /// Whether typing goes to the path instead of the search text.
    pub on_path: bool,
    /// The folder being searched.
    pub root: Option<String>,
    what: What,
    subfolders: bool,
    contents: bool,
    order: Order,
    pub status: Option<Status>,
    /// The other keyboard layout, to be tried when nothing is found.
    guesses: Vec<String>,
    guessed: Option<String>,
    asked: Option<Query>,
    /// The engine is working or keeps a folder in memory.
    awake: bool,
    recent: Option<Vec<String>>,
    recent_file: PathBuf,
}

/// What a reply means for the list.
pub enum News {
    Hits(Vec<core_engine::index::Hit>, Option<String>),
    /// Wait for the next one.
    Nothing,
}

/// A path as typed in a search field, rather than a name.
pub fn is_path(text: &str) -> bool {
    let text = text.trim_start_matches(['"', ' ']);
    let bytes = text.as_bytes();
    let drive = bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    ((drive && matches!(bytes[2], b'\\' | b'/')) || (text.starts_with(r"\\") && bytes.len() > 2))
        && folder::root(text).is_some()
}

impl FolderTab {
    /// `indexes` is the folder for saved indexes.
    pub fn new(
        recent_file: PathBuf,
        indexes: PathBuf,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> Self {
        let (sender, replies) = unbounded();
        let library = Library::new(indexes, wake.clone());
        let engine = FolderSearch::new(library.clone(), move |reply| {
            let _ = sender.send(reply);
            wake();
        });
        Self {
            engine,
            version: library.version(),
            library,
            replies,
            path: Edit::default(),
            on_path: true,
            root: None,
            what: What::All,
            subfolders: true,
            contents: false,
            order: Order::Match,
            status: None,
            guesses: Vec::new(),
            guessed: None,
            asked: None,
            awake: false,
            recent: None,
            recent_file,
        }
    }

    /// The saved indexes, which the phone uses too.
    #[cfg(feature = "tool-phone")]
    pub fn library(&self) -> Arc<Library> {
        self.library.clone()
    }

    pub fn recent(&mut self) -> &[String] {
        self.recent.get_or_insert_with(|| {
            let text = std::fs::read_to_string(&self.recent_file).unwrap_or_default();
            text.lines().filter(|l| !l.trim().is_empty()).take(REMEMBERED).map(str::to_owned).collect()
        })
    }

    fn remember(&mut self, root: &str) {
        self.forget(root);
        let recent = self.recent.get_or_insert_default();
        recent.insert(0, root.into());
        recent.truncate(REMEMBERED);
        self.save();
    }

    pub fn forget(&mut self, root: &str) {
        self.recent();
        if let Some(recent) = &mut self.recent {
            recent.retain(|r| !r.eq_ignore_ascii_case(root));
        }
        self.save();
    }

    pub fn forget_all(&mut self) {
        self.recent = Some(Vec::new());
        self.save();
    }

    fn save(&self) {
        let text = self.recent.as_deref().unwrap_or_default().join("\n");
        if let Err(e) = std::fs::write(&self.recent_file, text) {
            crate::win::log(&format!("recent folders not saved: {e}"));
        }
    }

    /// Search in this folder from now on.
    pub fn choose(&mut self, path: &str) -> bool {
        let Some(root) = folder::root(path) else { return false };
        self.path.set(&root);
        self.on_path = false;
        if self.root.as_deref() != Some(&*root) {
            self.status = None;
        }
        self.remember(&root);
        self.root = Some(root);
        true
    }

    /// Go on with the folder that was searched before.
    pub fn leave_path(&mut self) {
        if let Some(root) = &self.root {
            self.path.set(root);
            self.on_path = false;
        }
    }

    pub fn ask(&mut self, generation: u64, text: &str, reload: bool) {
        let Some(root) = self.root.clone() else { return };
        let query = Query {
            root,
            text: text.trim().into(),
            what: self.what,
            subfolders: self.subfolders,
            contents: self.contents,
            order: self.order,
            limit: LIMIT,
        };
        // A filter or a second reading of every file would not make sense.
        let can_guess = !self.contents && !text.contains(':');
        self.guesses = if can_guess { keyboard::other_layout(text.trim()) } else { Vec::new() };
        self.guesses.reverse();
        self.guessed = None;
        self.awake = true;
        self.asked = Some(query.clone());
        self.engine.ask(generation, query, reload);
    }

    /// Stop working, because nobody is looking.
    pub fn rest(&mut self) {
        if std::mem::take(&mut self.awake) {
            self.engine.rest();
        }
        self.asked = None;
    }

    /// The next answer to question `generation`.
    pub fn receive(&mut self, generation: u64) -> Option<News> {
        let reply = self.replies.try_recv().ok()?;
        let Some(asked) = self.asked.as_ref().filter(|_| reply.generation == generation) else {
            return Some(News::Nothing);
        };
        let failed = reply.hits.is_empty() && !reply.status.running && reply.status.problem.is_none();
        if failed && let Some(text) = self.guesses.pop() {
            let query = Query { text: text.clone(), ..asked.clone() };
            self.guessed = Some(text);
            self.asked = Some(query.clone());
            self.engine.ask(generation, query, false);
            return Some(News::Nothing);
        }
        self.status = Some(reply.status);
        let corrected = self.guessed.clone().filter(|_| !reply.hits.is_empty());
        Some(News::Hits(reply.hits, corrected))
    }

    /// Take note of indexes that were made or renewed; returns what to say.
    pub fn index_news(&mut self, generation: u64) -> Option<String> {
        let events = self.library.events();
        let version = self.library.version();
        if std::mem::replace(&mut self.version, version) != version
            // Files are not all read again just because the list is newer.
            && (!self.contents || events.iter().any(|e| matches!(e, Event::Ready { is_new: false, .. })))
            && let Some(query) = self.asked.clone()
        {
            self.engine.ask(generation, query, false);
        }
        events.into_iter().next_back().map(|event| match event {
            Event::Ready { items, is_new: true, .. } => format!("Index ready, {} items", grouped(items)),
            Event::Ready { items, .. } => format!("Index updated, {} items", grouped(items)),
            Event::Failed { problem, is_new: true, .. } => format!("The index was not made: {problem}"),
            Event::Failed { problem, .. } => format!("The old index stays, updating failed: {problem}"),
        })
    }

    /// Whether an index is being read right now.
    pub fn is_indexing(&self) -> bool {
        !self.library.works().is_empty()
    }

    /// The button beside the path.
    pub fn index_button(&self) -> Option<Button> {
        let button = |label, active, step| Some(Button { label, active, setting: Setting::Index(step) });
        if self.on_path {
            let count = self.library.list().len();
            return if count > 0 {
                button(format!("Saved indexes: {count}"), false, IndexStep::All)
            } else {
                None
            };
        }
        // One folder alone is read in no time.
        let root = self.root.as_deref().filter(|_| self.subfolders)?;
        if let Some(work) = self.library.progress(root) {
            let what = if work.is_new { "Creating the index" } else { "Updating the index" };
            return button(format!("{what}: {}", grouped(work.items)), true, IndexStep::Show(work.id));
        }
        match self.library.covering(root) {
            Some(saved) => button(format!("Index: {}", ago(saved.age())), true, IndexStep::Show(saved.id)),
            None => button("Create an index for this path".into(), false, IndexStep::Create),
        }
    }

    pub fn create_index(&mut self) {
        if let Some(root) = &self.root {
            self.engine.save(root);
        }
    }

    pub fn update_index(&self, id: u64) {
        self.library.update(id);
    }

    pub fn stop_index(&self, id: u64) {
        self.library.stop(id);
    }

    pub fn delete_index(&self, id: u64) -> Result<(), String> {
        self.library.delete(id).map_err(|e| e.to_string())
    }

    pub fn index(&self, id: u64) -> Option<Saved> {
        self.library.get(id)
    }

    pub fn question_to_delete(&self, id: u64) -> Option<Question> {
        let saved = self.library.get(id)?;
        Some(Question {
            ask: format!("Delete the index of {}?", saved.root),
            detail: format!("Frees {}; the folder and its files stay", os::size(saved.bytes)),
            button: "Delete",
        })
    }

    /// The choices for one index, or all of them.
    pub fn index_menu(&self, step: IndexStep) -> Option<Menu> {
        let entry = |label: String, step| Entry {
            choice: Choice::Folder(Setting::Index(step)),
            label: tr(&label).into_owned().into(),
            keys: "",
        };
        let all = self.library.list();
        let (title, entries) = match step {
            IndexStep::Show(id) => {
                let work = self.library.works().into_iter().find(|w| w.id == id);
                let saved = all.iter().find(|s| s.id == id);
                let root = saved.map(|s| &s.root).or(work.as_ref().map(|w| &w.root))?.clone();
                let mut entries = Vec::new();
                if self.on_path || self.root.as_ref() != Some(&root) {
                    entries.push(entry("Search in this folder".into(), IndexStep::Search(id)));
                }
                match (&work, saved) {
                    (Some(work), _) if work.is_new => {
                        entries.push(entry("Stop creating the index".into(), IndexStep::Stop(id)));
                    }
                    (Some(_), _) => entries.push(entry("Stop updating".into(), IndexStep::Stop(id))),
                    _ => entries.push(entry("Update the index now".into(), IndexStep::Update(id))),
                }
                if let Some(saved) = saved {
                    let label = format!("Delete the index, {}", os::size(saved.bytes));
                    entries.push(entry(label, IndexStep::Delete(id)));
                }
                if all.iter().any(|s| s.id != id) {
                    entries.push(entry(format!("All saved indexes: {}", all.len()), IndexStep::All));
                }
                let count = saved.map(|s| format!("{} items", grouped(s.items)));
                (count.map_or(root.clone(), |c| format!("{root} · {c}")), entries)
            }
            _ => {
                let label = |s: &Saved| {
                    let (items, size) = (grouped(s.items), os::size(s.bytes));
                    format!("{} · {items} items · {size} · {}", s.root, ago(s.age()))
                };
                let entries: Vec<_> = all.iter().map(|s| entry(label(s), IndexStep::Show(s.id))).collect();
                let size = os::size(all.iter().map(|s| s.bytes).sum());
                (format!("Saved indexes: {}", all.len()) + " · " + &size, entries)
            }
        };
        (!entries.is_empty()).then(|| Menu { title: tr(&title).into(), entries, selected: 0 })
    }

    /// Whether hiding the window interrupted the search.
    pub fn is_unfinished(&self) -> bool {
        self.status.as_ref().is_none_or(|s| s.running)
    }

    pub fn searches_contents(&self) -> bool {
        self.contents
    }

    /// Returns the search text when that has to change.
    pub fn apply(&mut self, setting: Setting, text: &str) -> Option<String> {
        match setting {
            Setting::What(what) => {
                self.what = what;
                // Only files have contents.
                self.contents &= what != What::Folders;
            }
            Setting::Subfolders => self.subfolders = !self.subfolders,
            Setting::Contents => {
                self.contents = !self.contents;
                if self.contents && self.what == What::Folders {
                    self.what = What::All;
                }
            }
            Setting::Order(order) => self.order = order,
            Setting::Word(word, value) => return Some(word.replace(text, value)),
            Setting::Ask(_) | Setting::Index(_) => {}
        }
        None
    }

    pub fn buttons(&self, text: &str) -> Vec<Button> {
        let word = |word: Word| {
            let current = word.current(text);
            let known = word.values().iter().find(|(_, value)| Some(*value) == current);
            Button {
                label: match (known, current) {
                    (Some((label, _)), _) => (*label).into(),
                    (None, Some(typed)) => {
                        let value = typed.split_once(':').map_or(typed, |(_, v)| v);
                        format!("{}: {}", word.name(), if value.is_empty() { typed } else { value })
                    }
                    (None, None) => word.name().into(),
                },
                active: current.is_some(),
                setting: Setting::Ask(Group::Word(word)),
            }
        };
        let label =
            |labels: &[(&str, What)]| labels.iter().find(|(_, w)| *w == self.what).map_or("", |l| l.0).into();
        let order = ORDERS.iter().find(|(_, o)| *o == self.order).map_or("", |o| o.0);
        vec![
            Button {
                label: label(&WHATS),
                active: self.what != What::All,
                setting: Setting::Ask(Group::What),
            },
            Button { label: "Subfolders".into(), active: self.subfolders, setting: Setting::Subfolders },
            Button { label: "Inside files".into(), active: self.contents, setting: Setting::Contents },
            word(Word::Type),
            word(Word::Size),
            word(Word::Date),
            Button {
                label: if self.order == Order::Match { "Sort".into() } else { order.into() },
                active: self.order != Order::Match,
                setting: Setting::Ask(Group::Order),
            },
        ]
    }

    /// All filters (`None`), or the choices of one.
    pub fn menu(&self, group: Option<Group>, text: &str) -> Menu {
        let entry = |label: String, setting, chosen: bool| Entry {
            choice: Choice::Folder(setting),
            label: tr(&label).into_owned().into(),
            keys: if chosen { "current" } else { "" },
        };
        let (title, entries): (&str, Vec<Entry>) = match group {
            None => {
                let on = |on: bool| if on { "on" } else { "off" };
                let entries = self.buttons(text).into_iter().chain(self.index_button()).map(|b| {
                    let label = match b.setting {
                        Setting::Subfolders => format!("Subfolders: {}", on(self.subfolders)),
                        Setting::Contents => format!("Search inside files: {}", on(self.contents)),
                        Setting::Ask(Group::What) => format!("Look for: {}", b.label.to_lowercase()),
                        Setting::Ask(Group::Word(word))
                            if b.label != word.name() && !b.label.contains(':') =>
                        {
                            format!("{}: {}", word.name(), b.label)
                        }
                        Setting::Ask(Group::Order) => {
                            let order = ORDERS.iter().find(|(_, o)| *o == self.order).map_or("", |o| o.0);
                            format!("Sort by: {}", order.to_lowercase())
                        }
                        _ => b.label,
                    };
                    entry(label, b.setting, false)
                });
                ("Filters", entries.collect())
            }
            Some(Group::What) => {
                ("Look for", WHATS.map(|(l, w)| entry(l.into(), Setting::What(w), w == self.what)).into())
            }
            Some(Group::Order) => {
                ("Sort by", ORDERS.map(|(l, o)| entry(l.into(), Setting::Order(o), o == self.order)).into())
            }
            Some(Group::Word(word)) => {
                let current = word.current(text).unwrap_or_default();
                let entries = word.values().iter();
                let entries = entries.map(|(l, v)| entry((*l).into(), Setting::Word(word, v), *v == current));
                (word.name(), entries.collect())
            }
        };
        let selected = entries.iter().position(|e| e.keys == "current").unwrap_or(0);
        Menu { title: tr(title).into(), entries, selected }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_words_in_the_text() {
        let set = |word: Word, text: &str, value: &str| word.replace(text, value);
        assert_eq!(set(Word::Type, "invoice", "pdf:"), "pdf: invoice");
        assert_eq!(set(Word::Type, "pdf:invoice size:>1mb", "doc:"), "doc: invoice size:>1mb");
        assert_eq!(set(Word::Type, "ext:rs,toml main", ""), "main");
        assert_eq!(set(Word::Size, "a SIZE:>1mb", "size:>1gb"), "size:>1gb a");
        assert_eq!(set(Word::Date, "", "date:week"), "date:week ");
        assert_eq!(Word::Size.current("a size:5mb-6mb"), Some("size:5mb-6mb"));
        assert_eq!(Word::Type.current("todo:x date:today"), None);
    }

    #[test]
    fn paths_are_recognised() {
        for path in [r"D:\", "d:/work", r"\\nas", r#""C:\a b""#] {
            assert!(is_path(path), "{path}");
        }
        for text in ["", "D:", r"\\", "size:>1mb", "report", "a/b"] {
            assert!(!is_path(text), "{text}");
        }
    }

    #[test]
    fn recent_folders_and_settings() {
        let file = std::env::temp_dir().join(format!("rustydash-recent-{}", std::process::id()));
        let indexes = file.with_extension("indexes");
        let tab = || FolderTab::new(file.clone(), indexes.clone(), || {});
        let mut first = tab();
        assert!(first.recent().is_empty() && !first.choose("reports"));
        for path in [r"C:\one", r"C:\two\", r"c:\ONE"] {
            assert!(first.choose(path));
        }
        assert_eq!(tab().recent(), [r"c:\ONE", r"C:\two"]);
        first.forget(r"C:\two");
        assert_eq!(tab().recent(), [r"c:\ONE"]);
        first.forget_all();
        assert!(first.recent().is_empty() && tab().recent().is_empty());
        std::fs::remove_file(&file).unwrap();

        first.apply(Setting::What(What::Folders), "");
        first.apply(Setting::Contents, "");
        assert_eq!((first.what, first.contents), (What::All, true));
        let labels: Vec<_> = first.buttons("pdf: size:3kb").into_iter().map(|b| b.label).collect();
        assert_eq!(
            labels,
            ["Files and folders", "Subfolders", "Inside files", "PDF", "Size: 3kb", "Date", "Sort"]
        );
        assert_eq!(first.menu(Some(Group::Word(Word::Type)), "pdf:").selected, 1);
        // The index is one more, if subfolders are searched at all.
        assert_eq!(first.menu(None, "").entries.len(), 8);
        first.apply(Setting::Subfolders, "");
        assert_eq!(first.menu(None, "").entries.len(), 7);
    }
}
