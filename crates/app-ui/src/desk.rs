//! The page for work on files: its state, and what keys and events do to it.
//! The work itself is in `core_engine::desk`, the drawing in `desk_view`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use core_engine::desk::rename::{self, Step};
use core_engine::desk::{CANCELLED, Control, Finished, Form, Job, Watch};
use eframe::egui::{self, Key, Modifiers};

use crate::app::Launcher;
use crate::edit::Edit;
use crate::i18n;
use crate::text::is_rtl_char;
use crate::win::host::Event;
use crate::win::{self, clipboard, shell};

/// What fills the window. Settings and questions come before all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Search,
    Desk,
    #[cfg(feature = "tool-download")]
    Downloads,
    #[cfg(feature = "tool-net-live")]
    Speed,
    #[cfg(feature = "tool-phone")]
    Phone,
    Database,
}

/// What chosen files are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Desk,
    /// An option of the desk page.
    Field(&'static str),
    #[cfg(feature = "tool-phone")]
    Phone,
    Database,
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub all: AtomicUsize,
    pub cancelled: AtomicBool,
}

pub enum State {
    Ready,
    Running(Arc<Progress>),
    Done(Finished),
    Failed(String),
}

/// The picture that will be put on a page.
#[cfg(feature = "tool-pdf")]
pub enum Seal {
    Loading,
    Ready(egui::TextureHandle),
    Failed(String),
}

pub struct Desk {
    pub form: Form,
    /// The text of every option; empty for those without text.
    pub edits: Vec<Edit>,
    /// The option that keys go to.
    pub selected: usize,
    pub state: State,
    /// Old and new names.
    pub plan: Vec<Step>,
    #[cfg(feature = "tool-pdf")]
    pub pages: Option<crate::pages::Pages>,
    /// What the seal was made of, and the seal.
    #[cfg(feature = "tool-pdf")]
    pub seal: Option<((PathBuf, bool), Seal)>,
    /// The page that is shown large, or that keys act on.
    pub current: u32,
    /// The row or page that is being dragged.
    pub dragged: Option<usize>,
    pub scroll: f32,
    id: u64,
}

impl Desk {
    fn new(job: Job) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut desk = Self {
            form: Form::new(job),
            edits: Vec::new(),
            selected: 0,
            state: State::Ready,
            plan: Vec::new(),
            #[cfg(feature = "tool-pdf")]
            pages: None,
            #[cfg(feature = "tool-pdf")]
            seal: None,
            current: 0,
            dragged: None,
            scroll: 0.0,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        };
        for field in &desk.form.fields {
            let mut edit = Edit::default();
            if let Control::Text(text, _) | Control::Secret(text) = &field.control {
                edit.set(text);
            }
            desk.edits.push(edit);
        }
        desk
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running(_))
    }

    /// After anything about the files or options has changed.
    pub fn changed(&mut self) {
        if !self.is_running() {
            self.state = State::Ready;
        }
        if self.form.job == Job::Rename {
            self.plan = rename::plan(&self.form);
        }
    }

    pub fn set_edit(&mut self, key: &'static str, text: &str) {
        if let Some(at) = self.form.fields.iter().position(|f| f.key == key) {
            self.edits[at].set(text);
            self.form.set_text(key, text);
        }
    }

    /// Set an option to its next, previous or a certain choice.
    pub fn choose(&mut self, at: usize, to: impl FnOnce(usize, usize) -> usize) {
        let field = &mut self.form.fields[at];
        let key = field.key;
        match &mut field.control {
            Control::Choice(names, current) => {
                *current = to(*current, names.len()) % names.len();
                if key == "preset" {
                    let pattern = rename::PATTERNS[*current];
                    self.set_edit("pattern", pattern);
                }
            }
            Control::Switch(on) => *on = !*on,
            _ => return,
        }
        self.changed();
    }

    fn has_text(&self) -> bool {
        let field = self.form.fields.get(self.selected);
        field.is_some_and(|f| {
            self.form.is_shown(f) && matches!(f.control, Control::Text(..) | Control::Secret(_))
        })
    }

    fn edited(&mut self) {
        let key = self.form.fields[self.selected].key;
        self.form.set_text(key, self.edits[self.selected].text());
        self.changed();
    }

    fn step(&mut self, forward: bool) {
        let count = self.form.fields.len();
        for _ in 0..count {
            self.selected = (self.selected + if forward { 1 } else { count - 1 }) % count;
            if self.form.is_shown(&self.form.fields[self.selected]) {
                break;
            }
        }
    }
}

/// Moving, selecting and deleting in one line of text. Tells whether the key
/// meant something, and whether the text is another one now.
pub fn edit_key(edit: &mut Edit, key: Key, modifiers: Modifiers) -> (bool, bool) {
    let (ctrl, shift) = (modifiers.ctrl, modifiers.shift);
    // The arrow keys move visually, so they flip in right-to-left text.
    let rtl = edit.text().chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl_char);
    let before = edit.text().len();
    match key {
        Key::ArrowLeft => edit.step(rtl, ctrl, shift),
        Key::ArrowRight => edit.step(!rtl, ctrl, shift),
        Key::Home => edit.move_to(0, shift),
        Key::End => edit.move_to(usize::MAX, shift),
        Key::Backspace => edit.delete(false, ctrl),
        Key::Delete => edit.delete(true, ctrl),
        Key::A if ctrl => edit.select_all(),
        _ => return (false, false),
    }
    (true, edit.text().len() != before)
}

impl Launcher {
    pub(crate) fn page(&self) -> Page {
        #[cfg(feature = "tool-net-live")]
        if self.speed_page.is_some() {
            return Page::Speed;
        }
        #[cfg(feature = "tool-download")]
        if self.downloads_page.is_some() && self.settings.is_none() {
            return Page::Downloads;
        }
        #[cfg(feature = "tool-phone")]
        if self.phone.is_some() && self.settings.is_none() {
            return Page::Phone;
        }
        if self.database.is_some() && self.settings.is_none() {
            return Page::Database;
        }
        if self.desk.is_some() && self.settings.is_none() { Page::Desk } else { Page::Search }
    }

    pub(crate) fn open_desk(&mut self, job: Job, files: Vec<PathBuf>) {
        self.menu = None;
        if self.desk.as_ref().is_some_and(Desk::is_running) {
            return self.set_notice("The last job is still running");
        }
        let mut desk = Desk::new(job);
        let text = |f: &core_engine::desk::Field| matches!(f.control, Control::Text(..) | Control::Secret(_));
        desk.selected = desk.form.fields.iter().position(|f| desk.form.is_shown(f) && text(f)).unwrap_or(0);
        self.desk = Some(desk);
        if !files.is_empty() {
            self.add_files(files);
        }
    }

    pub(crate) fn close_desk(&mut self) {
        if let Some(Desk { state: State::Running(progress), .. }) = &self.desk {
            progress.cancelled.store(true, Ordering::Relaxed);
        }
        self.desk = None;
    }

    /// Files that were dropped, pasted or chosen.
    pub(crate) fn add_files(&mut self, mut files: Vec<PathBuf>) {
        #[cfg(feature = "tool-net-live")]
        if self.page() == Page::Speed {
            return;
        }
        #[cfg(feature = "tool-download")]
        if self.page() == Page::Downloads {
            return;
        }
        #[cfg(feature = "tool-phone")]
        if self.page() == Page::Phone {
            return self.offer_files(files);
        }
        if self.page() == Page::Database {
            self.dropped_database = files.pop();
            return;
        }
        let Some(desk) = self.desk.as_mut().filter(|d| !d.is_running()) else { return };
        // A picture on the page for signing is the signature.
        #[cfg(feature = "tool-pdf")]
        if desk.form.field("picture").is_some()
            && let Some(at) =
                files.iter().position(|f| Job::Pdf(core_engine::desk::pdf::Op::FromImages).takes(f))
        {
            desk.form.set("picture", Control::File(Some(files.remove(at))));
            desk.changed();
            if files.is_empty() {
                return;
            }
        }
        // After a job, the next files are for a new one.
        if matches!(desk.state, State::Done(_)) && desk.form.job != Job::Rename {
            desk.form.files.clear();
        }
        let refused = desk.form.add(files);
        desk.scroll = 0.0;
        desk.changed();
        if refused > 0 {
            self.set_notice(format!("{refused} files cannot be used here"));
        }
    }

    pub(crate) fn choose_files(&mut self, ctx: &egui::Context, purpose: Purpose) {
        if self.dialog_open {
            return;
        }
        let pictures = ("Pictures", "*.jpg;*.jpeg;*.png;*.bmp");
        let databases = ("SQLite", "*.db;*.db3;*.sqlite;*.sqlite3;*.sqlitedb;*.s3db;*.sl3;*.gpkg;*.*");
        let (many, kinds) = match (purpose, &self.desk) {
            (Purpose::Field(_), _) => (false, Some(pictures)),
            #[cfg(feature = "tool-phone")]
            (Purpose::Phone, _) => (true, None),
            (Purpose::Database, _) => (false, Some(databases)),
            (Purpose::Desk, Some(desk)) if desk.form.job != Job::Rename => {
                let takes_pictures = desk.form.job.takes("x.jpg".as_ref());
                (!desk.form.job.is_single(), Some(if takes_pictures { pictures } else { ("PDF", "*.pdf") }))
            }
            _ => (true, None),
        };
        self.dialog_open = true;
        let (reports, wake, window) = (self.reports.clone(), ctx.clone(), self.window);
        self.in_background(move || {
            let _ = reports.send(Event::FilesPicked(purpose, shell::pick_files(window, many, kinds)));
            wake.request_repaint();
            Ok(())
        });
    }

    pub(crate) fn files_picked(&mut self, purpose: Purpose, mut files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        match purpose {
            Purpose::Desk => self.add_files(files),
            Purpose::Field(key) => {
                if let Some(desk) = self.desk.as_mut().filter(|d| !d.is_running()) {
                    desk.form.set(key, Control::File(files.pop()));
                    desk.changed();
                }
            }
            #[cfg(feature = "tool-phone")]
            Purpose::Phone => self.offer_files(files),
            Purpose::Database => self.dropped_database = files.pop(),
        }
    }

    pub(crate) fn start_desk(&mut self, ctx: &egui::Context) {
        let Some(desk) = self.desk.as_mut().filter(|d| !d.is_running()) else { return };
        if desk.form.files.is_empty() {
            return self.choose_files(ctx, Purpose::Desk);
        }
        let progress = Arc::new(Progress::default());
        desk.state = State::Running(progress.clone());
        let (form, id) = (desk.form.clone(), desk.id);
        let (reports, wake) = (self.reports.clone(), ctx.clone());
        std::thread::spawn(move || {
            let data = win::data_dir();
            let report = |done, all| {
                progress.done.store(done, Ordering::Relaxed);
                progress.all.store(all, Ordering::Relaxed);
                wake.request_repaint();
            };
            let cancelled = || progress.cancelled.load(Ordering::Relaxed);
            let result = form.run(&Watch { report: &report, cancelled: &cancelled, data: &data });
            let _ = reports.send(Event::WorkDone(id, result));
            wake.request_repaint();
        });
    }

    pub(crate) fn work_done(&mut self, id: u64, result: Result<Finished, String>) {
        let message = match &result {
            Ok(done) => done.message.clone(),
            Err(problem) => problem.clone(),
        };
        let Some(desk) = self.desk.as_mut().filter(|d| d.id == id) else {
            // The page was left; whatever was made still deserves a word.
            if result.is_ok() {
                self.tell(message);
            }
            return;
        };
        desk.scroll = 0.0;
        desk.state = match result {
            Ok(done) => {
                if desk.form.job == Job::Rename {
                    desk.form.files.clone_from(&done.outputs);
                }
                State::Done(done)
            }
            Err(problem) if problem == CANCELLED => State::Ready,
            Err(problem) => State::Failed(problem),
        };
        if !self.visible {
            self.host.inform(&i18n::tr(&message));
        }
    }

    pub(crate) fn undo_rename(&mut self, ctx: &egui::Context) {
        let (reports, wake) = (self.reports.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = reports.send(Event::Undone(rename::undo(&win::data_dir())));
            wake.request_repaint();
        });
        // The list shows names that are no longer right.
        if self.desk.as_ref().is_some_and(|d| d.form.job == Job::Rename) {
            self.desk = Some(Desk::new(Job::Rename));
        }
    }

    pub(crate) fn open_output(&mut self, path: PathBuf, reveal: bool) {
        let path = path.to_string_lossy().into_owned();
        self.in_background(move || if reveal { shell::reveal(&path) } else { shell::open_file(&path).run() });
    }

    /// Keep the picture of the signature up to date.
    #[cfg(feature = "tool-pdf")]
    pub(crate) fn prepare_seal(&self, desk: &mut Desk, ctx: &egui::Context) {
        let wanted = desk.form.file("picture").map(|p| (p.to_owned(), desk.form.is_on("clear")));
        if wanted.as_ref() == desk.seal.as_ref().map(|(what, _)| what) {
            return;
        }
        desk.seal = wanted.clone().map(|what| (what, Seal::Loading));
        let Some((path, clear)) = wanted else { return };
        let (id, reports, wake) = (desk.id, self.reports.clone(), ctx.clone());
        std::thread::spawn(move || {
            let made = core_engine::desk::pdf::placed_picture(&path, clear);
            let made = made.map(|p| win::icons::picture(p.dimensions(), p.as_raw()));
            let _ = reports.send(Event::SealReady(id, made));
            wake.request_repaint();
        });
    }

    #[cfg(feature = "tool-pdf")]
    pub(crate) fn seal_ready(
        &mut self,
        ctx: &egui::Context,
        id: u64,
        picture: Result<egui::ColorImage, String>,
    ) {
        if let Some((_, seal)) = self.desk.as_mut().filter(|d| d.id == id).and_then(|d| d.seal.as_mut()) {
            *seal = match picture {
                Ok(image) => Seal::Ready(ctx.load_texture("seal", image, egui::TextureOptions::LINEAR)),
                Err(problem) => Seal::Failed(problem),
            };
        }
    }

    pub(crate) fn page_text(&mut self, text: &str) {
        #[cfg(feature = "tool-net-live")]
        if self.page() == Page::Speed {
            return;
        }
        #[cfg(feature = "tool-download")]
        if self.page() == Page::Downloads {
            return;
        }
        #[cfg(feature = "tool-phone")]
        if self.page() == Page::Phone {
            return self.phone_text(text);
        }
        if self.page() == Page::Database {
            return self.database_text(text);
        }
        let Some(desk) = self.desk.as_mut().filter(|d| !d.is_running()) else { return };
        if desk.has_text() {
            desk.edits[desk.selected].insert(text);
            desk.edited();
        }
    }

    pub(crate) fn page_key(&mut self, ctx: &egui::Context, key: Key, repeat: bool, modifiers: Modifiers) {
        #[cfg(feature = "tool-net-live")]
        if self.page() == Page::Speed {
            return self.speed_key(key, repeat, modifiers);
        }
        #[cfg(feature = "tool-download")]
        if self.page() == Page::Downloads {
            return self.downloads_key(ctx, key, repeat, modifiers);
        }
        #[cfg(feature = "tool-phone")]
        if self.page() == Page::Phone {
            return self.phone_key(ctx, key, repeat, modifiers);
        }
        if self.page() == Page::Database {
            return self.database_key(ctx, key, repeat, modifiers);
        }
        let (ctrl, shift) = (modifiers.ctrl, modifiers.shift);
        let Some(desk) = &mut self.desk else { return };
        match key {
            Key::Escape if !repeat => {
                match &desk.state {
                    State::Running(progress) => progress.cancelled.store(true, Ordering::Relaxed),
                    State::Done(_) | State::Failed(_) => desk.changed(),
                    State::Ready => self.close_desk(),
                }
                return;
            }
            Key::Enter if !repeat => {
                if let State::Done(done) = &desk.state {
                    if let Some(first) = done.outputs.first().cloned() {
                        let many = done.outputs.len() > 1;
                        self.open_output(first, many);
                    }
                } else {
                    self.start_desk(ctx);
                }
                return;
            }
            _ => {}
        }
        if desk.is_running() {
            return;
        }
        match key {
            Key::O if ctrl && !repeat => return self.choose_files(ctx, Purpose::Desk),
            Key::V if ctrl => {
                let files = clipboard::files(self.host.window());
                if files.is_empty() {
                    if let Some(text) = clipboard::text(self.host.window()) {
                        self.page_text(&text[..text.floor_char_boundary(1000)]);
                    }
                } else {
                    self.add_files(files);
                }
                return;
            }
            Key::PageUp => desk.current = desk.current.saturating_sub(1),
            Key::PageDown => desk.current += 1,
            _ => {}
        }
        #[cfg(feature = "tool-pdf")]
        if desk.form.job == Job::Pdf(core_engine::desk::pdf::Op::Organize) {
            return desk.arrange_key(key, shift);
        }
        if desk.form.fields.is_empty() {
            return;
        }
        match key {
            Key::ArrowDown | Key::Tab if !shift => return desk.step(true),
            Key::ArrowUp | Key::Tab => return desk.step(false),
            _ => {}
        }
        if desk.has_text() {
            let edit = &mut desk.edits[desk.selected];
            let is_secret = matches!(desk.form.fields[desk.selected].control, Control::Secret(_));
            if ctrl && matches!(key, Key::C | Key::X) && !is_secret {
                let text = edit.selected().to_owned();
                if key == Key::X && !text.is_empty() {
                    edit.insert("");
                    desk.edited();
                }
                if !text.is_empty() {
                    self.copy(&text, "Copied");
                }
            } else if edit_key(edit, key, modifiers).1 {
                desk.edited();
            }
            return;
        }
        // "More" is where the next choice is drawn.
        let (more, less) = if i18n::is_arabic() {
            (Key::ArrowLeft, Key::ArrowRight)
        } else {
            (Key::ArrowRight, Key::ArrowLeft)
        };
        let field = &desk.form.fields[desk.selected];
        if key == Key::Space && !repeat && matches!(field.control, Control::File(_)) {
            let purpose = Purpose::Field(field.key);
            return self.choose_files(ctx, purpose);
        }
        if key == more || key == Key::Space {
            desk.choose(desk.selected, |at, _| at + 1);
        } else if key == less {
            desk.choose(desk.selected, |at, count| at + count - 1);
        }
    }

    pub(crate) fn page_keys(&self) -> Vec<(&'static str, &'static str)> {
        #[cfg(feature = "tool-net-live")]
        if self.page() == Page::Speed {
            return vec![("Ctrl T", "Pin"), ("Esc", "Back")];
        }
        #[cfg(feature = "tool-download")]
        if self.page() == Page::Downloads {
            return self.downloads_keys();
        }
        #[cfg(feature = "tool-phone")]
        if self.page() == Page::Phone {
            return vec![("Ctrl O", "Add files"), ("Esc", "Back")];
        }
        if self.page() == Page::Database {
            return self.database_keys();
        }
        let Some(desk) = &self.desk else { return Vec::new() };
        match &desk.state {
            State::Running(_) => vec![("Esc", "Cancel")],
            State::Done(_) => vec![("Enter", "Open"), ("Esc", "Back")],
            _ if desk.form.files.is_empty() => vec![("Ctrl O", "Add files"), ("Esc", "Back")],
            _ => vec![("Enter", desk.form.job.verb()), ("Ctrl O", "Add files"), ("Esc", "Back")],
        }
    }

    /// For the footer.
    pub(crate) fn page_status(&self) -> Option<String> {
        #[cfg(feature = "tool-net-live")]
        if self.page() == Page::Speed {
            return Some("What moves now, not the most the line can carry".into());
        }
        #[cfg(feature = "tool-download")]
        if self.page() == Page::Downloads {
            return Some("Downloads go on while the window is closed".into());
        }
        #[cfg(feature = "tool-phone")]
        if self.page() == Page::Phone {
            return Some("Works on the same Wi-Fi; the connection is encrypted".into());
        }
        if self.page() == Page::Database {
            return self.database_status();
        }
        let desk = self.desk.as_ref().filter(|_| self.page() == Page::Desk)?;
        if desk.form.fields.get(desk.selected).is_some_and(|f| f.key == "pattern") {
            return Some("The pattern can contain {name} {n} {date} {folder}".into());
        }
        Some(match desk.form.files.len() {
            0 => "Files can also be dragged here or pasted with Ctrl+V".into(),
            1 => "1 file".into(),
            count => format!("{count} files"),
        })
    }
}

#[cfg(feature = "tool-pdf")]
impl Desk {
    /// Keys for the arranged pages: move, turn, remove.
    fn arrange_key(&mut self, key: Key, shift: bool) {
        let sheets = &mut self.form.sheets;
        if sheets.is_empty() {
            return;
        }
        let last = sheets.len() - 1;
        let at = (self.current as usize).min(last);
        let (more, less) = if i18n::is_arabic() {
            (Key::ArrowLeft, Key::ArrowRight)
        } else {
            (Key::ArrowRight, Key::ArrowLeft)
        };
        let to = match key {
            _ if key == more => (at + 1).min(last),
            _ if key == less => at.saturating_sub(1),
            Key::Home => 0,
            Key::End => last,
            Key::R => {
                sheets[at].turn = (sheets[at].turn + if shift { 3 } else { 1 }) % 4;
                at
            }
            Key::Delete => {
                sheets.remove(at);
                at.min(last.saturating_sub(1))
            }
            _ => at,
        };
        if shift && key != Key::Delete && key != Key::R && to != at {
            let sheet = sheets.remove(at);
            sheets.insert(to, sheet);
        }
        self.current = to as u32;
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_write_the_pattern() {
        let mut desk = Desk::new(Job::Rename);
        desk.choose(0, |at, _| at + 1);
        assert_eq!(desk.form.text("pattern"), rename::PATTERNS[1]);
        assert_eq!(desk.edits[1].text(), rename::PATTERNS[1]);
        desk.choose(0, |at, count| at + count - 2);
        assert_eq!(desk.form.choice("preset"), rename::PATTERNS.len() - 1);
    }

    #[test]
    fn typing_goes_to_the_selected_option() {
        let mut desk = Desk::new(Job::Rename);
        assert!(!desk.has_text());
        desk.step(true);
        assert!(desk.has_text());
        desk.edits[desk.selected].insert("x");
        desk.edited();
        assert!(desk.form.text("pattern").ends_with('x'));
    }

    #[cfg(feature = "tool-pdf")]
    #[test]
    fn pages_are_arranged_by_keys() {
        use core_engine::desk::{Sheet, pdf::Op};
        let mut desk = Desk::new(Job::Pdf(Op::Organize));
        desk.form.sheets = (0..3).map(|page| Sheet { page, turn: 0 }).collect();
        i18n::set_language(core_engine::config::Language::En);
        desk.arrange_key(Key::ArrowRight, true);
        desk.arrange_key(Key::R, false);
        desk.arrange_key(Key::End, false);
        desk.arrange_key(Key::Delete, false);
        let left: Vec<_> = desk.form.sheets.iter().map(|s| (s.page, s.turn)).collect();
        assert_eq!((left, desk.current), (vec![(1, 0), (0, 1)], 1));
    }

    /// Options that are only there for some choices are skipped.
    #[cfg(feature = "tool-pdf")]
    #[test]
    fn hidden_options_are_skipped() {
        let mut desk = Desk::new(Job::Pdf(core_engine::desk::pdf::Op::Split));
        desk.step(true);
        assert_eq!(desk.selected, 0);
        desk.choose(0, |_, _| 2);
        desk.step(true);
        assert_eq!(desk.form.fields[desk.selected].key, "ranges");
    }
}
