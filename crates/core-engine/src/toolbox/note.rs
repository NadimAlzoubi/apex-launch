//! `note`: a plain text file with one timestamped line per note.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task};
use crate::os::Moment;

const SHOWN: usize = 30;
const TAIL: u64 = 64 * 1024;

pub fn save(file: &Path, text: &str, now: &Moment) -> Outcome {
    let failed = |e| Failure::io("The note was not saved", &e);
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    let line = format!("[{} {}] {}\r\n", now.date(), now.time(), text.trim());
    let mut open = std::fs::OpenOptions::new().create(true).append(true).open(file).map_err(failed)?;
    open.write_all(line.as_bytes()).map_err(failed)?;
    Ok(Done::new("Note saved"))
}

/// The newest notes first. Reads only the end of a long file.
fn recent(file: &Path) -> Vec<String> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut open = std::fs::File::open(file)?;
        let start = open.metadata()?.len().saturating_sub(TAIL);
        open.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        open.read_to_end(&mut bytes)?;
        if start > 0 {
            // Drop the line that was cut.
            let line = bytes.iter().position(|b| *b == b'\n').map_or(0, |at| at + 1);
            bytes.drain(..line);
        }
        Ok(bytes)
    };
    let bytes = read().unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    text.lines().rev().filter(|l| !l.trim().is_empty()).take(SHOWN).map(str::to_owned).collect()
}

pub fn note(ask: &Ask) -> Output {
    let file = ask.env.notes.lock().clone();
    let path = file.to_string_lossy().into_owned();
    if !ask.query.is_empty() {
        let row = Row::new(format!("Save note: {}", ask.query), "")
            .enter("Save", Effect::Do(Task::SaveNote { file, text: ask.query.into() }));
        return Output::one(row);
    }
    let mut rows: Vec<Row> = recent(&file)
        .into_iter()
        .map(|line| {
            // "[date time] text"
            let (when, text) = line
                .strip_prefix('[')
                .and_then(|l| l.split_once("] "))
                .map_or(("", line.as_str()), |(when, text)| (when, text));
            Row::new(text, when).copy(text)
        })
        .collect();
    if rows.is_empty() {
        return Output::hint("note text", "Saves the text with the time");
    }
    rows.push(Row::new("Open the notes file", path.clone()).enter("Open", Effect::Open(path)));
    Output::rows(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_appended_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/notes.txt");
        let now = Moment { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5 };
        assert!(recent(&file).is_empty());
        save(&file, " printer offline ", &now).unwrap();
        save(&file, "تم الإصلاح", &now).unwrap();
        assert_eq!(recent(&file), ["[2026-01-02 03:04] تم الإصلاح", "[2026-01-02 03:04] printer offline"]);
    }

    #[test]
    fn long_files_are_read_from_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "ملاحظة قديمة\n".repeat(20_000) + "last\n").unwrap();
        let notes = recent(&file);
        assert_eq!((notes.len(), &*notes[0]), (SHOWN, "last"));
        assert!(notes[1..].iter().all(|n| n == "ملاحظة قديمة"));
    }
}
