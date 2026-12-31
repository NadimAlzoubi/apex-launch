//! Rename many files by one pattern, and take it back.

use std::collections::{HashMap, HashSet};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

use super::{Control, Field, Finished, Form, Watch, name_of, natural};
use crate::folder::date;
use crate::os;

/// Patterns to start from; the first one keeps the name.
pub const PATTERNS: [&str; 5] = ["{name}", "{name} {n}", "{n} {name}", "{date} {name}", "{folder} {n}"];
const PATTERN_NAMES: &[&str] =
    &["Name", "Name and number", "Number and name", "Date and name", "Folder and number"];
const LETTERS: &[&str] = &["Unchanged", "small", "CAPITALS", "Each Word"];
const ORDERS: &[&str] = &["As listed", "Name", "Oldest first", "Newest first"];
const LOG: &str = "renamed.txt";
const REMEMBERED: usize = 20;

pub fn fields() -> Vec<Field> {
    vec![
        Field::new("preset", "New name", Control::Choice(PATTERN_NAMES, 0)),
        Field::new("pattern", "Pattern", Control::Text(PATTERNS[0].into(), "{name} {n} {date} {folder}")),
        Field::new("find", "Replace", Control::Text(String::new(), "Text in the name")),
        Field::new("with", "With", Control::Text(String::new(), "Nothing, so it is removed")),
        Field::new("letters", "Letters", Control::Choice(LETTERS, 0)),
        Field::new("first", "First number", Control::Text("1".into(), "1")),
        Field::new("order", "Order", Control::Choice(ORDERS, 0)),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub from: PathBuf,
    /// The new name, with its extension.
    pub name: String,
    pub problem: Option<&'static str>,
}

impl Step {
    fn to(&self) -> PathBuf {
        self.from.with_file_name(&self.name)
    }

    pub fn is_change(&self) -> bool {
        name_of(&self.from) != self.name
    }
}

/// How Windows compares names.
fn same(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn problem_with(name: &str) -> Option<&'static str> {
    const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_lowercase();
    let is_port = (stem.starts_with("com") || stem.starts_with("lpt"))
        && stem.len() == 4
        && stem.as_bytes()[3].is_ascii_digit();
    if name.is_empty() {
        Some("The name would be empty")
    } else if name.chars().any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        Some(r#"Not allowed in names: < > : " / \ | ? *"#)
    } else if RESERVED.contains(&&*stem) || is_port {
        Some("Windows reserves this name")
    } else if name.encode_utf16().count() > 255 {
        Some("The name is too long")
    } else {
        None
    }
}

fn each_word(text: &str) -> String {
    let mut starts = true;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if starts {
            out.extend(c.to_uppercase())
        } else {
            out.extend(c.to_lowercase())
        }
        starts = !c.is_alphanumeric() && c != '\'';
    }
    out
}

/// Replace without regard to capitals. Compares letter by letter, because
/// lower case can have another length.
fn replace(text: &str, find: &str, with: &str) -> String {
    let wanted: Vec<char> = find.chars().flat_map(char::to_lowercase).collect();
    if wanted.is_empty() {
        return text.into();
    }
    let (mut out, mut rest) = (String::new(), text);
    'text: while let Some(first) = rest.chars().next() {
        let (mut at, mut seen) = (0, 0);
        for c in rest.chars() {
            if seen >= wanted.len() {
                break;
            }
            for lower in c.to_lowercase() {
                if wanted.get(seen) != Some(&lower) {
                    out.push(first);
                    rest = &rest[first.len_utf8()..];
                    continue 'text;
                }
                seen += 1;
            }
            at += c.len_utf8();
        }
        if seen < wanted.len() {
            break;
        }
        out.push_str(with);
        rest = &rest[at..];
    }
    out + rest
}

/// Old and new names, in the order in which they are numbered.
pub fn plan(form: &Form) -> Vec<Step> {
    let written = |path: &Path| std::fs::metadata(path).map_or(0, |m| m.last_write_time());
    let mut files = form.files.clone();
    match form.choice("order") {
        1 => files.sort_by_cached_key(|f| natural(&name_of(f))),
        2 => files.sort_by_cached_key(|f| written(f)),
        3 => files.sort_by_cached_key(|f| std::cmp::Reverse(written(f))),
        _ => {}
    }
    let pattern = form.text("pattern");
    let first: usize = latin_digits(form.text("first")).trim().parse().unwrap_or(1);
    let digits = (first + files.len().saturating_sub(1)).to_string().len().max(2);
    let mut steps: Vec<Step> = Vec::with_capacity(files.len());
    for (index, from) in files.into_iter().enumerate() {
        let old = name_of(&from);
        // `.gitignore` is a name, not an extension.
        let (stem, extension) = match old.rfind('.').filter(|at| *at > 0) {
            Some(at) => old.split_at(at),
            None => (&*old, ""),
        };
        let stem = replace(stem, form.text("find"), form.text("with"));
        let stem = match form.choice("letters") {
            1 => stem.to_lowercase(),
            2 => stem.to_uppercase(),
            3 => each_word(&stem),
            _ => stem,
        };
        let number = format!("{:0digits$}", first + index);
        let day = || date(written(&from));
        let folder = || from.parent().map(name_of).unwrap_or_default();
        let new = fill(pattern, |gap| match gap {
            "name" => Some(stem.clone()),
            "n" => Some(number.clone()),
            "date" => Some(day()),
            "folder" => Some(folder()),
            _ => None,
        });
        // Windows drops spaces and dots at the end without a word.
        let new = new.trim().trim_end_matches(['.', ' ']);
        let name = if new.is_empty() { String::new() } else { format!("{new}{extension}") };
        let problem = problem_with(&name);
        steps.push(Step { from, name, problem });
    }
    find_conflicts(&mut steps);
    steps
}

/// Put values in the gaps; an unknown `{gap}` stays as it is.
fn fill(pattern: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let (mut out, mut rest) = (String::new(), pattern);
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let gap = rest.find('}').and_then(|end| Some((value(&rest[1..end])?, end)));
        if let Some((value, end)) = gap {
            out.push_str(&value);
            rest = &rest[end + 1..];
        } else {
            out.push('{');
            rest = &rest[1..];
        }
    }
    out + rest
}

pub fn latin_digits(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            '،' => ',',
            c => c,
        })
        .collect()
}

fn find_conflicts(steps: &mut [Step]) {
    let mut wanted: HashMap<String, usize> = HashMap::new();
    for step in steps.iter() {
        *wanted.entry(same(&step.to())).or_default() += 1;
    }
    let leaving: HashSet<String> =
        steps.iter().filter(|s| s.problem.is_none() && s.is_change()).map(|s| same(&s.from)).collect();
    for step in steps.iter_mut().filter(|s| s.problem.is_none()) {
        let to = step.to();
        if wanted[&same(&to)] > 1 {
            step.problem = Some("Two files would get this name");
        } else if step.is_change()
            && same(&to) != same(&step.from)
            && !leaving.contains(&same(&to))
            && to.exists()
        {
            step.problem = Some("A file with this name exists already");
        }
    }
}

/// Never replaces a file, unlike `std::fs::rename`.
/// Fails when the new name is taken.
pub(crate) fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated and live until the call returns.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Carry out all moves or none. A name still in use by a file that moves later
/// is freed first, so files can also swap names.
fn move_all(moves: &[(PathBuf, PathBuf)], report: &dyn Fn(usize, usize)) -> Result<(), String> {
    let sources: HashSet<String> = moves.iter().map(|(from, _)| same(from)).collect();
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut parked = Vec::new();
    let mut work = || -> std::io::Result<()> {
        for (index, (from, to)) in moves.iter().enumerate() {
            report(index, moves.len());
            if same(from) != same(to) && sources.contains(&same(to)) {
                let place = from.with_file_name(format!("~rustydash-{}-{index}.tmp", std::process::id()));
                move_file(from, &place)?;
                done.push((from.clone(), place.clone()));
                parked.push((place, to.clone()));
            } else {
                move_file(from, to)?;
                done.push((from.clone(), to.clone()));
            }
        }
        for (place, to) in &parked {
            move_file(place, to)?;
            done.push((place.clone(), to.clone()));
        }
        Ok(())
    };
    let result = work();
    result.map_err(|error| {
        let stuck = done.iter().rev().filter(|(from, to)| move_file(to, from).is_err()).count();
        let why = error.raw_os_error().map_or_else(|| error.to_string(), |code| os::describe(code as u32));
        if stuck == 0 {
            format!("Nothing was renamed: {why}")
        } else {
            format!("{why}. {stuck} files kept their new name")
        }
    })
}

type Moves = Vec<(PathBuf, PathBuf)>;

/// Batches, oldest first: a line with the time, then `from<Tab>to`.
fn read_log(data: &Path) -> Vec<(String, Moves)> {
    let mut batches: Vec<(String, Moves)> = Vec::new();
    for line in std::fs::read_to_string(data.join(LOG)).unwrap_or_default().lines() {
        if let Some(time) = line.strip_prefix("# ") {
            batches.push((time.into(), Vec::new()));
        } else if let (Some((from, to)), Some((_, moves))) = (line.split_once('\t'), batches.last_mut()) {
            moves.push((from.into(), to.into()));
        }
    }
    batches
}

fn write_log(data: &Path, batches: &[(String, Moves)]) -> std::io::Result<()> {
    let mut text = String::new();
    for (time, moves) in &batches[batches.len().saturating_sub(REMEMBERED)..] {
        text += &format!("# {time}\n");
        for (from, to) in moves {
            text += &format!("{}\t{}\n", from.display(), to.display());
        }
    }
    std::fs::create_dir_all(data)?;
    let new = data.join("renamed.new");
    std::fs::write(&new, text)?;
    std::fs::rename(new, data.join(LOG))
}

pub fn run(form: &Form, watch: &Watch) -> Result<Finished, String> {
    let steps = plan(form);
    if let Some(problem) = steps.iter().find_map(|s| s.problem) {
        return Err(problem.into());
    }
    let moves: Moves = steps.iter().filter(|s| s.is_change()).map(|s| (s.from.clone(), s.to())).collect();
    if moves.is_empty() {
        return Err("The names would stay the same".into());
    }
    // Written first: without it there would be no way back.
    let mut log = read_log(watch.data);
    let now = os::Moment::now();
    log.push((format!("{} {}", now.date(), now.time()), moves.clone()));
    write_log(watch.data, &log).map_err(|e| format!("Nothing was renamed: {e}"))?;
    if let Err(problem) = move_all(&moves, watch.report) {
        log.pop();
        let _ = write_log(watch.data, &log);
        return Err(problem);
    }
    let outputs = steps.iter().map(Step::to).collect();
    Ok(Finished { message: format!("Renamed {} files", moves.len()), outputs })
}

/// The last time files were renamed, and how many, when it can be undone.
pub fn last(data: &Path) -> Option<(String, usize)> {
    read_log(data).pop().map(|(time, moves)| (time, moves.len()))
}

/// Give the files of the last batch their old names back.
pub fn undo(data: &Path) -> Result<Finished, String> {
    let mut log = read_log(data);
    let (_, moves) = log.pop().ok_or("There is nothing to undo")?;
    let all = moves.len();
    // Files that were moved or deleted since are left alone.
    let back: Moves =
        moves.into_iter().map(|(from, to)| (to, from)).filter(|(now, _)| now.exists()).collect();
    move_all(&back, &|_, _| {})?;
    write_log(data, &log).map_err(|e| e.to_string())?;
    let message = if back.len() == all {
        format!("{all} files have their old names back")
    } else {
        format!("{} of {all} files have their old names back", back.len())
    };
    Ok(Finished { message, outputs: back.into_iter().map(|(_, old)| old).collect() })
}

#[cfg(test)]
mod tests {
    use super::super::Job;
    use super::super::tests::quietly;
    use super::*;

    fn form(folder: &Path, names: &[&str]) -> Form {
        for name in names {
            std::fs::write(folder.join(name), name).unwrap();
        }
        let mut form = Form::new(Job::Rename);
        form.add(names.iter().map(|n| folder.join(n)));
        form
    }

    fn names(form: &Form) -> Vec<String> {
        plan(form).into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn patterns() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Trip");
        std::fs::create_dir(&folder).unwrap();
        let mut form = form(&folder, &["IMG_1.JPG", "صورة img.png", "noext"]);
        assert_eq!(names(&form), ["IMG_1.JPG", "صورة img.png", "noext"]);
        form.set_text("pattern", "{folder} {n}");
        form.set_text("first", "٩");
        assert_eq!(names(&form), ["Trip 09.JPG", "Trip 10.png", "Trip 11"]);
        form.set_text("pattern", "{name}{x}");
        form.set_text("find", "img");
        form.set_text("with", "Photo");
        assert_eq!(names(&form), ["Photo_1{x}.JPG", "صورة Photo{x}.png", "noext{x}"]);
        form.set_text("pattern", "{date} {name}");
        assert!(names(&form)[0].starts_with("20"));
        assert_eq!(each_word("o'neil's BIG day"), "O'neil's Big Day");
        assert_eq!(replace("aXbxc", "x", ""), "abc");
        assert_eq!(replace("ab", "abc", "z"), "ab");
    }

    #[test]
    fn problems_are_found_before_anything_happens() {
        let dir = tempfile::tempdir().unwrap();
        let mut form = form(dir.path(), &["a.txt", "b.txt"]);
        std::fs::write(dir.path().join("taken 01.txt"), "").unwrap();
        for (pattern, bad) in
            [("same", 2), ("a/b {n}", 2), ("nul", 2), ("", 2), ("taken {n}", 1), ("x {n}", 0)]
        {
            form.set_text("pattern", pattern);
            assert_eq!(plan(&form).iter().filter(|s| s.problem.is_some()).count(), bad, "{pattern}");
            if bad > 0 {
                assert!(quietly(&form, dir.path()).is_err());
            }
        }
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"a.txt");
        assert!(last(dir.path()).is_none());
    }

    #[test]
    fn names_can_be_exchanged_and_restored() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut form = form(dir.path(), &["2.txt", "1.txt", "3.txt"]);
        form.set_text("pattern", "{n}");
        // 2 -> 01, 1 -> 02, 3 -> 03
        quietly(&form, &data).unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!((read("01.txt"), read("02.txt")), ("2.txt".into(), "1.txt".into()));
        // Now a real exchange: 01 <-> 02.
        let mut again = Form::new(Job::Rename);
        again.add(["02.txt", "01.txt"].map(|n| dir.path().join(n)));
        again.set_text("pattern", "{n}");
        quietly(&again, &data).unwrap();
        assert_eq!((read("01.txt"), read("02.txt")), ("1.txt".into(), "2.txt".into()));
        assert_eq!(last(&data).unwrap().1, 2);
        undo(&data).unwrap();
        assert_eq!(read("01.txt"), "2.txt");
        undo(&data).unwrap();
        assert_eq!(
            (read("1.txt"), read("2.txt"), read("3.txt")),
            ("1.txt".into(), "2.txt".into(), "3.txt".into())
        );
        assert!(undo(&data).is_err());
    }

    #[test]
    fn only_capitals_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut form = form(dir.path(), &["abc.txt"]);
        form.set("letters", Control::Choice(LETTERS, 2));
        quietly(&form, &dir.path().join("d")).unwrap();
        let found = std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e.file_name() == "ABC.txt");
        assert!(found);
    }

    #[test]
    fn a_failure_takes_everything_back() {
        let dir = tempfile::tempdir().unwrap();
        let moves = [
            (dir.path().join("a"), dir.path().join("x")),
            (dir.path().join("missing"), dir.path().join("y")),
        ];
        std::fs::write(&moves[0].0, "").unwrap();
        assert!(move_all(&moves, &|_, _| {}).unwrap_err().starts_with("Nothing was renamed"));
        assert!(moves[0].0.exists() && !moves[0].1.exists());
    }
}
