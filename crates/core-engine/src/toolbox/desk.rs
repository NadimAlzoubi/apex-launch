//! `pdf`, `rename`, `phone`, `remote` and `speed`: the ways to the pages of their own.

use std::path::PathBuf;

use super::{Ask, Effect, Output, Row};
use crate::desk::Job;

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
        Row::new("Connect a phone", "Send and receive files, scan paper, share text")
            .enter("Open", Effect::Phone(typed(ask))),
    )
}

#[cfg(feature = "tool-phone")]
pub fn remote(_: &Ask) -> Output {
    Output::one(
        Row::new("This PC on the phone", "See any window there, tap, scroll and type")
            .enter("Open", Effect::Remote),
    )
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

    #[test]
    fn a_typed_path_is_taken_along() {
        let folder = std::env::temp_dir();
        let output = run_once(&mut rename, folder.to_str().unwrap(), false);
        assert_eq!(output.rows[0].effect, Effect::Work(Job::Rename, vec![folder]));
    }
}
