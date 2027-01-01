//! Turns input into rows on a worker thread, so typing never waits.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use core_engine::actions::{self, Action};
use core_engine::browse;
use core_engine::convert::Registry;
use core_engine::filters::{Filter, Kind};
use core_engine::index::Hit;
use core_engine::index::service::Indexer;
use core_engine::keyboard;
use core_engine::rank::Ranker;
use core_engine::router::{self, Route};
use core_engine::store::{Clip, Snippet, Store};
use core_engine::toolbox::{self, Effect};
use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::{Mutex, RwLock};

use crate::win::switcher::{self, OpenWindow};

/// State shared by the window, the worker and the clipboard listener.
pub struct Shared {
    pub indexer: Indexer,
    pub store: Mutex<Store>,
    pub converters: RwLock<Registry>,
    /// Set when files or apps changed, so that visible results get refreshed.
    pub changed: Arc<AtomicBool>,
    /// Whether the window is open, so that nothing is drawn for a hidden one.
    pub on_screen: Arc<AtomicBool>,
    /// What phones may do.
    #[cfg(feature = "tool-phone")]
    pub phone: crate::phone_host::Permits,
}

/// What Tab cycles through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Apps,
    Files,
    Folders,
    /// One folder, read directly; see `folder.rs`.
    Folder,
    Clipboard,
    Snippets,
    Commands,
}

impl Scope {
    pub const ALL: [Self; 8] = [
        Self::All,
        Self::Apps,
        Self::Files,
        Self::Folders,
        Self::Folder,
        Self::Clipboard,
        Self::Snippets,
        Self::Commands,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Files => "Files",
            Self::Folders => "Folders",
            Self::Folder => "In folder",
            Self::Clipboard => "Clipboard",
            Self::Snippets => "Snippets",
            Self::Commands => "Commands",
        }
    }

    pub fn next(self, backwards: bool) -> Self {
        let at = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        let step = if backwards { Self::ALL.len() - 1 } else { 1 };
        Self::ALL[(at + step) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Answer(String),
    Hit(Hit),
    Window(OpenWindow),
    Action(Action),
    Clip(Clip),
    Snippet(Snippet),
    SaveSnippet {
        name: String,
        body: String,
    },
    /// Puts text into the search field.
    Hint {
        input: String,
    },
    /// A typed command, as in the Windows "Run" dialog.
    Run {
        file: String,
        arguments: String,
    },
    /// Shared, because rows are copied for every frame and one may carry a
    /// long list of files.
    Tool {
        icon: &'static str,
        row: Arc<toolbox::Row>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    pub detail: String,
    pub highlight: Vec<u32>,
    pub item: Item,
}

impl Row {
    /// Whether the title and the detail are messages of this program. Names of
    /// files and texts of the user must be shown as they are.
    pub fn is_translated(&self) -> (bool, bool) {
        match &self.item {
            Item::Action(_) | Item::Hint { .. } => (true, true),
            Item::SaveSnippet { .. } => (true, false),
            Item::Hit(hit) => (false, hit.kind == Kind::App),
            Item::Clip(_) => (false, true),
            Item::Tool { row, .. } => {
                // A row about "D:\\Documents" is not about documents.
                let choices = row.more.iter().map(|choice| &choice.effect).chain([&row.effect]);
                let is_name = choices.into_iter().any(|effect| match effect {
                    Effect::Open(text) | Effect::Reveal(text) | Effect::Copy(text) | Effect::Input(text) => {
                        text.trim_end_matches('\\').ends_with(&self.title)
                    }
                    _ => false,
                });
                (!is_name, true)
            }
            _ => (false, false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

#[derive(Clone)]
pub struct Request {
    pub generation: u64,
    pub input: String,
    pub scope: Scope,
    pub limit: usize,
    /// Offered in `Scope::Folder` before anything is typed.
    pub recent_folders: Vec<String>,
}

pub struct Response {
    pub generation: u64,
    pub sections: Vec<Section>,
    /// What was searched instead, when the keyboard layout was wrong.
    pub corrected: Option<String>,
}

/// Start the worker. `wake` runs after each response is queued.
pub fn start(shared: Arc<Shared>, wake: impl Fn() + Send + 'static) -> (Sender<Request>, Receiver<Response>) {
    let (requests, incoming) = unbounded::<Request>();
    let (outgoing, responses) = unbounded();
    std::thread::Builder::new()
        .name("search".into())
        .spawn(move || {
            while let Ok(mut request) = incoming.recv() {
                // Only the newest input matters.
                while let Ok(newer) = incoming.try_recv() {
                    request = newer;
                }
                let (sections, corrected) = search(&shared, &request);
                let response = Response { generation: request.generation, sections, corrected };
                if outgoing.send(response).is_err() {
                    return;
                }
                wake();
            }
        })
        .expect("the OS can start a thread");
    (requests, responses)
}

/// Search; when nothing is found, try what the same keys mean in the other
/// keyboard layout.
pub fn search(shared: &Shared, request: &Request) -> (Vec<Section>, Option<String>) {
    let sections = search_as_typed(shared, request);
    if sections.is_empty() && !matches!(request.scope, Scope::Clipboard | Scope::Snippets | Scope::Folder) {
        for input in keyboard::other_layout(request.input.trim()) {
            let sections = search_as_typed(shared, &Request { input: input.clone(), ..request.clone() });
            if !sections.is_empty() {
                return (sections, Some(input));
            }
        }
    }
    (sections, None)
}

fn search_as_typed(shared: &Shared, request: &Request) -> Vec<Section> {
    let limit = request.limit;
    let text = request.input.trim();
    let mut sections = Vec::new();
    match request.scope {
        Scope::All => all(shared, request, &mut sections),
        Scope::Apps => push(&mut sections, "Apps", of_kind(shared, text, Kind::App, limit)),
        Scope::Folders => push(&mut sections, "Folders", of_kind(shared, text, Kind::Folder, limit)),
        Scope::Files => {
            let (filter, text) = core_engine::filters::parse(text);
            let hits = find(shared, &text, &filter, limit * 2);
            let files = hits.into_iter().filter(|h| !matches!(h.kind, Kind::App | Kind::Folder)).take(limit);
            push(&mut sections, "Files", files.map(hit_row).collect());
        }
        Scope::Folder => folders_to_search(shared, request, &mut sections),
        Scope::Clipboard => push(&mut sections, "Clipboard", clips(shared, text, limit)),
        Scope::Snippets => push(&mut sections, "Snippets", snippets(shared, text, limit)),
        Scope::Commands => push(&mut sections, "Commands", commands(text, limit)),
    }
    sections
}

/// Suggestions while the folder to search is being typed.
fn folders_to_search(shared: &Shared, request: &Request, sections: &mut Vec<Section>) {
    let text = request.input.trim();
    let of_path = |path: &String| {
        let name = path.rsplit('\\').next().unwrap_or_default();
        Row {
            title: if name.is_empty() { path.clone() } else { name.into() },
            detail: if name.is_empty() { String::new() } else { path.clone() },
            highlight: vec![],
            item: Item::Hit(Hit {
                name: name.into(),
                path: path.clone(),
                kind: Kind::Folder,
                score: 0,
                highlight: vec![],
                detail: String::new(),
            }),
        }
    };
    if text.is_empty() {
        push(sections, "Recent folders", request.recent_folders.iter().map(of_path).collect());
        push(sections, "Drives", browse::drives().iter().map(of_path).collect());
    } else if let Some(path) = browse::expand(text, |n| std::env::var(n).ok()) {
        let folders = browse::list(&path, 5000).into_iter().filter(|h| h.kind == Kind::Folder);
        push(sections, "Folders", folders.take(request.limit).map(hit_row).collect());
    } else {
        push(sections, "Folders", of_kind(shared, text, Kind::Folder, request.limit));
    }
}

fn push(sections: &mut Vec<Section>, title: &'static str, rows: Vec<Row>) {
    if !rows.is_empty() {
        sections.push(Section { title, rows });
    }
}

fn all(shared: &Shared, request: &Request, sections: &mut Vec<Section>) {
    let limit = request.limit;
    let route = router::route(&request.input);
    if let Some(answer) = router::answer(&route, &request.input, &shared.converters.read()) {
        let row = Row {
            title: answer.value.clone(),
            detail: answer.detail,
            highlight: vec![],
            item: Item::Answer(answer.value),
        };
        push(sections, "Calculator", vec![row]);
    }
    match route {
        Route::Home => home(shared, sections),
        Route::Actions(query) => push(sections, "Commands", commands(&query, limit)),
        Route::Clipboard(query) => push(sections, "Clipboard", clips(shared, &query, limit)),
        Route::Snippets(query) => push(sections, "Snippets", snippets(shared, &query, limit)),
        Route::NewSnippet { name, body } => {
            let row = Row {
                title: format!("Save snippet “{name}”"),
                detail: one_line(&body),
                highlight: vec![],
                item: Item::SaveSnippet { name, body },
            };
            push(sections, "Snippets", vec![row]);
        }
        Route::Calculate(_) => {}
        // The launcher adds the tool itself. The same words may also name a file.
        Route::Tool { name, query } if !query.contains(['\\', '/', ':']) => {
            let text = request.input.trim();
            ordinary(shared, text, &Filter::default(), limit.min(12), Some(name), sections);
        }
        // Arguments with a path or a switch: no file is called that.
        Route::Tool { .. } => {
            let command = typed_command(shared, request.input.trim());
            push(sections, "Run", command.into_iter().map(|(row, _)| row).collect());
        }
        Route::Path(path) => {
            let mut rows: Vec<Row> = browse::list(&path, limit.max(100)).into_iter().map(hit_row).collect();
            // They are all in the folder that was typed.
            rows.iter_mut().skip(1).for_each(|row| row.detail.clear());
            if let Some((file, arguments)) = browse::command(&request.input, |n| std::env::var(n).ok()) {
                push(sections, "Run", vec![run_row(file, arguments)]);
            }
            push(sections, "Browse", rows);
        }
        Route::Search { text, filter } => ordinary(shared, &text, &filter, limit, None, sections),
    }
}

/// Apps, files and everything else with that name. `tool` is the tool that is
/// already on screen.
fn ordinary(
    shared: &Shared,
    text: &str,
    filter: &Filter,
    limit: usize,
    tool: Option<&str>,
    sections: &mut Vec<Section>,
) {
    let hits = find(shared, text, filter, limit);
    if !filter.is_empty() {
        return push(sections, "Results", hits.into_iter().map(hit_row).collect());
    }
    let mut last = None;
    if let Some((row, is_certain)) = typed_command(shared, text) {
        if is_certain {
            push(sections, "Run", vec![row]);
        } else {
            last = Some(row);
        }
    }
    let mut groups =
        ["Apps", "Commands", "Folders", "Files", "Open windows"].map(|title| (title, 0, Vec::new()));
    for (window, score) in windows(text) {
        groups[4].1 = groups[4].1.max(score);
        groups[4].2.push(window_row(window));
    }
    let actions = actions::search(text).into_iter().filter(|(info, _)| !info.action.opens_tool());
    for (info, score) in actions.take(2) {
        groups[1].1 = groups[1].1.max(score);
        groups[1].2.push(action_row(info));
    }
    for (spec, score) in toolbox::suggest(text).into_iter().filter(|(s, _)| Some(s.name) != tool).take(3) {
        groups[1].1 = groups[1].1.max(score);
        groups[1].2.push(hint_row(format!("{} ", spec.name), spec.usage, spec.about));
    }
    for hit in hits {
        let (group, most) = match hit.kind {
            Kind::App => (0, 6),
            Kind::Folder => (2, 6),
            _ => (3, limit),
        };
        let (_, best, rows) = &mut groups[group];
        if rows.len() < most {
            *best = (*best).max(hit.score);
            rows.push(hit_row(hit));
        }
    }
    // The group holding the best match comes first.
    groups.sort_by_key(|(_, best, _)| std::cmp::Reverse(*best));
    for (title, _, rows) in groups {
        push(sections, title, rows);
    }
    push(sections, "Run", last.into_iter().collect());
}

/// A program with arguments, or a `shell:` or `ms-settings:` address. The flag
/// says whether it can hardly mean anything else.
fn typed_command(shared: &Shared, text: &str) -> Option<(Row, bool)> {
    let is_address = |prefix: &str| {
        text.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix)) && text.len() > prefix.len()
    };
    if ["shell:", "ms-settings:"].into_iter().any(is_address) && !text.contains('"') {
        let known = shared.indexer.index().read().app(text).is_some();
        return (!known).then(|| (run_row(text.into(), String::new()), true));
    }
    let (file, arguments) = {
        let index = shared.indexer.index().read();
        let (app, arguments) = index.command(text)?;
        (app.program.clone()?, arguments)
    };
    if arguments.is_empty() {
        return None;
    }
    let first = text.split(' ').next().unwrap_or_default();
    let is_certain = arguments.starts_with(['/', '-', '"', '\\', '%'])
        || arguments.contains(":\\")
        || [".exe", ".msc", ".cpl"]
            .iter()
            .any(|e| first.to_ascii_lowercase().trim_end_matches('"').ends_with(e));
    Some((run_row(file, arguments), is_certain))
}

fn run_row(file: String, arguments: String) -> Row {
    let name = file.rsplit('\\').next().unwrap_or(&file);
    Row {
        title: format!("{name} {arguments}").trim_end().to_owned(),
        detail: if name == file { String::new() } else { file.clone() },
        highlight: vec![],
        item: Item::Run { file, arguments },
    }
}

fn hint_row(input: impl Into<String>, title: &str, detail: &str) -> Row {
    Row {
        title: title.into(),
        detail: detail.into(),
        highlight: vec![],
        item: Item::Hint { input: input.into() },
    }
}

/// The result of a tool as a section of the list.
pub fn tool_section(spec: &toolbox::Spec, output: &toolbox::Output) -> Section {
    let rows = output.rows.iter().map(|row| Row {
        title: one_line(&row.title),
        detail: one_line(&row.detail),
        highlight: vec![],
        item: Item::Tool { icon: spec.icon, row: Arc::new(row.clone()) },
    });
    Section { title: spec.about, rows: rows.collect() }
}

fn home(shared: &Shared, sections: &mut Vec<Section>) {
    let recent = shared.store.lock().recent(30).unwrap_or_default();
    let index = shared.indexer.index().read();
    let rows = recent.iter().filter_map(|target| index.describe(target)).take(5).map(hit_row).collect();
    drop(index);
    push(sections, "Recent", rows);
    push(
        sections,
        "Try",
        vec![
            hint_row("?", "All tools and shortcuts", "port, ip, net, svc, pw, qr, disk, …"),
            hint_row("cb:", "Clipboard history", "cb:"),
            hint_row(";", "Snippets", ";name    or  ;name=text to save one"),
            hint_row(">", "Commands", "> lock, > restart, …"),
            hint_row("~\\", "Browse folders", "~\\  D:\\  %APPDATA%\\"),
            hint_row("pdf:", "Search by type", "pdf:  code:  dir:  img:  ext:xlsx"),
        ],
    );
}

/// Open windows with a word of the title, or the program, starting like this.
fn windows(text: &str) -> Vec<(OpenWindow, u32)> {
    if text.trim().chars().count() < 2 {
        return Vec::new();
    }
    let ranker = Ranker::new(text);
    let mut found: Vec<_> = switcher::list()
        .into_iter()
        .filter_map(|window| {
            let score = ranker.keyword(&window.title).max(ranker.keyword(&window.program_name()))?;
            // Just below an equally good app, which people expect first.
            Some((window, score + 35))
        })
        .collect();
    found.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    found.truncate(3);
    found
}

fn window_row(window: OpenWindow) -> Row {
    Row {
        title: window.title.clone(),
        detail: window.program_name(),
        highlight: vec![],
        item: Item::Window(window),
    }
}

fn find(shared: &Shared, text: &str, filter: &Filter, limit: usize) -> Vec<Hit> {
    let boosts = shared.store.lock().boosts().unwrap_or_default();
    shared.indexer.index().read().search(text, filter, limit, &boosts)
}

fn of_kind(shared: &Shared, text: &str, kind: Kind, limit: usize) -> Vec<Row> {
    let filter = Filter { kinds: vec![kind], extensions: vec![] };
    find(shared, text, &filter, limit).into_iter().map(hit_row).collect()
}

fn hit_row(hit: Hit) -> Row {
    let detail = if hit.kind == Kind::App {
        hit.detail.clone()
    } else {
        let parent = hit.path.rfind('\\').map_or("", |at| &hit.path[..at]);
        shorten_home(parent)
    };
    Row { title: hit.name.clone(), detail, highlight: hit.highlight.clone(), item: Item::Hit(hit) }
}

/// A result of the folder search, which describes itself.
pub fn found_row(hit: Hit) -> Row {
    Row {
        title: hit.name.clone(),
        detail: hit.detail.clone(),
        highlight: hit.highlight.clone(),
        item: Item::Hit(hit),
    }
}

fn shorten_home(path: &str) -> String {
    match std::env::var("USERPROFILE").ok().and_then(|home| path.strip_prefix(&home).map(str::to_owned)) {
        Some(rest) if rest.is_empty() || rest.starts_with('\\') => format!("~{rest}"),
        _ if path.ends_with(':') => format!("{path}\\"),
        _ => path.to_owned(),
    }
}

fn commands(query: &str, limit: usize) -> Vec<Row> {
    actions::search(query).into_iter().take(limit).map(|(info, _)| action_row(info)).collect()
}

fn action_row(info: &actions::ActionInfo) -> Row {
    Row {
        title: info.title.into(),
        detail: info.detail.into(),
        highlight: vec![],
        item: Item::Action(info.action),
    }
}

fn clips(shared: &Shared, query: &str, limit: usize) -> Vec<Row> {
    let clips = shared.store.lock().clips(query, limit).unwrap_or_default();
    clips
        .into_iter()
        .map(|clip| {
            let lines = clip.text.lines().count();
            Row {
                title: one_line(&clip.text),
                detail: if lines > 1 { format!("{lines} lines") } else { String::new() },
                highlight: vec![],
                item: Item::Clip(clip),
            }
        })
        .collect()
}

fn snippets(shared: &Shared, query: &str, limit: usize) -> Vec<Row> {
    let snippets = shared.store.lock().snippets(query, limit).unwrap_or_default();
    snippets
        .into_iter()
        .map(|s| Row {
            title: s.name.clone(),
            detail: one_line(&s.body),
            highlight: vec![],
            item: Item::Snippet(s),
        })
        .collect()
}

/// A preview: whitespace collapsed, long text cut.
fn one_line(text: &str) -> String {
    let mut preview = String::new();
    for word in text.split_whitespace() {
        if !preview.is_empty() {
            preview.push(' ');
        }
        preview.push_str(word);
        if preview.len() > 200 {
            preview.truncate(preview.floor_char_boundary(200));
            break;
        }
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_are_short_single_lines() {
        assert_eq!(one_line("  a\r\n\tb  c "), "a b c");
        let long = one_line(&"ملف".repeat(500));
        assert!(long.len() <= 200 && long.starts_with("ملف"));
    }

    #[test]
    fn tab_cycles_both_ways() {
        assert_eq!(Scope::All.next(false), Scope::Apps);
        assert_eq!(Scope::All.next(true), Scope::Commands);
        assert_eq!(Scope::Commands.next(false), Scope::All);
    }

    #[test]
    fn end_to_end_sections() {
        let dir = std::env::temp_dir().join(format!("rustydash-search-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("files/reports")).unwrap();
        std::fs::write(dir.join("files/report.pdf"), "").unwrap();
        let config = core_engine::config::IndexConfig {
            roots: vec![dir.join("files")],
            use_usn_journal: false,
            ..Default::default()
        };
        let shared = Shared {
            indexer: Indexer::start(&config, dir.join("index.bin"), || {}),
            store: Mutex::new(Store::in_memory().unwrap()),
            converters: RwLock::default(),
            changed: Arc::default(),
            on_screen: Arc::default(),
            #[cfg(feature = "tool-phone")]
            phone: crate::phone_host::Permits::default(),
        };
        while shared.indexer.index().read().len() < 2 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let run = |input: &str, scope| {
            let recent_folders = vec![r"\\nas\files".into()];
            let request = Request { generation: 0, input: input.into(), scope, limit: 10, recent_folders };
            search(&shared, &request)
                .0
                .into_iter()
                .map(|s| (s.title, s.rows[0].title.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(run("2+3", Scope::All)[0], ("Calculator", "5".into()));
        assert_eq!(
            run("report", Scope::All),
            [("Files", "report.pdf".into()), ("Folders", "reports".into())]
        );
        assert_eq!(run("report", Scope::Folders), [("Folders", "reports".into())]);
        assert_eq!(run("report", Scope::Folder), [("Folders", "reports".into())]);
        let typed = format!(r"{}\files\", dir.display());
        assert_eq!(run(&typed, Scope::Folder), [("Folders", "files".into())]);
        assert_eq!(run("", Scope::Folder)[0], ("Recent folders", "files".into()));
        assert_eq!(run("", Scope::Folder)[1].0, "Drives");
        // The same keys with the Arabic layout active.
        let request = Request {
            generation: 0,
            input: "قثحخقف".into(),
            scope: Scope::Files,
            limit: 10,
            recent_folders: vec![],
        };
        let (sections, corrected) = search(&shared, &request);
        assert_eq!((&*sections[0].rows[0].title, corrected.as_deref()), ("report.pdf", Some("report")));
        let typed = format!(r"{}\files\rep", dir.display());
        assert_eq!(run(&typed, Scope::All), [("Browse", "reports".into())]);
        assert_eq!(run("pdf:report", Scope::All), [("Results", "report.pdf".into())]);
        assert_eq!(run(">lock", Scope::All), [("Commands", "Lock screen".into())]);
        shared.store.lock().add_clip("copied text", 10).unwrap();
        assert_eq!(run("cb:copied", Scope::All), [("Clipboard", "copied text".into())]);
        assert_eq!(run(";x=y", Scope::All), [("Snippets", "Save snippet “x”".into())]);
        assert_eq!(run("", Scope::All), [("Try", "All tools and shortcuts".into())]);
        // A tool name leaves room for files with that name.
        assert!(run("port", Scope::All).iter().any(|(_, title)| title == "report.pdf"));
        assert_eq!(run(r"disk D:\", Scope::All), []);
        assert_eq!(run("shell:sendto2", Scope::All)[0], ("Run", "shell:sendto2".into()));
        drop(shared);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
