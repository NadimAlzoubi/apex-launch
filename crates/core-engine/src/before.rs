//! A copy of a file as it was, in the Recycle Bin, before it is changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::desk::free_name;
use crate::os;

/// Changes that follow each other within this time belong together.
const TOGETHER: Duration = Duration::from_secs(30 * 60);
/// Nobody wants to wait for a copy of more than this.
const LARGEST: u64 = 1024 * 1024 * 1024;

/// What became of the version before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Before {
    /// It is in the Recycle Bin, since now or since a change shortly before.
    Kept,
    /// There is no Recycle Bin on this drive, no room, or the file is too large.
    Gone,
}

/// Remembers which files have a copy already.
#[derive(Default)]
pub struct Copies {
    kept: Mutex<HashMap<PathBuf, (Instant, Before)>>,
}

impl Copies {
    /// Call it before every change. `copy` writes the file as it is to the place
    /// it gets.
    pub fn keep(&self, path: &Path, copy: impl FnOnce(&Path) -> bool) -> Before {
        let mut all = self.kept.lock();
        all.retain(|_, (at, _)| at.elapsed() < TOGETHER);
        if let Some((at, before)) = all.get_mut(path) {
            *at = Instant::now();
            return *before;
        }
        let before = if is_copied(path, copy) { Before::Kept } else { Before::Gone };
        all.insert(path.into(), (Instant::now(), before));
        before
    }
}

fn is_copied(path: &Path, copy: impl FnOnce(&Path) -> bool) -> bool {
    let size = std::fs::metadata(path).map_or(u64::MAX, |m| m.len());
    if !os::has_bin(path)
        || size > LARGEST
        || size.saturating_add(size / 10) > path.parent().map_or(0, os::free_bytes)
    {
        return false;
    }
    let Some(folder) = path.parent() else { return false };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    // A dot in the time would look like the extension of another file.
    let time = os::Moment::now().stamp();
    let place = free_name(folder, &format!("{stem} (before {time})"), &extension);
    if !copy(&place) {
        let _ = std::fs::remove_file(&place);
        return false;
    }
    // Tests must not fill the Recycle Bin of whoever runs them.
    if cfg!(test) {
        return true;
    }
    let is_kept = os::recycle(&place);
    if !is_kept {
        let _ = std::fs::remove_file(&place);
    }
    is_kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_copy_for_changes_that_belong_together() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("list.txt");
        std::fs::write(&file, "one").unwrap();
        let copies = Copies::default();
        let keep = || copies.keep(&file, |to| std::fs::copy(&file, to).is_ok());
        assert_eq!(keep(), Before::Kept);
        std::fs::write(&file, "two").unwrap();
        assert_eq!(keep(), Before::Kept);
        let others: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.path()).collect();
        let old = others.iter().find(|p| **p != file).unwrap();
        assert!(others.len() == 2 && old.to_string_lossy().contains("list (before "));
        assert_eq!(std::fs::read(old).unwrap(), b"one");
        let other = dir.path().join("b.txt");
        std::fs::write(&other, "x").unwrap();
        assert_eq!(copies.keep(&other, |_| false), Before::Gone);
    }
}
