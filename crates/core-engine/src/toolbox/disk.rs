//! `disk`: free space, and the largest folders below a path.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};

use super::{Ask, Effect, Output, Row, Tone, walk};
use crate::os::{self, wide};

const SHOWN: usize = 40;

/// Free and total bytes.
pub(super) fn space(path: &Path) -> Option<(u64, u64)> {
    let path = wide(&path.to_string_lossy());
    let (mut free, mut total) = (0, 0);
    // SAFETY: the path is NUL-terminated.
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (ok != 0 && total > 0).then_some((free, total))
}

fn space_row(name: &str, free: u64, total: u64, note: &str) -> Row {
    let used = 100 - (free.saturating_mul(100) / total).min(100);
    let tone = if used >= 90 { Tone::Warning } else { Tone::Good };
    let title = format!("{name}  {} free of {}", os::size(free), os::size(total));
    Row::new(title, format!("{used}% used{note}")).tone(tone)
}

fn drives() -> Vec<Row> {
    // SAFETY: no preconditions.
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|i| mask & 1 << i != 0).map(|i| char::from(b'A' + i));
    letters
        .filter_map(|letter| {
            let root = format!("{letter}:\\");
            let wide_root = wide(&root);
            // SAFETY: NUL-terminated.
            let kind = match unsafe { GetDriveTypeW(wide_root.as_ptr()) } {
                2 => " · removable",
                3 => "",
                // Asking an unreachable server for its size can take a minute.
                4 => {
                    let row = Row::new(format!("{letter}:  network drive"), "");
                    return Some(row.enter("Open", Effect::Open(root)));
                }
                5 => " · disc",
                _ => return None,
            };
            let mut label = [0u16; 64];
            // SAFETY: the label buffer and its length match; the rest is optional.
            unsafe {
                let none = std::ptr::null_mut();
                GetVolumeInformationW(
                    wide_root.as_ptr(),
                    label.as_mut_ptr(),
                    label.len() as u32,
                    none,
                    none,
                    none,
                    std::ptr::null_mut(),
                    0,
                )
            };
            let (free, total) = space(Path::new(&root))?;
            let label = os::narrow(&label);
            let label = if label.is_empty() { String::new() } else { format!(" · {label}") };
            let row = space_row(&format!("{letter}:"), free, total, &format!("{label}{kind}"));
            Some(
                row.enter("Largest folders", Effect::Input(format!("disk {root}")))
                    .more("Open", Effect::Open(root)),
            )
        })
        .collect()
}

/// Bytes below a folder. Subfolders are measured in parallel.
fn measure(folder: &Path, total: &AtomicU64, cancelled: &(dyn Fn() -> bool + Sync)) {
    if cancelled() {
        return;
    }
    let mut folders = Vec::new();
    let mut files = 0;
    for (entry, is_dir) in walk::entries(folder) {
        if is_dir {
            folders.push(entry.path());
        } else {
            files += entry.metadata().map_or(0, |m| if walk::is_local(&m) { m.len() } else { 0 });
        }
    }
    total.fetch_add(files, Ordering::Relaxed);
    folders.par_iter().for_each(|f| measure(f, total, cancelled));
}

struct Child {
    name: String,
    /// `None` for the files directly in the folder.
    path: Option<PathBuf>,
    size: AtomicU64,
}

pub fn disk(ask: &Ask) -> Output {
    if ask.query.is_empty() {
        return Output::rows(drives());
    }
    let root = match ask.folder("disk") {
        Ok(root) => root,
        Err(output) => return output,
    };
    let shown = root.to_string_lossy().into_owned();
    let mut top = Vec::new();
    if let Some((free, total)) = space(&root) {
        let drive = shown.get(..2).unwrap_or(&shown).to_uppercase();
        top.push(space_row(&drive, free, total, "").enter("Open", Effect::Open(shown.clone())));
    }
    if !ask.started {
        top.insert(
            0,
            Row::new(format!("Find the largest folders in {shown}"), "").enter("Start", Effect::Start),
        );
        return Output::rows(top);
    }

    let mut children = Vec::new();
    let mut own = 0;
    for (entry, is_dir) in walk::entries(&root) {
        if is_dir {
            let name = entry.file_name().to_string_lossy().into_owned();
            children.push(Child { name, path: Some(entry.path()), size: AtomicU64::new(0) });
        } else {
            own += entry.metadata().map_or(0, |m| if walk::is_local(&m) { m.len() } else { 0 });
        }
    }
    children.push(Child { name: "Files directly in here".into(), path: None, size: AtomicU64::new(own) });
    let list = |finished: bool| {
        let mut sizes: Vec<(u64, &Child)> = children
            .iter()
            .map(|c| (c.size.load(Ordering::Relaxed), c))
            .filter(|(size, _)| *size > 0)
            .collect();
        sizes.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
        let total: u64 = sizes.iter().map(|(size, _)| size).sum();
        let mut rows = top.clone();
        rows.extend(sizes.into_iter().take(SHOWN).map(|(size, child)| {
            let share = size as f64 * 100.0 / total.max(1) as f64;
            let row = Row::new(child.name.clone(), format!("{} · {share:.0}%", os::size(size)));
            match &child.path {
                Some(path) => {
                    let path = path.to_string_lossy().into_owned();
                    row.enter("Look inside", Effect::Input(format!("disk {path}")))
                        .more("Open", Effect::Open(path.clone()))
                        .more("Copy path", Effect::Copy(path))
                }
                None => row.enter("Open", Effect::Open(shown.clone())),
            }
        }));
        let state = if finished { "" } else { " so far…" };
        Output::rows(rows).status(format!("{} in {shown}{state}", os::size(total)))
    };
    let finished = std::sync::atomic::AtomicBool::new(false);
    let cancelled = ask.cancelled;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            children.par_iter().for_each(|child| {
                if let Some(path) = &child.path {
                    measure(path, &child.size, cancelled);
                }
            });
            finished.store(true, Ordering::Release);
        });
        let mut tick = 0;
        while !finished.load(Ordering::Acquire) {
            if tick % 10 == 1 {
                (ask.report)(list(false));
            }
            tick += 1;
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    });
    list(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn largest_folder_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("big/deep")).unwrap();
        std::fs::create_dir(dir.path().join("small")).unwrap();
        std::fs::write(dir.path().join("big/deep/a"), vec![0; 3000]).unwrap();
        std::fs::write(dir.path().join("small/b"), vec![0; 100]).unwrap();
        std::fs::write(dir.path().join("c"), vec![0; 900]).unwrap();
        let path = dir.path().to_str().unwrap();
        assert_eq!(run_once(&mut disk, path, false).rows[0].effect, Effect::Start);
        let output = run_once(&mut disk, path, true);
        let names: Vec<_> = output.rows[1..].iter().map(|r| &*r.title).collect();
        assert_eq!(names, ["big", "Files directly in here", "small"]);
        assert!(output.rows[1].detail.contains("75%"), "{}", output.rows[1].detail);
        assert!(output.status.unwrap().starts_with("3.9 KB"));
    }

    #[test]
    fn drives_are_listed() {
        assert!(drives().iter().any(|r| r.title.contains("free of")));
        assert!(run_once(&mut disk, "nonsense", false).hint);
        assert!(!run_once(&mut disk, r"C:\no\such\folder", true).hint);
    }
}
