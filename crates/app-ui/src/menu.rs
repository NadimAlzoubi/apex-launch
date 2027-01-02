//! What can be done with one result (Ctrl+K or right-click).

use std::borrow::Cow;

use core_engine::desk::Job;
use core_engine::filters::Kind;
use core_engine::index::App;
use core_engine::toolbox::Effect;

use crate::folder::Setting;
use crate::i18n::tr;
use crate::search::{Item, Row};
use crate::win::shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// What Enter does.
    Default,
    /// What Shift+Enter does with a clip or a snippet.
    CopyText,
    Admin,
    Reveal,
    PowerShell,
    OpenWith,
    CopyFile,
    CopyPath,
    CopyName,
    /// Open the page for this job with the file.
    Work(Job),
    #[cfg(feature = "tool-pdf")]
    PdfTools,
    #[cfg(feature = "tool-phone")]
    SendToPhone,
    /// Look into this database.
    Database,
    Pin,
    SaveAsSnippet,
    CloseWindow,
    Remove,
    /// The whole list that this entry is in.
    RemoveAll,
    /// Search in this folder, in the "In folder" tab.
    SearchHere,
    /// A filter of that tab.
    Folder(Setting),
    /// One of the extra choices of a tool result.
    Tool(usize),
    /// An earlier search, counted from the newest.
    Past(usize),
    ForgetPast,
}

/// In the language of the interface already.
pub struct Entry {
    pub choice: Choice,
    pub label: Cow<'static, str>,
    /// The shortcut that does the same without the menu.
    pub keys: &'static str,
}

pub struct Menu {
    pub title: String,
    pub entries: Vec<Entry>,
    pub selected: usize,
}

impl Menu {
    /// What was searched for before.
    pub fn of_past(searches: &[String]) -> Self {
        let mut entries: Vec<Entry> = searches
            .iter()
            .enumerate()
            .map(|(at, text)| Entry { choice: Choice::Past(at), label: text.clone().into(), keys: "" })
            .collect();
        entries.push(Entry { choice: Choice::ForgetPast, label: tr("Clear search history"), keys: "" });
        Self { title: tr("Earlier searches").into(), entries, selected: 0 }
    }

    /// What can be done with a PDF file.
    #[cfg(feature = "tool-pdf")]
    pub fn of_pdf(name: &str) -> Self {
        use core_engine::desk::pdf::Op;
        let ops = Op::ALL.into_iter().filter(|op| *op != Op::FromImages);
        let entries =
            ops.map(|op| Entry { choice: Choice::Work(Job::Pdf(op)), label: tr(op.info().title), keys: "" });
        Self { title: name.to_owned(), entries: entries.collect(), selected: 0 }
    }

    /// `app` is the entry behind an app result. `None` when there is only one
    /// thing to do anyway.
    pub fn of(row: &Row, app: Option<&App>, recent: bool) -> Option<Self> {
        let mut entries = Vec::new();
        let mut add =
            |choice, label: &'static str, keys| entries.push(Entry { choice, label: tr(label), keys });
        match &row.item {
            Item::Hit(hit) => {
                let is_app = hit.kind == Kind::App;
                let is_folder = hit.kind == Kind::Folder;
                let has_file = !is_app || app.is_some_and(|a| a.program.is_some());
                let elevates = match app {
                    Some(app) => shell::start_elevated(app).is_some(),
                    None => shell::elevated(&hit.path, "").is_some(),
                };
                add(Choice::Default, "Open", "Enter");
                if is_folder {
                    add(Choice::SearchHere, "Search in this folder", "");
                }
                if elevates && !is_folder {
                    add(Choice::Admin, "Run as administrator", "Ctrl Shift Enter");
                }
                if has_file {
                    add(Choice::Reveal, "Show in folder", "Ctrl Enter");
                    let here =
                        if is_folder { "Open PowerShell here" } else { "Open PowerShell in its folder" };
                    add(Choice::PowerShell, here, "");
                }
                if !is_app && !is_folder {
                    add(Choice::OpenWith, "Open with…", "");
                }
                #[cfg(feature = "tool-pdf")]
                match hit.kind {
                    Kind::Pdf => add(Choice::PdfTools, "PDF tools…", ""),
                    Kind::Image
                        if Job::Pdf(core_engine::desk::pdf::Op::FromImages).takes(hit.path.as_ref()) =>
                    {
                        add(
                            Choice::Work(Job::Pdf(core_engine::desk::pdf::Op::FromImages)),
                            "Pictures to PDF",
                            "",
                        );
                    }
                    _ => {}
                }
                if !is_app && !is_folder && core_engine::sqlite::has_name(&hit.name) {
                    add(Choice::Database, "Open the database here", "");
                }
                #[cfg(feature = "tool-phone")]
                if !is_app && !is_folder {
                    add(Choice::SendToPhone, "Send to phone", "");
                }
                if !is_app {
                    let label =
                        if is_folder { "Rename the files inside…" } else { "Rename with a pattern…" };
                    add(Choice::Work(Job::Rename), label, "");
                }
                if !is_app {
                    add(Choice::CopyFile, if is_folder { "Copy folder" } else { "Copy file" }, "");
                }
                if has_file {
                    add(Choice::CopyPath, "Copy path", if is_app { "" } else { "Ctrl C" });
                }
                add(Choice::CopyName, "Copy name", if is_app { "Ctrl C" } else { "" });
                if recent {
                    add(Choice::Remove, "Remove from recent", "Shift Del");
                    add(Choice::RemoveAll, "Remove all from recent", "");
                }
            }
            Item::Window(_) => {
                add(Choice::Default, "Switch to window", "Enter");
                add(Choice::CloseWindow, "Close window", "");
            }
            Item::Clip(clip) => {
                add(Choice::Default, "Paste", "Enter");
                add(Choice::CopyText, "Copy", "Shift Enter");
                add(Choice::Pin, if clip.pinned { "Unpin" } else { "Pin" }, "Ctrl P");
                add(Choice::SaveAsSnippet, "Save as snippet", "Ctrl S");
                add(Choice::Remove, "Remove", "Shift Del");
            }
            Item::Snippet(_) => {
                add(Choice::Default, "Paste", "Enter");
                add(Choice::CopyText, "Copy", "Shift Enter");
                add(Choice::Remove, "Remove", "Shift Del");
            }
            Item::Tool { row, .. } => {
                if row.effect != Effect::Nothing {
                    add(Choice::Default, row.verb, "Enter");
                }
                // The same thing twice would only be confusing.
                let others = row.more.iter().enumerate().filter(|(_, more)| more.effect != row.effect);
                entries.extend(others.map(|(at, more)| Entry {
                    choice: Choice::Tool(at),
                    label: tr(&more.label).into_owned().into(),
                    keys: "",
                }));
                if entries.is_empty() {
                    return None;
                }
            }
            Item::Run { .. } => {
                add(Choice::Default, "Run", "Enter");
                add(Choice::Admin, "Run as administrator", "Ctrl Shift Enter");
            }
            Item::Answer(_) | Item::Action(_) | Item::SaveSnippet { .. } | Item::Hint { .. } => return None,
        }
        Some(Self { title: row.title.clone(), entries, selected: 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_engine::index::{Hit, Source};

    fn choices(kind: Kind, path: &str, app: Option<&App>) -> Vec<Choice> {
        let hit = Hit {
            name: "x".into(),
            path: path.into(),
            kind,
            score: 0,
            highlight: vec![],
            detail: String::new(),
        };
        let row = Row { title: "x".into(), detail: String::new(), highlight: vec![], item: Item::Hit(hit) };
        Menu::of(&row, app, false).unwrap().entries.iter().map(|e| e.choice).collect()
    }

    #[test]
    fn administrator_only_for_programs() {
        let tool = App {
            target: r"C:\Windows\System32\cmd.exe".into(),
            program: Some(r"C:\Windows\System32\cmd.exe".into()),
            source: Source::Tool,
            ..App::default()
        };
        assert!(choices(Kind::App, &tool.target, Some(&tool)).contains(&Choice::Admin));
        let store = App { target: "Some.App!App".into(), ..App::default() };
        assert_eq!(choices(Kind::App, &store.target, Some(&store)), [Choice::Default, Choice::CopyName]);
        assert!(choices(Kind::Other, r"D:\setup.exe", None).contains(&Choice::Admin));
        assert!(!choices(Kind::Pdf, r"D:\a.pdf", None).contains(&Choice::Admin));
        assert!(!choices(Kind::Folder, r"D:\a.exe", None).contains(&Choice::Admin));
    }
}
