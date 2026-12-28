//! `empty`: folders with nothing in them, or only other empty folders.

use std::path::{Path, PathBuf};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone, walk};
use crate::os;

const SHOWN: usize = 200;

/// Adds the empty folders below `folder`, inner ones first. True if `folder`
/// itself holds nothing else.
fn collect(folder: &Path, found: &mut Vec<PathBuf>, cancelled: &dyn Fn() -> bool) -> bool {
    if cancelled() {
        return false;
    }
    // Unreadable is not empty, and neither is a folder holding a link.
    let Ok(entries) = std::fs::read_dir(folder) else { return false };
    let mut empty = true;
    for entry in entries {
        let Ok((entry, kind)) = entry.and_then(|e| e.file_type().map(|t| (e, t))) else {
            empty = false;
            continue;
        };
        let descend = kind.is_dir() && !walk::is_special(&entry.file_name().to_string_lossy());
        let path = entry.path();
        if descend && collect(&path, found, cancelled) {
            found.push(path);
        } else {
            empty = false;
        }
    }
    empty
}

/// Windows and installed programs keep empty folders on purpose.
fn is_off_limits(folder: &Path) -> bool {
    let mut system = vec![os::windows_folder()];
    system.extend(
        ["ProgramFiles", "ProgramFiles(x86)", "ProgramData"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from),
    );
    let folder = folder.to_string_lossy();
    system.iter().any(|s| {
        let s = s.to_string_lossy();
        crate::index::is_within(&folder, &s) || crate::index::is_within(&s, &folder)
    })
}

pub fn empty(ask: &Ask) -> Output {
    let root = match ask.folder("empty") {
        Ok(root) => root,
        Err(output) => return output,
    };
    let shown = root.to_string_lossy().into_owned();
    if is_off_limits(&root) {
        return Output::problem(
            "Choose a folder of your own",
            "Windows and programs need their empty folders",
        );
    }
    if !ask.started {
        return Output::one(
            Row::new(format!("Find empty folders in {shown}"), "").enter("Start", Effect::Start),
        );
    }
    ask.working("Looking for empty folders");
    let mut found = Vec::new();
    collect(&root, &mut found, ask.cancelled);
    if found.is_empty() {
        return Output::one(Row::new("No empty folders", shown).tone(Tone::Good));
    }
    let delete = Effect::Do(Task::DeleteEmpty { root: root.clone(), folders: found.clone() });
    let mut rows =
        vec![Row::new(format!("Delete all {} empty folders", found.len()), shown).enter("Delete", delete)];
    rows.extend(found.iter().rev().take(SHOWN).map(|folder| {
        let inner = folder.strip_prefix(&root).unwrap_or(folder).to_string_lossy().into_owned();
        Row::new(inner, "empty").enter("Show", Effect::Reveal(folder.to_string_lossy().into_owned()))
    }));
    Output::rows(rows).status(format!("{} empty folders", found.len()))
}

/// `remove_dir` refuses folders that are no longer empty, so files that
/// appeared since the search are safe.
pub fn delete(folders: &[PathBuf]) -> Outcome {
    let deleted = folders.iter().filter(|f| std::fs::remove_dir(f).is_ok()).count();
    let kept = folders.len() - deleted;
    match (deleted, kept) {
        (0, _) => Err(Failure::new("No folder could be deleted")),
        (n, 0) => Ok(Done::new(format!("Deleted {n} empty folders"))),
        (n, kept) => Ok(Done::new(format!("Deleted {n} empty folders, {kept} stayed"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn nested_empty_folders_are_found_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| dir.path().join(path);
        for path in ["a/b/c", "full/empty", "repo/.git/refs/tags", "late"] {
            std::fs::create_dir_all(at(path)).unwrap();
        }
        std::fs::write(at("full/file.txt"), "").unwrap();
        let mut found = Vec::new();
        assert!(!collect(dir.path(), &mut found, &|| false));
        found.sort();
        assert_eq!(found, [at("a"), at("a/b"), at("a/b/c"), at("full/empty"), at("late")]);

        found.clear();
        collect(dir.path(), &mut found, &|| false);
        // Something arrives between the search and the confirmation.
        std::fs::write(at("late/new.txt"), "x").unwrap();
        assert_eq!(delete(&found).unwrap().message, "Deleted 4 empty folders, 1 stayed");
        assert!(at("late/new.txt").exists() && at("full/file.txt").exists());
        assert!(at("repo/.git/refs/tags").exists());
        assert!(!at("a").exists());
    }

    #[test]
    fn system_folders_are_refused() {
        assert!(is_off_limits(&os::windows_folder()));
        assert!(is_off_limits(&os::windows_folder().join("Temp")));
        assert!(is_off_limits(Path::new(r"C:\")));
        assert!(!is_off_limits(&std::env::temp_dir()));
        assert_eq!(run_once(&mut empty, r"C:\Windows", true).rows[0].tone, Tone::Warning);
        assert!(run_once(&mut empty, "", false).hint);
    }
}
