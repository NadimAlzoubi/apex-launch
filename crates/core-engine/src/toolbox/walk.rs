//! Going through folders without leaving them: links are never followed.

use std::fs::{DirEntry, Metadata};
use std::path::Path;

#[cfg(any(feature = "tool-disk", feature = "tool-dupes"))]
/// Online-only files (OneDrive and the like) are downloaded when read.
const NOT_LOCAL: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;

#[cfg(any(feature = "tool-disk", feature = "tool-dupes"))]
pub fn is_local(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & NOT_LOCAL == 0
}

/// Folders that tools must leave alone: they belong to Windows or have their
/// own rules about what may be missing.
pub fn is_special(name: &str) -> bool {
    ["$Recycle.Bin", "System Volume Information", ".git", ".svn", ".hg", "node_modules"]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
}

/// Real entries of a folder; nothing for one that cannot be read.
pub fn entries(folder: &Path) -> impl Iterator<Item = (DirEntry, bool)> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|entry| {
        let kind = entry.file_type().ok()?;
        // Rust reports junctions as symbolic links too.
        (!kind.is_symlink()).then_some((entry, kind.is_dir()))
    })
}

/// Call `each` for every file below `folder`. Stops when `cancelled`.
pub fn files(
    folder: &Path,
    skip_special: bool,
    cancelled: &dyn Fn() -> bool,
    each: &mut dyn FnMut(&DirEntry, &Metadata),
) {
    let mut open = vec![folder.to_path_buf()];
    while let Some(folder) = open.pop() {
        if cancelled() {
            return;
        }
        for (entry, is_dir) in entries(&folder) {
            if is_dir {
                if !(skip_special && is_special(&entry.file_name().to_string_lossy())) {
                    open.push(entry.path());
                }
            } else if let Ok(metadata) = entry.metadata() {
                each(&entry, &metadata);
            }
        }
    }
}
