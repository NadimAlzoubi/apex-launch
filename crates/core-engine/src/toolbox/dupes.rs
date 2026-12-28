//! `dupes`: same size first, then the same SHA-256.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rayon::prelude::*;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData,
};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    SHFILEOPSTRUCTW, SHFileOperationW,
};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone, walk};
use crate::os;

const GROUPS: usize = 60;
const BLOCK: usize = 256 * 1024;
/// Enough to tell most different files apart without reading them whole.
const START: u64 = 16 * 1024;

type Digest = [u8; 32];

struct Sha256(BCRYPT_HASH_HANDLE);

impl Sha256 {
    fn new() -> Option<Self> {
        let mut hash = std::ptr::null_mut();
        let none = std::ptr::null_mut();
        // SAFETY: the algorithm is a predefined constant; Windows allocates.
        let status =
            unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, none, 0, std::ptr::null(), 0, 0) };
        (status == 0).then_some(Self(hash))
    }

    fn add(&mut self, data: &[u8]) -> bool {
        // SAFETY: the length describes `data`.
        unsafe { BCryptHashData(self.0, data.as_ptr(), data.len() as u32, 0) == 0 }
    }

    fn finish(self) -> Option<Digest> {
        let mut digest = Digest::default();
        // SAFETY: SHA-256 has 32 bytes.
        (unsafe { BCryptFinishHash(self.0, digest.as_mut_ptr(), 32, 0) } == 0).then_some(digest)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

/// Hash the first `limit` bytes. `None` if unreadable or cancelled.
fn digest(path: &Path, limit: u64, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<Digest> {
    let mut file = std::fs::File::open(path).ok()?.take(limit);
    let mut hash = Sha256::new()?;
    let mut block = vec![0; BLOCK.min(limit as usize)];
    loop {
        match file.read(&mut block).ok()? {
            0 => return hash.finish(),
            _ if cancelled() => return None,
            length => hash.add(&block[..length]).then_some(())?,
        }
    }
}

struct File {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

/// Split groups by a key; keep the parts with several files.
fn split<K: std::hash::Hash + Eq + Send>(
    groups: Vec<Vec<File>>,
    key: impl Fn(&File) -> Option<K> + Sync,
) -> Vec<Vec<File>> {
    groups
        .into_par_iter()
        .flat_map(|files| {
            let keys: Vec<Option<K>> = files.par_iter().map(&key).collect();
            let mut parts: HashMap<K, Vec<File>> = HashMap::new();
            for (file, key) in files.into_iter().zip(keys) {
                if let Some(key) = key {
                    parts.entry(key).or_default().push(file);
                }
            }
            parts.into_values().filter(|p| p.len() > 1).collect::<Vec<_>>()
        })
        .collect()
}

/// Groups of identical files, the most wasted space first. The oldest file of
/// each group comes first.
fn find(root: &Path, cancelled: &(dyn Fn() -> bool + Sync), progress: &dyn Fn(&str)) -> Vec<Vec<File>> {
    let mut sizes: HashMap<u64, Vec<File>> = HashMap::new();
    walk::files(root, true, &cancelled, &mut |entry, metadata| {
        if metadata.len() > 0 && walk::is_local(metadata) {
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            sizes.entry(metadata.len()).or_default().push(File {
                path: entry.path(),
                size: metadata.len(),
                modified,
            });
        }
    });
    let groups: Vec<_> = sizes.into_values().filter(|g| g.len() > 1).collect();
    let count: usize = groups.iter().map(Vec::len).sum();
    progress(&format!("Comparing {count} files of equal size"));
    let groups = split(groups, |f| digest(&f.path, START, cancelled));
    let bytes: u64 = groups.iter().flatten().map(|f| f.size).sum();
    progress(&format!("Reading {}", os::size(bytes)));
    let mut groups = split(groups, |f| digest(&f.path, u64::MAX, cancelled));
    for group in &mut groups {
        group.sort_by(|a, b| a.modified.cmp(&b.modified).then_with(|| a.path.cmp(&b.path)));
    }
    groups.sort_by_key(|g| (std::cmp::Reverse(wasted(g)), g[0].path.clone()));
    groups
}

fn wasted(group: &[File]) -> u64 {
    group[0].size * (group.len() as u64 - 1)
}

pub fn dupes(ask: &Ask) -> Output {
    let root = match ask.folder("dupes") {
        Ok(root) => root,
        Err(output) => return output,
    };
    let shown = root.to_string_lossy().into_owned();
    if !ask.started {
        let row = Row::new(
            format!("Find duplicate files in {shown}"),
            "Reads files of equal size; may take a while",
        );
        return Output::one(row.enter("Start", Effect::Start));
    }
    ask.working("Listing files");
    let groups = find(&root, ask.cancelled, &|text| ask.working(text));
    if groups.is_empty() {
        return Output::one(Row::new("No duplicate files", shown).tone(Tone::Good));
    }
    let total: u64 = groups.iter().map(|g| wasted(g)).sum();
    let mut rows = Vec::new();
    for group in groups.iter().take(GROUPS) {
        let first = &group[0];
        for (at, file) in group.iter().enumerate() {
            let path = file.path.to_string_lossy().into_owned();
            let name = file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let folder = file.path.parent().unwrap_or(&root).to_string_lossy().into_owned();
            let detail = if at == 0 {
                format!("oldest of {} · {} each · {folder}", group.len(), os::size(file.size))
            } else {
                format!("copy · {folder}")
            };
            // Its content must survive in another file.
            let twin = if at == 0 { &group[1] } else { first };
            let recycle = Task::RecycleDuplicate { file: file.path.clone(), twin: twin.path.clone() };
            rows.push(
                Row::new(name, detail)
                    .tone(if at == 0 { Tone::Good } else { Tone::Plain })
                    .enter("Show in folder", Effect::Reveal(path.clone()))
                    .more("Open", Effect::Open(path.clone()))
                    .more("Move to Recycle Bin…", Effect::Do(recycle))
                    .more("Copy path", Effect::Copy(path)),
            );
        }
    }
    let more = if groups.len() > GROUPS { format!(", the largest {GROUPS} shown") } else { String::new() };
    Output::rows(rows).status(format!("{} groups, {} wasted{more}", groups.len(), os::size(total)))
}

fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; BLOCK], vec![0; BLOCK]);
    loop {
        let length = a.read(&mut x)?;
        if length == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..length])?;
        if x[..length] != y[..length] {
            return Ok(false);
        }
    }
}

/// Things may have changed since the search, so compare once more.
pub fn recycle(file: &Path, twin: &Path) -> Outcome {
    if file == twin || !same_content(file, twin).unwrap_or(false) {
        return Err(Failure::new("Kept: no other identical copy exists any more"));
    }
    // A list of names, ended by an empty one.
    let mut from = os::wide(&file.to_string_lossy());
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        // Still warns when a drive has no Recycle Bin.
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING)
            as u16,
        ..Default::default()
    };
    // SAFETY: `from` is doubly NUL-terminated and outlives the call.
    let code = unsafe { SHFileOperationW(&mut operation) };
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    if code != 0 || operation.fAnyOperationsAborted != 0 {
        return Err(Failure::new(format!("{name} could not be moved to the Recycle Bin")));
    }
    Ok(Done::new(format!("Moved {name} to the Recycle Bin")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn sha256_is_correct() {
        let mut hash = Sha256::new().unwrap();
        assert!(hash.add(b"a") && hash.add(b"bc"));
        let text: String = hash.finish().unwrap().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(text, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn only_identical_files_are_grouped() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir_all(at("sub")).unwrap();
        // Same beginning and size, different end.
        let mut long = vec![7u8; 50_000];
        std::fs::write(at("long1"), &long).unwrap();
        *long.last_mut().unwrap() = 8;
        std::fs::write(at("long2"), &long).unwrap();
        for name in ["one.txt", "sub/two.txt", "three.txt"] {
            std::fs::write(at(name), "same").unwrap();
        }
        std::fs::write(at("other.txt"), "diff").unwrap();
        for name in ["empty1", "empty2"] {
            std::fs::write(at(name), "").unwrap();
        }
        let old = SystemTime::now() - std::time::Duration::from_secs(1000);
        std::fs::File::options().write(true).open(at("three.txt")).unwrap().set_modified(old).unwrap();
        let groups = find(dir.path(), &|| false, &|_| {});
        assert_eq!(groups.len(), 1);
        assert_eq!((groups[0].len(), &groups[0][0].path), (3, &at("three.txt")));
        let output = run_once(&mut dupes, dir.path().to_str().unwrap(), true);
        assert_eq!(output.rows.len(), 3);
        assert!(output.status.unwrap().contains("8 B wasted"));
        assert!(find(dir.path(), &|| true, &|_| {}).is_empty());
    }

    #[test]
    fn the_last_copy_is_never_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&a, "same").unwrap();
        assert!(recycle(&a, &b).is_err(), "the twin is gone");
        std::fs::write(&b, "diff").unwrap();
        assert!(recycle(&a, &b).is_err(), "the twin has changed");
        assert!(recycle(&a, &a).is_err());
        assert!(a.exists());
    }
}
