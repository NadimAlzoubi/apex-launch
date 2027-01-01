//! In-memory file index: compact storage, incremental updates, parallel search.

pub mod scan;
pub mod service;
#[cfg(windows)]
pub mod usn;

use std::collections::HashMap;
use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::filters::{Filter, Kind};
use crate::rank::{Ranker, fold};

const REMOVED: u32 = u32::MAX;
const CHUNK: usize = 8192;

#[derive(Serialize, Deserialize)]
struct Entry {
    name: Box<str>,
    /// Index into `dirs`, or `REMOVED`.
    dir: u32,
    kind: Kind,
}

#[derive(Serialize, Deserialize)]
struct Dir {
    path: Box<str>,
    children: Vec<u32>,
}

/// A file system change reported by the journal or a watcher.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Change {
    /// This path was created, deleted or renamed.
    Path(String),
    /// Something directly inside this folder was.
    Folder(String),
}

/// Where an app entry comes from, which decides how it is started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Source {
    /// The Start menu; `target` is an app id.
    #[default]
    Installed,
    /// Part of Windows; `target` is a file.
    Tool,
    /// `target` is an `ms-settings:` address.
    Setting,
    /// `target` is a `shell:` address of a special folder.
    Folder,
    /// Found on `PATH` or registered as an app path; `target` is a file.
    Command,
}

/// Something that can be started by name, supplied by the platform layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub target: String,
    /// The file behind it, when known.
    pub program: Option<String>,
    pub arguments: String,
    /// Other names it is found by.
    pub keywords: Vec<String>,
    pub source: Source,
}

impl App {
    fn detail(&self) -> String {
        match self.source {
            Source::Installed => String::new(),
            Source::Tool => {
                // The name to type in the Windows "Run" dialog as well.
                let file = split_path(&self.target).map_or("", |(_, file)| file);
                let what = match file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
                    Some("msc") => "management console",
                    Some("cpl") => "Control Panel",
                    _ => "Windows tool",
                };
                if self.name.eq_ignore_ascii_case(file) { what.into() } else { format!("{file} · {what}") }
            }
            Source::Folder => self.target.clone(),
            Source::Setting => "Settings".into(),
            Source::Command => split_path(&self.target).map_or("", |(folder, _)| folder).into(),
        }
    }

    fn score(&self, ranker: &mut Ranker) -> Option<u32> {
        if self.source == Source::Command {
            // There are hundreds with cryptic names, so be strict.
            return ranker.keyword(&self.name).map(|s| s.saturating_sub(30));
        }
        let name = ranker.score(&self.name);
        let keyword = self.keywords.iter().filter_map(|k| ranker.keyword(k)).max();
        name.max(keyword).map(|s| s + 40)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub name: String,
    /// Full path, or the launch target for `Kind::App`.
    pub path: String,
    pub kind: Kind,
    pub score: u32,
    /// Matched character positions in `name`.
    pub highlight: Vec<u32>,
    /// What an app is; empty for files.
    pub detail: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Index {
    entries: Vec<Entry>,
    dirs: Vec<Dir>,
    free: Vec<u32>,
    #[serde(skip)]
    dir_ids: HashMap<u64, u32>,
    #[serde(skip)]
    apps: Vec<App>,
}

/// Windows paths compare case-insensitively, so hash the lowercase form.
pub(crate) fn path_key(path: &str) -> u64 {
    path.chars()
        .flat_map(char::to_lowercase)
        .fold(0xcbf2_9ce4_8422_2325, |h, c| (h ^ u64::from(u32::from(c))).wrapping_mul(0x0100_0000_01b3))
}

pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || (!a.is_ascii()
            && a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase)))
}

/// `C:\a\b` -> (`C:\a`, `b`); keeps the slash of a drive root (`C:\`).
pub(crate) fn split_path(path: &str) -> Option<(&str, &str)> {
    let at = path.rfind('\\')?;
    let (parent, name) = (&path[..at], &path[at + 1..]);
    if name.is_empty() {
        return None;
    }
    Some((if parent.ends_with(':') { &path[..=at] } else { parent }, name))
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('\\') { format!("{dir}{name}") } else { format!("{dir}\\{name}") }
}

/// Is `path` equal to or below `ancestor`?
pub(crate) fn is_within(path: &str, ancestor: &str) -> bool {
    let ancestor = ancestor.trim_end_matches('\\');
    path.get(..ancestor.len()).is_some_and(|head| same_name(head, ancestor))
        && matches!(path.as_bytes().get(ancestor.len()), None | Some(b'\\'))
}

impl Index {
    /// Number of live files and folders.
    pub fn len(&self) -> usize {
        self.entries.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn set_apps(&mut self, apps: Vec<App>) {
        self.apps = apps;
    }

    /// A typed command such as `mstsc /v:server`: the program, and the rest.
    pub fn command(&self, line: &str) -> Option<(&App, String)> {
        let (name, arguments) = match line.trim().strip_prefix('"') {
            Some(rest) => rest.split_once('"')?,
            None => line.trim().split_once(' ').unwrap_or((line.trim(), "")),
        };
        let matches = |app: &App| {
            let program = app.program.as_deref().filter(|_| app.arguments.is_empty())?;
            let (_, file) = split_path(program)?;
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            (file.eq_ignore_ascii_case(name) || stem.eq_ignore_ascii_case(name)).then_some(())
        };
        let app = self.apps.iter().find(|app| matches(app).is_some())?;
        Some((app, arguments.trim().to_owned()))
    }

    pub fn app(&self, target: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.target == target)
    }

    /// Replace the files with a new scan while keeping the app list.
    pub(crate) fn replace_files(&mut self, mut new: Index) {
        new.apps = std::mem::take(&mut self.apps);
        *self = new;
    }

    /// Restore the lookup table, which is not stored in snapshots.
    fn rebuild_lookup(&mut self) {
        self.dir_ids = (0..).zip(&self.dirs).map(|(id, dir)| (path_key(&dir.path), id)).collect();
    }

    fn dir_id(&self, path: &str) -> Option<u32> {
        let id = *self.dir_ids.get(&path_key(path))?;
        same_name(&self.dirs[id as usize].path, path).then_some(id)
    }

    pub fn contains_dir(&self, path: &str) -> bool {
        self.dir_id(path).is_some()
    }

    pub(crate) fn add_dir(&mut self, path: &str) -> u32 {
        if let Some(id) = self.dir_id(path) {
            return id;
        }
        let id = self.dirs.len() as u32;
        self.dirs.push(Dir { path: path.into(), children: Vec::new() });
        self.dir_ids.insert(path_key(path), id);
        id
    }

    fn child(&self, dir: u32, name: &str) -> Option<u32> {
        self.dirs[dir as usize]
            .children
            .iter()
            .copied()
            .find(|&id| same_name(&self.entries[id as usize].name, name))
    }

    /// Names directly inside a folder, and whether each is itself a folder.
    pub(crate) fn children(&self, folder: &str) -> Vec<(String, bool)> {
        let Some(id) = self.dir_id(folder) else { return Vec::new() };
        self.dirs[id as usize]
            .children
            .iter()
            .map(|&c| &self.entries[c as usize])
            .map(|e| (e.name.to_string(), e.kind == Kind::Folder))
            .collect()
    }

    /// Add without looking for an existing entry; for fresh scans only.
    pub(crate) fn push_new(&mut self, parent: &str, name: &str, is_dir: bool) {
        let dir = self.add_dir(parent);
        self.insert(dir, name, is_dir);
        if is_dir {
            self.add_dir(&join(parent, name));
        }
    }

    fn insert(&mut self, dir: u32, name: &str, is_dir: bool) {
        let kind = if is_dir { Kind::Folder } else { Kind::of_file(name) };
        let entry = Entry { name: name.into(), dir, kind };
        let id = if let Some(id) = self.free.pop() {
            self.entries[id as usize] = entry;
            id
        } else {
            self.entries.push(entry);
            self.entries.len() as u32 - 1
        };
        self.dirs[dir as usize].children.push(id);
    }

    /// Add or refresh one path, for example after a rename that changed case.
    pub fn upsert(&mut self, path: &str, is_dir: bool) {
        let Some((parent, name)) = split_path(path) else { return };
        let dir = self.add_dir(parent);
        match self.child(dir, name) {
            Some(id) if (self.entries[id as usize].kind == Kind::Folder) == is_dir => {
                self.entries[id as usize].name = name.into();
            }
            Some(_) => {
                self.remove(path);
                self.insert(dir, name, is_dir);
            }
            None => self.insert(dir, name, is_dir),
        }
        if is_dir {
            self.add_dir(path);
        }
    }

    /// Remove a path and, for a folder, everything below it.
    pub fn remove(&mut self, path: &str) {
        if let Some((parent, name)) = split_path(path)
            && let Some(dir) = self.dir_id(parent)
            && let Some(id) = self.child(dir, name)
        {
            self.dirs[dir as usize].children.retain(|&c| c != id);
            self.free_entry(id);
        }
        if self.contains_dir(path) {
            for id in 0..self.dirs.len() {
                if is_within(&self.dirs[id].path, path) {
                    for child in std::mem::take(&mut self.dirs[id].children) {
                        self.free_entry(child);
                    }
                    // The slot stays so other ids remain valid; the next full scan compacts it.
                    self.dir_ids.remove(&path_key(&self.dirs[id].path));
                    self.dirs[id].path = "".into();
                }
            }
        }
    }

    fn free_entry(&mut self, id: u32) {
        self.entries[id as usize] = Entry { name: "".into(), dir: REMOVED, kind: Kind::Other };
        self.free.push(id);
    }

    /// Best matches for `text`, apps included. `boosts` maps a path or app
    /// target to extra score from past use.
    pub fn search(
        &self,
        text: &str,
        filter: &Filter,
        limit: usize,
        boosts: &HashMap<String, u32>,
    ) -> Vec<Hit> {
        if limit == 0 || (text.trim().is_empty() && filter.is_empty()) {
            return Vec::new();
        }
        let ranker = Ranker::new(text);
        let boost_names: std::collections::HashSet<&str> =
            boosts.keys().filter_map(|p| split_path(p)).map(|(_, name)| name).collect();

        // With several words, some may name a folder the file is in.
        let words = ranker.words();
        let all_words = (1u16 << words.len()) - 1;
        let contained = |text: &str| {
            let text = fold(text).to_lowercase();
            (0..).zip(&words).filter(|(_, w)| text.contains(**w)).fold(0u16, |mask, (i, _)| mask | 1 << i)
        };
        let dir_words: Vec<u16> = if words.is_empty() {
            Vec::new()
        } else {
            self.dirs.par_iter().map(|d| contained(&d.path)).collect()
        };

        let mut best: Vec<(u32, u32)> = self
            .entries
            .par_chunks(CHUNK)
            .enumerate()
            .map_init(
                || ranker.clone(),
                |ranker, (chunk, entries)| {
                    let mut found = Vec::new();
                    for (id, entry) in ((chunk * CHUNK) as u32..).zip(entries) {
                        if entry.dir == REMOVED || !filter.accepts(entry.kind, &entry.name) {
                            continue;
                        }
                        let by_name = ranker.score(&entry.name);
                        let mut score = match (by_name, dir_words.get(entry.dir as usize)) {
                            (Some(score), _) => score,
                            (None, Some(&above)) if above != 0 => {
                                let own = contained(&entry.name);
                                if own == 0 || own | above != all_words {
                                    continue;
                                }
                                let letters: usize = words.iter().map(|w| w.chars().count()).sum();
                                10 * letters as u32 + 15 * own.count_ones()
                            }
                            _ => continue,
                        };
                        let dir = &self.dirs[entry.dir as usize].path;
                        // Shallow files are more likely to be the user's own.
                        score += 12u32.saturating_sub(dir.bytes().filter(|b| *b == b'\\').count() as u32);
                        score += if entry.kind == Kind::Folder { 4 } else { 0 };
                        if boost_names.contains(&*entry.name) {
                            score += boosts.get(&join(dir, &entry.name)).copied().unwrap_or(0);
                        }
                        found.push((score, id));
                    }
                    keep_best(&mut found, limit);
                    found
                },
            )
            .reduce(Vec::new, |mut a, b| {
                a.extend(b);
                keep_best(&mut a, limit);
                a
            });
        best.sort_unstable_by_key(|&(score, id)| (std::cmp::Reverse(score), id));

        let mut ranker = ranker;
        let mut hits: Vec<Hit> = Vec::with_capacity(best.len());
        for app in self.apps.iter().filter(|_| filter.is_empty() || filter.kinds.contains(&Kind::App)) {
            if let Some(score) = app.score(&mut ranker) {
                hits.push(Hit {
                    score: score + boosts.get(&app.target).copied().unwrap_or(0),
                    highlight: ranker.highlight(&app.name),
                    name: app.name.clone(),
                    path: app.target.clone(),
                    kind: Kind::App,
                    detail: app.detail(),
                });
            }
        }
        for (score, id) in best {
            let entry = &self.entries[id as usize];
            hits.push(Hit {
                name: entry.name.to_string(),
                path: join(&self.dirs[entry.dir as usize].path, &entry.name),
                kind: entry.kind,
                score,
                highlight: ranker.highlight(&entry.name),
                detail: String::new(),
            });
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(limit);
        hits
    }

    /// Describe a previously used target; `None` if it no longer exists.
    pub fn describe(&self, target: &str) -> Option<Hit> {
        let hit = |name: &str, kind| Hit {
            name: name.into(),
            path: target.into(),
            kind,
            score: 0,
            highlight: Vec::new(),
            detail: String::new(),
        };
        if let Some(app) = self.app(target) {
            return Some(Hit { detail: app.detail(), ..hit(&app.name, Kind::App) });
        }
        let metadata = Path::new(target).metadata().ok()?;
        let (_, name) = split_path(target)?;
        Some(hit(name, if metadata.is_dir() { Kind::Folder } else { Kind::of_file(name) }))
    }
}

fn keep_best(found: &mut Vec<(u32, u32)>, limit: usize) {
    if found.len() > limit {
        found.select_nth_unstable_by_key(limit - 1, |&(score, id)| (std::cmp::Reverse(score), id));
        found.truncate(limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Index {
        let mut index = Index::default();
        for (path, is_dir) in [
            (r"D:\work", true),
            (r"D:\work\report.pdf", false),
            (r"D:\work\src", true),
            (r"D:\work\src\report.rs", false),
            (r"D:\work\src\deep", true),
            (r"D:\work\src\deep\report-old.pdf", false),
            (r"D:\workshop.txt", false),
            (r"D:\work\تقرير.docx", false),
        ] {
            index.upsert(path, is_dir);
        }
        index
    }

    fn paths(index: &Index, query: &str) -> Vec<String> {
        let (filter, text) = crate::filters::parse(query);
        index.search(&text, &filter, 10, &HashMap::new()).into_iter().map(|h| h.path).collect()
    }

    #[test]
    fn search_with_filters() {
        let index = sample();
        assert_eq!(paths(&index, "pdf:report"), [r"D:\work\report.pdf", r"D:\work\src\deep\report-old.pdf"]);
        assert_eq!(paths(&index, "code:report"), [r"D:\work\src\report.rs"]);
        assert_eq!(paths(&index, "dir:work"), [r"D:\work"]);
        assert_eq!(paths(&index, "تقرير"), [r"D:\work\تقرير.docx"]);
        assert_eq!(paths(&index, "pdf:").len(), 2);
        assert!(paths(&index, "").is_empty());
    }

    #[test]
    fn words_may_name_the_folder() {
        let index = sample();
        assert_eq!(paths(&index, "deep report"), [r"D:\work\src\deep\report-old.pdf"]);
        assert_eq!(paths(&index, "تقرير work"), [r"D:\work\تقرير.docx"]);
        // At least one word has to be in the name itself.
        assert!(paths(&index, "work src").iter().all(|p| p.ends_with("src")));
    }

    #[test]
    fn removing_a_folder_removes_its_contents_only() {
        let mut index = sample();
        index.remove(r"d:\WORK\src");
        assert_eq!(index.len(), 4);
        assert!(!index.contains_dir(r"D:\work\src\deep"));
        assert_eq!(paths(&index, "report"), [r"D:\work\report.pdf"]);
        index.remove(r"D:\work");
        assert_eq!(paths(&index, "work"), [r"D:\workshop.txt"]);
        assert_eq!(index.len(), 1);
    }

    #[test]
    fn upsert_is_idempotent_and_reuses_slots() {
        let mut index = sample();
        let (count, slots) = (index.len(), index.entries.len());
        index.upsert(r"D:\work\REPORT.pdf", false);
        assert_eq!(index.len(), count);
        assert_eq!(paths(&index, "pdf:report")[0], r"D:\work\REPORT.pdf");
        index.remove(r"D:\work\REPORT.pdf");
        index.upsert(r"D:\work\new.pdf", false);
        assert_eq!((index.len(), index.entries.len()), (count, slots));
    }

    #[test]
    fn a_folder_can_replace_a_file() {
        let mut index = sample();
        index.upsert(r"D:\work\report.pdf", true);
        assert_eq!(paths(&index, "dir:report"), [r"D:\work\report.pdf"]);
        assert!(index.contains_dir(r"D:\work\report.pdf"));
    }

    #[test]
    fn apps_and_usage_affect_order() {
        let mut index = sample();
        index.set_apps(vec![App {
            name: "Report Builder".into(),
            target: "app-id".into(),
            ..App::default()
        }]);
        let boosts = HashMap::from([(r"D:\work\src\deep\report-old.pdf".to_owned(), 200)]);
        let (filter, text) = crate::filters::parse("report");
        let hits = index.search(&text, &filter, 10, &boosts);
        assert_eq!(hits[0].name, "report-old.pdf");
        assert!(hits.iter().any(|h| h.kind == Kind::App && h.path == "app-id"));
        assert_eq!(paths(&index, "app:report"), ["app-id"]);
    }

    #[test]
    fn path_helpers() {
        assert_eq!(split_path(r"C:\a"), Some((r"C:\", "a")));
        assert_eq!(split_path(r"C:\"), None);
        assert_eq!(join(r"C:\", "a"), r"C:\a");
        assert!(is_within(r"C:\A\b", r"c:\a"));
        assert!(is_within(r"C:\a", r"C:\"));
        assert!(!is_within(r"C:\ab", r"C:\a"));
    }
}
