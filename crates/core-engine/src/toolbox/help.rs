//! `?`: what can be typed and pressed.

use super::{Ask, Effect, Output, Row, SPECS};
use crate::rank::Ranker;

const KEYS: &[(&str, &str)] = &[
    ("Enter", "Open, run, copy or paste"),
    ("Tab", "Options of a tool result; otherwise the next category"),
    ("Ctrl+K, right-click", "All options of a result"),
    ("Ctrl+1 … Ctrl+9", "Choose a result directly"),
    ("Ctrl+F", "Search in one folder, also on the network; there: its filters"),
    ("Ctrl+L, F5", "In that tab: choose another folder, read it again"),
    ("Ctrl+Enter", "Show in folder"),
    ("Ctrl+Shift+Enter", "Run as administrator"),
    ("Shift+Enter", "Copy a clip or snippet without pasting"),
    ("Ctrl+C", "Copy the path, result or text"),
    ("Ctrl+P, Ctrl+S, Shift+Del", "Pin a clip, save it as a snippet, remove it"),
    ("Ctrl+H, Ctrl+E, Ctrl+T, Ctrl+,", "Earlier searches, preview, keep the window on top, settings"),
    ("Esc", "Close"),
];

const PREFIXES: &[(&str, &str)] = &[
    (">", "Commands: lock, restart, rebuild index, …"),
    ("=", "Calculate. Works without it too: 12*3, 10 km to mi"),
    ("cb:", "Clipboard history"),
    (";", "Snippets. ;name=text saves one; {{date}} {{time}} {{clipboard}} are filled in"),
    ("pdf:", "One kind of file: pdf: code: doc: img: audio: video: zip: dir: app: ext:xlsx"),
    (
        "size:>10mb",
        "In folder: size:<100kb size:1mb-5mb date:today date:week date:30d date:2026 date:>2026-06",
    ),
    ("~\\", "Browse folders: ~\\  D:\\  %APPDATA%\\"),
];

/// What is typed or pressed, and what it does.
pub fn help_texts() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    PREFIXES.iter().chain(KEYS)
}

pub fn help(ask: &Ask) -> Output {
    let ranker = Ranker::new(ask.query);
    let wanted = |texts: &[&str]| ranker.is_empty() || texts.iter().any(|t| ranker.keyword(t).is_some());
    let mut rows = Vec::new();
    let mut specs: Vec<_> = SPECS.iter().filter(|s| s.name != "?" && wanted(&[s.name, s.about])).collect();
    // A tool with that name before those that only mention the word.
    specs.sort_by_key(|s| ranker.keyword(s.name).is_none());
    for spec in specs {
        rows.push(Row::new(spec.usage, spec.about).enter("Try", Effect::Input(format!("{} ", spec.name))));
    }
    for (prefix, about) in PREFIXES.iter().filter(|(p, a)| wanted(&[p, a])) {
        rows.push(Row::new(*prefix, *about).enter("Try", Effect::Input((*prefix).into())));
    }
    for (keys, about) in KEYS.iter().filter(|(k, a)| wanted(&[k, a])) {
        rows.push(Row::new(*keys, *about));
    }
    if rows.is_empty() {
        return Output::hint("Nothing about that", "? lists everything");
    }
    Output::rows(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn lists_every_tool_and_can_be_searched() {
        let all = run_once(&mut help, "", false).rows;
        assert_eq!(all.len(), SPECS.len() - 1 + PREFIXES.len() + KEYS.len());
        assert_eq!(run_once(&mut help, "print", false).rows[0].title, "print report.pdf");
        assert!(run_once(&mut help, "zzz", false).hint);
    }
}
