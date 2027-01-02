//! `pdf`, `get`, `rename`, `phone`, `sqlite` and `speed`: the ways to the pages of their own.

use std::path::PathBuf;

use super::{Ask, Effect, Output, Row};
use crate::desk::{Job, name_of};

/// A file or folder typed after the name.
fn typed(ask: &Ask) -> Vec<PathBuf> {
    ask.path().filter(|p| p.exists()).into_iter().collect()
}

#[cfg(feature = "tool-pdf")]
pub fn pdf(ask: &Ask) -> Output {
    let files = typed(ask);
    let query = if files.is_empty() { ask.query } else { "" };
    let rows = crate::desk::pdf::matching(query).into_iter().map(|op| {
        let info = op.info();
        Row::new(info.title, info.about).enter("Open", Effect::Work(Job::Pdf(op), files.clone()))
    });
    // `pdf invoice` looks for a file, so the files come first.
    let rows: Vec<Row> = rows.collect();
    Output { hint: rows.is_empty(), ..Output::rows(rows) }
}

#[cfg(feature = "tool-download")]
pub fn get(ask: &Ask) -> Output {
    use crate::download::{host_of, parse_sha256, web_address};
    let mut words = ask.query.split_whitespace();
    let Some(typed) = words.next() else {
        return Output::one(
            Row::new("Downloads", "Type an address after get, or paste one on the page")
                .enter("Open", Effect::Download(None)),
        );
    };
    // `example.com/a.zip` is clear enough.
    let is_short = !typed.contains("://") && typed.split('/').next().is_some_and(|h| h.contains('.'));
    let url = if is_short { format!("https://{typed}") } else { typed.to_owned() };
    let Some(url) = web_address(&url) else {
        // Perhaps somebody searches for files with this word.
        return Output::hint("This is not a web address", "get https://example.com/file.zip");
    };
    let sha256 = match words.next() {
        None => None,
        Some(word) => match parse_sha256(word) {
            Some(digest) => Some(digest),
            None => return Output::problem("A SHA-256 has 64 digits from 0 to 9 and a to f", word),
        },
    };
    let detail = if sha256.is_some() { "The SHA-256 is checked at the end" } else { "" };
    Output::one(
        Row::new(format!("Download from {}", host_of(&url)), detail)
            .enter("Download", Effect::Download(Some((url, sha256)))),
    )
}

pub fn rename(ask: &Ask) -> Output {
    let mut rows = vec![
        Row::new("Rename files", "Numbers, dates, or other words, for many files at once")
            .enter("Open", Effect::Work(Job::Rename, typed(ask))),
    ];
    if let Some((time, count)) = crate::desk::rename::last(&ask.env.data) {
        rows.push(
            Row::new("Undo the last renaming", format!("{count} files · {time}"))
                .enter("Undo", Effect::UndoRename),
        );
    }
    Output::rows(rows)
}

#[cfg(feature = "tool-phone")]
pub fn phone(ask: &Ask) -> Output {
    Output::one(
        Row::new("Connect a phone", "Files, the screen of this PC, scans and text")
            .enter("Open", Effect::Phone(typed(ask))),
    )
}

pub fn sqlite(ask: &Ask) -> Output {
    let choose = Row::new("Choose a database", "Files such as .db, .sqlite and .sqlite3")
        .enter("Open", Effect::Database(None));
    if ask.query.is_empty() {
        return Output::one(choose);
    }
    let is_typed = ask.path().is_some();
    let files = ask.files().into_iter().map(PathBuf::from);
    // By name while searching; whoever types a path knows what it is.
    let files = files.filter(|f| f.is_file() && (is_typed || crate::sqlite::has_name(&name_of(f))));
    let rows: Vec<Row> = files
        .take(20)
        .map(|file| {
            let folder = file.parent().unwrap_or(&file).to_string_lossy().into_owned();
            Row::new(name_of(&file), folder).enter("Open", Effect::Database(Some(file)))
        })
        .collect();
    if rows.is_empty() {
        return Output { hint: true, ..Output::rows(vec![choose]) };
    }
    Output::rows(rows)
}

#[cfg(feature = "tool-net-live")]
pub fn speed(_: &Ask) -> Output {
    Output::one(
        Row::new("Network speed", "Download and upload now, on every connection")
            .enter("Open", Effect::Speed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[cfg(feature = "tool-pdf")]
    #[test]
    fn pdf_tools_are_found_in_both_languages() {
        use crate::desk::pdf::Op;
        assert_eq!(run_once(&mut pdf, "", false).rows.len(), Op::ALL.len());
        for (query, op) in
            [("merge", Op::Merge), ("دمج", Op::Merge), ("compr", Op::Compress), ("توقيع", Op::Sign)]
        {
            let output = run_once(&mut pdf, query, false);
            assert_eq!(output.rows[0].effect, Effect::Work(Job::Pdf(op), vec![]), "{query}");
        }
        assert!(run_once(&mut pdf, "invoice 2026", false).rows.is_empty());
    }

    #[cfg(feature = "tool-download")]
    #[test]
    fn addresses_to_download() {
        let effect = |query: &str| run_once(&mut get, query, false).rows.remove(0).effect;
        let hash = "0".repeat(63) + "a";
        let mut digest = [0; 32];
        digest[31] = 10;
        assert_eq!(effect(""), Effect::Download(None));
        assert_eq!(
            effect("a.example/b.zip"),
            Effect::Download(Some(("https://a.example/b.zip".into(), None)))
        );
        assert_eq!(
            effect(&format!("http://a.example/b {hash}")),
            Effect::Download(Some(("http://a.example/b".into(), Some(digest))))
        );
        for bad in ["hello", "ftp://a.example/b", "https://a.example/b 123"] {
            assert_eq!(effect(bad), Effect::Nothing, "{bad}");
        }
    }

    #[test]
    fn a_typed_path_is_taken_along() {
        let folder = std::env::temp_dir();
        let output = run_once(&mut rename, folder.to_str().unwrap(), false);
        assert_eq!(output.rows[0].effect, Effect::Work(Job::Rename, vec![folder]));
    }
}
