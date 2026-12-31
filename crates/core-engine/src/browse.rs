//! Walks the file system directly when a path is typed.

use std::path::Path;

use crate::filters::Kind;
use crate::index::{Hit, join, split_path};
use crate::rank::fold;

/// The full path meant by the input, if it is one: `D:\x`, `\\server\share`,
/// `~\x` or `%APPDATA%\x`. Forward slashes work too.
pub fn expand(input: &str, variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    let path = input.trim().trim_matches('"').replace('/', "\\");
    if let Some(rest) = path.strip_prefix('~') {
        return (rest.is_empty() || rest.starts_with('\\'))
            .then(|| variable("USERPROFILE"))?
            .map(|h| h + rest);
    }
    if let Some((name, rest)) = path.strip_prefix('%').and_then(|p| p.split_once('%')) {
        return variable(name).filter(|v| is_absolute(v)).map(|v| v + rest);
    }
    is_absolute(&path).then(|| if path.len() == 2 { path + "\\" } else { path })
}

fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    (drive && matches!(bytes.get(2), None | Some(b'\\')))
        || (path.starts_with(r"\\") && bytes.get(2).is_some_and(|b| *b != b'\\'))
}

/// `C:\`, `D:\`, … including connected network drives.
pub fn drives() -> Vec<String> {
    // SAFETY: takes and changes nothing.
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| format!("{}:\\", char::from(b'A' + i))).collect()
}

fn hit(name: &str, path: String, is_dir: bool, highlight: Vec<u32>) -> Hit {
    let kind = if is_dir { Kind::Folder } else { Kind::of_file(name) };
    Hit { name: name.into(), path, kind, score: 0, highlight, detail: String::new() }
}

/// `C:\x\setup.exe /quiet`, as typed: an existing file, and the arguments
/// after it, which must stay exactly as they are.
pub fn command(input: &str, variable: impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    let existing = |file: &str| {
        // Looking for a file on an unreachable server takes many seconds.
        expand(file, &variable).filter(|f| !f.starts_with(r"\\") && Path::new(f).is_file())
    };
    let input = input.trim();
    let (file, arguments) = match input.strip_prefix('"') {
        Some(quoted) => {
            let (file, arguments) = quoted.split_once('"')?;
            (existing(file)?, arguments)
        }
        None => input.match_indices(' ').find_map(|(at, _)| Some((existing(&input[..at])?, &input[at..])))?,
    };
    let arguments = arguments.trim();
    (!arguments.is_empty()).then(|| (file, arguments.into()))
}

/// The folder itself, then what is in it. After an unfinished last part, only
/// the names containing that part.
pub fn list(path: &str, limit: usize) -> Vec<Hit> {
    // Looking up an unreachable server takes many seconds, on every letter.
    if path.starts_with(r"\\") {
        return vec![hit(path, path.into(), true, Vec::new())];
    }
    let (folder, part) = match path.rfind('\\') {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => return Vec::new(),
    };
    let part = fold(part).to_lowercase();
    let folder = if folder.len() > 3 { folder.trim_end_matches('\\') } else { folder };
    let Ok(entries) = std::fs::read_dir(Path::new(folder)) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let lower = fold(&name).to_lowercase();
            let at = lower.find(&part)?;
            let is_dir =
                entry.file_type().is_ok_and(|t| t.is_dir() || (t.is_symlink() && entry.path().is_dir()));
            Some(((lower != part, at > 0, !is_dir, lower), name, is_dir))
        })
        .collect();
    found.sort();
    let mut hits = Vec::new();
    if part.is_empty() {
        hits.push(hit(split_path(folder).map_or(folder, |(_, name)| name), folder.into(), true, Vec::new()));
    }
    let letters = part.chars().count() as u32;
    hits.extend(found.into_iter().take(limit.saturating_sub(hits.len())).map(
        |((_, inside, ..), name, is_dir)| {
            let highlight = if inside { Vec::new() } else { (0..letters).collect() };
            hit(&name, join(folder, &name), is_dir, highlight)
        },
    ));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(input: &str) -> Option<String> {
        expand(input, |name| match name.to_uppercase().as_str() {
            "USERPROFILE" => Some(r"C:\Users\me".into()),
            "OS" => Some("Windows_NT".into()),
            _ => None,
        })
    }

    #[test]
    fn recognises_paths() {
        assert_eq!(expanded("d:").as_deref(), Some(r"d:\"));
        assert_eq!(expanded("D:/work/a").as_deref(), Some(r"D:\work\a"));
        assert_eq!(expanded(r#""C:\a b""#).as_deref(), Some(r"C:\a b"));
        assert_eq!(expanded(r"~\Desktop").as_deref(), Some(r"C:\Users\me\Desktop"));
        assert_eq!(expanded(r"%userprofile%\x").as_deref(), Some(r"C:\Users\me\x"));
        assert_eq!(expanded(r"\\nas\files").as_deref(), Some(r"\\nas\files"));
        for other in ["", "a", "pdf:x", "d:x", "~x", "%OS%", "%none%", "50%", r"\\", "ملف"] {
            assert_eq!(expanded(other), None, "{other}");
        }
    }

    #[test]
    fn commands_with_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my setup.exe");
        std::fs::write(&file, "").unwrap();
        let path = file.to_str().unwrap();
        let command = |line: &str| command(line, |_| None);
        let expected = Some((path.to_owned(), "/quiet \"a b\"".to_owned()));
        assert_eq!(command(&format!("{path} /quiet \"a b\"")), expected);
        assert_eq!(command(&format!("\"{path}\" /quiet \"a b\"")), expected);
        for other in [path, &format!("\"{path}\""), &format!("{path}x /quiet"), "ملف جديد"] {
            assert_eq!(command(other), None, "{other}");
        }
    }

    #[test]
    fn lists_and_narrows() {
        let root = std::env::temp_dir().join(format!("rustydash-browse-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Reports")).unwrap();
        for file in ["report.txt", "a-report.txt", "other.txt"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let names = |path: String| list(&path, 10).into_iter().map(|h| h.name).collect::<Vec<_>>();
        let base = root.to_str().unwrap();
        let own = root.file_name().unwrap().to_str().unwrap();
        assert_eq!(names(format!(r"{base}\")), [own, "Reports", "a-report.txt", "other.txt", "report.txt"]);
        assert_eq!(names(format!(r"{base}\rep")), ["Reports", "report.txt", "a-report.txt"]);
        assert!(names(format!(r"{base}\none\")).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
