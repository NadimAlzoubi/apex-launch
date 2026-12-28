//! Scope rules (roots, ignore globs, hidden files) and the parallel scanner.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::{DirEntry, WalkBuilder, WalkState};

use super::Index;
use crate::config::IndexConfig;

const BATCH: usize = 512;

/// What belongs in the index. Cheap to clone.
#[derive(Clone)]
pub struct Scope {
    pub roots: Vec<String>,
    ignore: Arc<GlobSet>,
    include_hidden: bool,
    /// Identifies these settings; a snapshot made with others is discarded.
    pub fingerprint: String,
}

impl Scope {
    pub fn new(config: &IndexConfig) -> Self {
        let configured = if config.roots.is_empty() { default_roots() } else { config.roots.clone() };
        let mut roots: Vec<String> = Vec::new();
        for root in configured {
            let mut root = root.to_string_lossy().replace('/', "\\");
            while root.ends_with('\\') && !root.ends_with(":\\") {
                root.pop();
            }
            if root.ends_with(':') {
                root.push('\\');
            }
            // A root inside another root would be indexed twice.
            if !root.is_empty() && !roots.iter().any(|r| super::is_within(&root, r)) {
                roots.retain(|r| !super::is_within(r, &root));
                roots.push(root);
            }
        }
        let mut builder = GlobSetBuilder::new();
        for pattern in &config.ignore {
            // Config::parse has already rejected invalid patterns.
            if let Ok(glob) = GlobBuilder::new(pattern).case_insensitive(true).literal_separator(true).build()
            {
                builder.add(glob);
            }
        }
        Self {
            fingerprint: format!("{roots:?}{:?}{}", config.ignore, config.include_hidden),
            roots,
            ignore: Arc::new(builder.build().unwrap_or_else(|_| GlobSet::empty())),
            include_hidden: config.include_hidden,
        }
    }

    pub fn ignores(&self, path: &Path) -> bool {
        self.ignore.is_match(path)
    }

    fn hides(&self, metadata: &std::fs::Metadata) -> bool {
        !self.include_hidden && is_hidden(metadata)
    }

    /// Scan every root into a new index.
    pub fn scan_all(&self, progress: &AtomicUsize, cancel: &AtomicBool) -> Index {
        let mut index = Index::default();
        for root in &self.roots {
            index.add_dir(root);
            self.scan_into(Path::new(root), progress, cancel, |found| {
                for item in found {
                    index.push_new(&item.parent, &item.name, item.is_dir);
                }
            });
        }
        index
    }

    /// Walk below `root` (not including it), handing over batches of entries.
    pub fn scan_into(
        &self,
        root: &Path,
        progress: &AtomicUsize,
        cancel: &AtomicBool,
        mut receive: impl FnMut(Vec<Found>),
    ) {
        let (sender, receiver) = crossbeam_channel::bounded::<Vec<Found>>(64);
        // Leave cores free: a scan must not make the PC feel slow.
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 8));
        let scope = self.clone();
        let walker = WalkBuilder::new(root)
            .standard_filters(false)
            .follow_links(false)
            .threads(threads)
            .filter_entry(move |entry| {
                entry.depth() == 0
                    || !(scope.ignores(entry.path()) || entry.metadata().is_ok_and(|m| scope.hides(&m)))
            })
            .build_parallel();
        std::thread::scope(|threads| {
            threads.spawn(move || {
                walker.run(|| {
                    let mut batch = Batch { items: Vec::with_capacity(BATCH), sender: sender.clone() };
                    Box::new(move |entry| {
                        if cancel.load(Ordering::Relaxed) {
                            return WalkState::Quit;
                        }
                        // Unreadable folders are skipped, as in Explorer's search.
                        if let Ok(entry) = entry
                            && let Some(found) = Found::new(&entry)
                        {
                            progress.fetch_add(1, Ordering::Relaxed);
                            batch.items.push(found);
                            if batch.items.len() >= BATCH {
                                batch.flush();
                            }
                        }
                        WalkState::Continue
                    })
                });
            });
            for batch in receiver {
                receive(batch);
            }
        });
    }

    /// Bring one path up to date with the disk. `index` runs the given closure
    /// with the index locked; disk access happens outside it.
    pub fn refresh(&self, path: &str, cancel: &AtomicBool, index: &parking_lot::RwLock<Index>) {
        let Some((parent, _)) = super::split_path(path) else { return };
        // A parent that is not indexed is outside the roots, ignored or hidden.
        if !index.read().contains_dir(parent) {
            return;
        }
        let metadata = std::fs::symlink_metadata(path);
        let metadata = match metadata {
            Ok(m) if !self.ignores(Path::new(path)) && !self.hides(&m) => m,
            _ => {
                index.write().remove(path);
                return;
            }
        };
        let is_dir = metadata.is_dir();
        let is_new_dir = is_dir && !index.read().contains_dir(path);
        index.write().upsert(path, is_dir);
        if is_new_dir {
            // It may have arrived with contents, e.g. moved in from elsewhere.
            self.scan_into(Path::new(path), &AtomicUsize::new(0), cancel, |found| {
                let mut index = index.write();
                for item in found {
                    index.upsert(&super::join(&item.parent, &item.name), item.is_dir);
                }
            });
        }
    }
}

impl Scope {
    /// Make one indexed folder's direct contents match the disk.
    pub fn refresh_folder(&self, folder: &str, cancel: &AtomicBool, index: &parking_lot::RwLock<Index>) {
        if !index.read().contains_dir(folder) {
            return;
        }
        let Ok(listing) = std::fs::read_dir(folder) else {
            // Deleted, or no longer readable; its parent's refresh handles both.
            return;
        };
        let on_disk: HashMap<String, bool> = listing
            .flatten()
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.file_type().ok()?.is_dir())))
            .collect();
        let indexed: HashMap<String, bool> = index.read().children(folder).into_iter().collect();
        // Removals first, so a rename that only changes case is not undone.
        for name in indexed.keys().filter(|name| !on_disk.contains_key(*name)) {
            index.write().remove(&super::join(folder, name));
        }
        // `refresh` applies the ignore and hidden rules to each new name.
        for (name, is_dir) in &on_disk {
            if indexed.get(name) != Some(is_dir) {
                self.refresh(&super::join(folder, name), cancel, index);
            }
        }
    }
}

pub struct Found {
    parent: String,
    name: String,
    is_dir: bool,
}

impl Found {
    fn new(entry: &DirEntry) -> Option<Self> {
        if entry.depth() == 0 {
            return None;
        }
        Some(Self {
            // Names that are not valid Unicode cannot be typed or displayed.
            parent: entry.path().parent()?.to_str()?.to_owned(),
            name: entry.file_name().to_str()?.to_owned(),
            is_dir: entry.file_type().is_some_and(|t| t.is_dir()),
        })
    }
}

struct Batch {
    items: Vec<Found>,
    sender: crossbeam_channel::Sender<Vec<Found>>,
}

impl Batch {
    fn flush(&mut self) {
        if !self.items.is_empty() {
            let _ = self.sender.send(std::mem::replace(&mut self.items, Vec::with_capacity(BATCH)));
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(windows)]
fn is_hidden(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(_: &std::fs::Metadata) -> bool {
    false
}

/// The user's folder plus every fixed drive other than the system drive.
fn default_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = std::env::var_os("USERPROFILE").map(PathBuf::from).into_iter().collect();
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        const DRIVE_FIXED: u32 = 3;
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        for letter in 'A'..='Z' {
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            // SAFETY: `wide` is a valid NUL-terminated string.
            let fixed = unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_FIXED;
            if fixed && !root.to_ascii_uppercase().starts_with(&system.to_ascii_uppercase()) {
                roots.push(root.into());
            }
        }
    }
    roots
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;

    use crate::filters::Filter;

    fn scope(root: &Path, ignore: &[&str]) -> Scope {
        Scope::new(&IndexConfig {
            roots: vec![root.into()],
            ignore: ignore.iter().map(|s| (*s).to_owned()).collect(),
            ..IndexConfig::default()
        })
    }

    fn found(index: &Index, name: &str) -> bool {
        index.search(name, &Filter::default(), 50, &HashMap::new()).iter().any(|h| h.name == name)
    }

    #[test]
    fn scan_honours_ignores_and_nesting() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["src/inner", "node_modules/pkg", "مشاريع"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        for file in ["src/inner/main.rs", "node_modules/pkg/index.js", "مشاريع/خطة.docx", "x.TMP"] {
            fs::write(dir.path().join(file), "").unwrap();
        }
        let scope = scope(dir.path(), &["**/node_modules", "**/*.tmp"]);
        let count = AtomicUsize::new(0);
        let index = scope.scan_all(&count, &AtomicBool::new(false));
        assert_eq!((index.len(), count.into_inner()), (5, 5));
        assert!(found(&index, "main.rs") && found(&index, "خطة.docx"));
        assert!(!found(&index, "index.js") && !found(&index, "x.TMP"));
    }

    #[test]
    fn refresh_tracks_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        let scope = scope(dir.path(), &["**/skipped"]);
        let cancel = AtomicBool::new(false);
        let index = parking_lot::RwLock::new(scope.scan_all(&AtomicUsize::new(0), &cancel));

        fs::create_dir_all(dir.path().join("new/sub")).unwrap();
        fs::write(dir.path().join("new/sub/file.txt"), "").unwrap();
        scope.refresh(&format!("{root}\\new"), &cancel, &index);
        assert!(found(&index.read(), "file.txt"));

        fs::rename(dir.path().join("new"), dir.path().join("moved")).unwrap();
        scope.refresh(&format!("{root}\\new"), &cancel, &index);
        scope.refresh(&format!("{root}\\moved"), &cancel, &index);
        assert_eq!(index.read().len(), 3);
        assert!(index.read().contains_dir(&format!("{root}\\moved\\sub")));

        fs::create_dir_all(dir.path().join("skipped/x")).unwrap();
        scope.refresh(&format!("{root}\\skipped"), &cancel, &index);
        scope.refresh(&format!("{root}\\skipped\\x"), &cancel, &index);
        scope.refresh(r"Z:\elsewhere\file.txt", &cancel, &index);
        assert_eq!(index.read().len(), 3);
    }

    #[test]
    fn refresh_folder_finds_every_kind_of_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        for name in ["gone.txt", "case.txt", "kept.txt"] {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let scope = scope(dir.path(), &["**/*.tmp"]);
        let cancel = AtomicBool::new(false);
        let index = parking_lot::RwLock::new(scope.scan_all(&AtomicUsize::new(0), &cancel));
        fs::remove_file(dir.path().join("gone.txt")).unwrap();
        fs::rename(dir.path().join("case.txt"), dir.path().join("CASE.txt")).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/inner.txt"), "").unwrap();
        fs::write(dir.path().join("skip.tmp"), "").unwrap();
        scope.refresh_folder(&root, &cancel, &index);
        let index = index.read();
        assert_eq!(index.len(), 4);
        for name in ["CASE.txt", "kept.txt", "sub", "inner.txt"] {
            assert!(found(&index, name), "{name}");
        }
    }

    #[test]
    fn nested_roots_are_merged() {
        let config = IndexConfig {
            roots: vec![r"D:\a\b".into(), "D:/a/".into(), r"d:\A\c".into(), "E:".into()],
            ..IndexConfig::default()
        };
        assert_eq!(Scope::new(&config).roots, [r"D:\a", r"E:\"]);
    }
}
