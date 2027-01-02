//! The page for SQLite databases: what it knows, and what keys do to it. The
//! database itself lives on a thread of its own, the drawing in `database_view`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use core_engine::before::Before;
use core_engine::desk::name_of;
use core_engine::sqlite::{
    self, Cell, Database, Format, Key, Outcome, Query, Row, Stop, Table, Typed, Value,
};
use core_engine::toolbox::Question;
use crossbeam_channel::{Sender, unbounded};
use eframe::egui::{self, Key as Press, Modifiers};

use crate::app::Launcher;
use crate::desk::{Purpose, edit_key};
use crate::edit::Edit;
use crate::i18n;
use crate::lines::Lines;
use crate::view::grouped;
use crate::win::host::Event;
use crate::win::{clipboard, shell};

/// Rows that are read at once.
pub const AT_ONCE: usize = 500;

pub enum Ask {
    Tables,
    Page(u64, Query),
    Value {
        table: String,
        key: Key,
        column: usize,
    },
    Set {
        table: String,
        key: Key,
        column: usize,
        typed: Typed,
    },
    Insert {
        table: String,
        values: Vec<(usize, Typed)>,
    },
    Delete {
        table: String,
        key: Key,
    },
    Run(String),
    /// Without a question, the whole database.
    Export {
        query: Option<Query>,
        format: Format,
        to: PathBuf,
    },
    Save {
        table: String,
        key: Key,
        column: usize,
        to: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    tables: Vec<Table>,
    is_writable: bool,
    stop: Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    Opened(Result<Opened, String>),
    Tables(Vec<Table>),
    Page(u64, Result<sqlite::Page, String>),
    Value(Result<Value, String>),
    Changed(Result<Before, String>),
    Ran(Result<Outcome, String>),
    Saved(Result<PathBuf, String>),
}

/// Where the file goes that the user names in a dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Goal {
    Table(Format),
    All,
    Value,
}

/// A list with columns: how wide, how far scrolled, and the chosen cell.
#[derive(Default)]
pub struct Grid {
    pub widths: Vec<f32>,
    pub scroll: egui::Vec2,
    pub row: usize,
    pub column: usize,
    /// Scroll to the chosen cell.
    pub follows: bool,
}

impl Grid {
    /// Wide enough for what is there, within reason.
    pub fn fit(&mut self, titles: &[String], rows: &[Row]) {
        let letters = |cell: &Cell| match cell {
            Cell::Null => 4,
            Cell::Number(t) | Cell::Text(t, _) => t.chars().take(60).count(),
            Cell::Blob(_) => 10,
        };
        self.widths = (0..titles.len())
            .map(|at| {
                let longest = rows.iter().take(60).map(|r| letters(&r.cells[at])).max().unwrap_or(0);
                let title = titles[at].chars().count() + 3;
                (longest.max(title) as f32 * 7.6 + 22.0).clamp(64.0, 300.0)
            })
            .collect();
    }

    fn step(&mut self, key: Press, rows: usize) {
        let columns = self.widths.len();
        // In Arabic, the first column is on the right.
        let (more, less) = if i18n::is_arabic() {
            (Press::ArrowLeft, Press::ArrowRight)
        } else {
            (Press::ArrowRight, Press::ArrowLeft)
        };
        match key {
            Press::ArrowDown => self.row += 1,
            Press::ArrowUp => self.row = self.row.saturating_sub(1),
            key if key == more => self.column += 1,
            key if key == less => self.column = self.column.saturating_sub(1),
            _ => return,
        }
        self.row = self.row.min(rows.saturating_sub(1));
        self.column = self.column.min(columns.saturating_sub(1));
        self.follows = true;
    }
}

/// What is in front of, or instead of, the rows.
pub enum Panel {
    Rows,
    Value {
        column: usize,
        key: Option<Key>,
        lines: Lines,
        is_fixed: bool,
        bytes: Option<usize>,
    },
    /// One line for each column.
    New {
        fields: Vec<(usize, Edit)>,
        at: usize,
        scroll: f32,
    },
    Sql {
        lines: Lines,
        outcome: Option<Result<Outcome, String>>,
        is_running: bool,
        grid: Grid,
    },
    Structure {
        scroll: f32,
    },
    Export,
}

pub enum Phase {
    /// No file yet.
    Empty,
    Opening,
    Open,
    Failed(String),
}

pub struct DatabasePage {
    id: u64,
    pub path: Option<PathBuf>,
    asks: Option<Sender<Ask>>,
    stop: Option<Stop>,
    is_over: Arc<AtomicBool>,
    pub phase: Phase,
    pub tables: Vec<Table>,
    pub is_writable: bool,
    pub table: usize,
    pub side_scroll: f32,
    pub search: Edit,
    pub order: Option<(usize, bool)>,
    pub from: u64,
    asked: u64,
    asked_at: Instant,
    answered: u64,
    pub page: Option<Result<sqlite::Page, String>>,
    /// The columns are another ones than before.
    is_new_table: bool,
    pub grid: Grid,
    pub panel: Panel,
    /// The statements, while something else is shown.
    kept: Option<Lines>,
}

impl Drop for DatabasePage {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
        if let Some(stop) = &self.stop {
            stop.stop();
        }
    }
}

/// Answers until the page is left. A question for rows is left out when a newer
/// one waits behind it.
fn serve(mut db: Database, asks: &crossbeam_channel::Receiver<Ask>, over: &AtomicBool, tell: &dyn Fn(Told)) {
    let mut waiting = VecDeque::new();
    loop {
        if waiting.is_empty() {
            let Ok(ask) = asks.recv() else { return };
            waiting.push_back(ask);
        }
        waiting.extend(asks.try_iter());
        let Some(ask) = waiting.pop_front() else { continue };
        if over.load(Ordering::Relaxed) {
            return;
        }
        match ask {
            Ask::Page(..) if waiting.iter().any(|a| matches!(a, Ask::Page(..))) => {}
            Ask::Page(number, query) => tell(Told::Page(number, db.page(&query))),
            Ask::Tables => {
                if let Ok(tables) = db.tables() {
                    tell(Told::Tables(tables));
                }
            }
            Ask::Value { table, key, column } => tell(Told::Value(db.value(&table, &key, column))),
            Ask::Set { table, key, column, typed } => {
                tell(Told::Changed(db.set(&table, &key, column, &typed)));
            }
            Ask::Insert { table, values } => tell(Told::Changed(db.insert(&table, &values))),
            Ask::Delete { table, key } => tell(Told::Changed(db.delete(&table, &[key]))),
            Ask::Run(sql) => tell(Told::Ran(db.run(&sql, true))),
            Ask::Export { query, format, to } => {
                let write = || {
                    // The dialog has asked already whether to replace a file.
                    let file = std::fs::File::create(&to).map_err(|e| format!("Not saved: {e}"))?;
                    let mut out = std::io::BufWriter::new(file);
                    match &query {
                        Some(query) => db.export(query, format, &mut out),
                        None => db.dump(&mut out),
                    }
                };
                tell(Told::Saved(write().map(|_| to.clone())));
            }
            Ask::Save { table, key, column, to } => {
                let saved = db.value(&table, &key, column).and_then(|value| {
                    let bytes = match value {
                        Value::Blob(bytes) => bytes,
                        other => sqlite::plain((&other).into()).into_bytes(),
                    };
                    std::fs::write(&to, bytes).map_err(|e| format!("Not saved: {e}"))
                });
                tell(Told::Saved(saved.map(|()| to)));
            }
        }
    }
}

impl DatabasePage {
    fn empty() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self {
            id: LAST.fetch_add(1, Ordering::Relaxed) + 1,
            path: None,
            asks: None,
            stop: None,
            is_over: Arc::default(),
            phase: Phase::Empty,
            tables: Vec::new(),
            is_writable: false,
            table: 0,
            side_scroll: 0.0,
            search: Edit::default(),
            order: None,
            from: 0,
            asked: 0,
            asked_at: Instant::now(),
            answered: 0,
            page: None,
            is_new_table: true,
            grid: Grid::default(),
            panel: Panel::Rows,
            kept: None,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    fn ask(&self, ask: Ask) {
        if let Some(asks) = &self.asks {
            let _ = asks.send(ask);
        }
    }

    pub fn current(&self) -> Option<&Table> {
        self.tables.get(self.table)
    }

    /// The same question with other rows, or for a file.
    fn query(&self) -> Option<Query> {
        Some(Query {
            table: self.current()?.name.clone(),
            search: self.search.text().trim().into(),
            within: None,
            order: self.order,
            from: self.from,
            most: AT_ONCE,
        })
    }

    /// Long enough to say so.
    fn is_slow(&self) -> bool {
        self.asked != self.answered && self.asked_at.elapsed() > Duration::from_millis(300)
    }

    /// Read the rows again.
    pub fn read(&mut self) {
        if let Some(query) = self.query() {
            (self.asked, self.asked_at) = (self.asked + 1, Instant::now());
            self.ask(Ask::Page(self.asked, query));
        }
    }

    /// The same, from the beginning.
    pub fn search_again(&mut self) {
        self.from = 0;
        (self.grid.row, self.grid.scroll.y) = (0, 0.0);
        self.read();
    }

    pub fn choose_table(&mut self, at: usize) {
        if at >= self.tables.len() {
            return;
        }
        self.keep_sql();
        (self.table, self.order, self.page, self.is_new_table) = (at, None, None, true);
        self.search.set("");
        self.grid = Grid::default();
        self.panel = Panel::Rows;
        self.search_again();
    }

    pub fn sort_by(&mut self, column: usize) {
        self.order = match self.order {
            Some((at, false)) if at == column => Some((column, true)),
            Some((at, true)) if at == column => None,
            _ => Some((column, false)),
        };
        self.search_again();
    }

    pub fn rows(&self) -> &[Row] {
        match &self.page {
            Some(Ok(page)) => &page.rows,
            _ => &[],
        }
    }

    /// Later or earlier rows, if there are any.
    pub fn turn(&mut self, forward: bool) {
        let count = self.rows().len() as u64;
        let total = self.page.as_ref().and_then(|p| p.as_ref().ok()).and_then(|p| p.total);
        if forward {
            if count < AT_ONCE as u64 || total.is_some_and(|t| self.from + count >= t) {
                return;
            }
            self.from += count;
        } else if self.from == 0 {
            return;
        } else {
            self.from = self.from.saturating_sub(AT_ONCE as u64);
        }
        (self.grid.row, self.grid.scroll.y) = (0, 0.0);
        self.read();
    }

    /// `1–500 of 12,345`
    pub fn place(&self) -> Option<String> {
        let Some(Ok(page)) = &self.page else { return None };
        let (from, to) = (self.from as usize + 1, self.from as usize + page.rows.len());
        Some(match page.total {
            _ if page.rows.is_empty() => "No rows".into(),
            Some(total) => format!("{}–{} of {} rows", grouped(from), grouped(to), grouped(total as usize)),
            None => format!("{}–{} of many rows", grouped(from), grouped(to)),
        })
    }

    pub fn can_change(&self) -> bool {
        self.is_writable && self.current().is_some_and(|t| t.has_keys)
    }

    fn keep_sql(&mut self) {
        if let Panel::Sql { lines, .. } = &self.panel {
            self.kept = Some(lines.clone());
        }
    }

    pub fn show_rows(&mut self) {
        self.keep_sql();
        self.panel = Panel::Rows;
    }

    pub fn show_sql(&mut self) {
        let kept = self.kept.take();
        let first = || {
            let table = self.current().map_or("…", |t| &t.name);
            let mut lines =
                Lines::new(&format!("SELECT * FROM \"{}\" LIMIT 100", table.replace('"', "\"\"")));
            // Another statement can be typed over it at once.
            lines.select_all();
            lines
        };
        let lines = kept.unwrap_or_else(first);
        self.panel = Panel::Sql { lines, outcome: None, is_running: false, grid: Grid::default() };
    }

    pub fn run(&mut self) {
        if let Panel::Sql { lines, is_running, .. } = &mut self.panel
            && !*is_running
        {
            *is_running = true;
            let sql = lines.text();
            self.ask(Ask::Run(sql));
        }
    }

    pub fn show_new(&mut self) {
        let Some(table) = self.current().filter(|_| self.can_change()) else { return };
        let open = table.columns.iter().enumerate().filter(|(_, c)| !c.is_computed);
        let fields = open.map(|(at, _)| (at, Edit::default())).collect();
        self.panel = Panel::New { fields, at: 0, scroll: 0.0 };
    }

    /// Show the chosen value as a whole.
    pub fn open_value(&mut self) {
        let column = self.grid.column;
        let Some(row) = self.rows().get(self.grid.row) else { return };
        let Some(table) = self.current() else { return };
        if let Some(key) = row.key.clone() {
            let table = table.name.clone();
            self.ask(Ask::Value { table, key, column });
        } else if let Some(Cell::Text(text, _) | Cell::Number(text)) = row.cells.get(column) {
            let lines = Lines::new(text);
            self.panel = Panel::Value { column, key: None, lines, is_fixed: true, bytes: None };
        }
    }

    fn show_value(&mut self, value: &Value) {
        // The user may have gone on in the meantime.
        if !matches!(self.panel, Panel::Rows) {
            return;
        }
        let column = self.grid.column;
        let key = self.rows().get(self.grid.row).and_then(|r| r.key.clone());
        let is_computed = self.current().and_then(|t| t.columns.get(column)).is_none_or(|c| c.is_computed);
        let (text, bytes) = match value {
            Value::Blob(bytes) => {
                let lines: Vec<String> = bytes
                    .chunks(16)
                    .take(64)
                    .map(|part| part.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "))
                    .collect();
                (lines.join("\n"), Some(bytes.len()))
            }
            other => (sqlite::plain(other.into()), None),
        };
        let is_fixed = is_computed || bytes.is_some() || !self.can_change();
        let mut lines = Lines::new(&text);
        if is_fixed {
            lines.select_line(0);
        }
        self.panel = Panel::Value { column, key, lines, is_fixed, bytes };
    }

    pub fn save_value(&mut self, is_null: bool) {
        let Panel::Value { column, key: Some(key), lines, is_fixed: false, .. } = &self.panel else { return };
        let typed = if is_null { Typed::Null } else { Typed::Text(lines.text()) };
        let Some(table) = self.current() else { return };
        self.ask(Ask::Set { table: table.name.clone(), key: key.clone(), column: *column, typed });
    }

    pub fn save_new(&mut self) {
        let Panel::New { fields, .. } = &self.panel else { return };
        let typed = fields.iter().filter(|(_, edit)| !edit.text().is_empty());
        let values = typed.map(|(at, edit)| (*at, Typed::Text(edit.text().into()))).collect();
        let Some(table) = self.current() else { return };
        self.ask(Ask::Insert { table: table.name.clone(), values });
    }

    /// The key of the chosen row, if it can be deleted.
    pub fn chosen_key(&self) -> Option<Key> {
        self.rows().get(self.grid.row)?.key.clone().filter(|_| self.can_change())
    }
}

impl Launcher {
    pub(crate) fn open_database(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
        self.menu = None;
        let mut page = DatabasePage::empty();
        if let Some(path) = path {
            let (asks, asked) = unbounded();
            let (id, over) = (page.id, page.is_over.clone());
            let (reports, wake, copies) = (self.reports.clone(), ctx.clone(), self.database_copies.clone());
            (page.asks, page.phase, page.path) = (Some(asks), Phase::Opening, Some(path.clone()));
            std::thread::spawn(move || {
                let tell = |told| {
                    let _ = reports.send(Event::DatabaseNews(id, told));
                    wake.request_repaint();
                };
                let opened = Database::open(&path, copies).and_then(|db| Ok((db.tables()?, db)));
                match opened {
                    Ok((tables, db)) => {
                        let (is_writable, stop) = (db.is_writable(), db.stopper());
                        tell(Told::Opened(Ok(Opened { tables, is_writable, stop })));
                        serve(db, &asked, &over, &tell);
                    }
                    Err(why) => tell(Told::Opened(Err(why))),
                }
            });
        }
        self.database = Some(page);
    }

    pub(crate) fn database_news(&mut self, id: u64, told: Told) {
        let Some(page) = self.database.as_mut().filter(|p| p.id == id) else { return };
        let mut notice = None;
        match told {
            Told::Opened(Ok(Opened { tables, is_writable, stop })) => {
                (page.tables, page.is_writable, page.stop) = (tables, is_writable, Some(stop));
                page.phase = Phase::Open;
                page.choose_table(0);
            }
            Told::Opened(Err(why)) => page.phase = Phase::Failed(why),
            Told::Tables(tables) => {
                let name = page.current().map(|t| t.name.clone());
                let before = page.current().map(|t| t.columns.clone());
                page.tables = tables;
                let place = page.tables.iter().position(|t| Some(&t.name) == name.as_ref());
                page.table = place.unwrap_or(0);
                // A statement may have made it another table.
                if page.current().map(|t| t.columns.clone()) != before {
                    (page.order, page.page, page.is_new_table) = (None, None, true);
                    (page.grid, page.from) = (Grid::default(), 0);
                    page.read();
                }
            }
            Told::Page(number, result) => {
                if number == page.asked {
                    page.answered = number;
                    if let (Ok(new), Some(table)) = (&result, page.tables.get(page.table))
                        && (page.is_new_table || page.grid.widths.len() != table.columns.len())
                    {
                        let titles: Vec<String> = table.columns.iter().map(|c| c.name.clone()).collect();
                        page.grid.fit(&titles, &new.rows);
                        page.is_new_table = new.rows.is_empty();
                    }
                    page.page = Some(result);
                    page.grid.row = page.grid.row.min(page.rows().len().saturating_sub(1));
                }
            }
            Told::Value(Ok(value)) => page.show_value(&value),
            Told::Changed(Ok(before)) => {
                page.show_rows();
                page.read();
                page.ask(Ask::Tables);
                notice = Some(match before {
                    Before::Kept => "Saved. The database as it was is in the Recycle Bin".into(),
                    Before::Gone => "Saved. There is no copy of how it was before".into(),
                });
            }
            Told::Ran(result) => {
                if let Panel::Sql { outcome, is_running, grid, .. } = &mut page.panel {
                    *grid = Grid::default();
                    if let Ok(result) = &result {
                        grid.fit(&result.columns, &result.rows);
                    }
                    let has_changed = result.as_ref().is_ok_and(|r| r.changed.is_some());
                    (*outcome, *is_running) = (Some(result), false);
                    if has_changed {
                        page.read();
                        page.ask(Ask::Tables);
                    }
                }
            }
            Told::Saved(Ok(path)) => {
                page.show_rows();
                notice = Some(format!("Saved {}", name_of(&path)));
                self.open_output(path, true);
            }
            Told::Value(Err(why)) | Told::Changed(Err(why)) | Told::Saved(Err(why)) => notice = Some(why),
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
    }

    pub(crate) fn ask_to_delete_row(&mut self) {
        if self.database.as_ref().and_then(DatabasePage::chosen_key).is_some() {
            let question = Question {
                ask: "Delete this row from the table?".into(),
                detail: "The database as it was goes to the Recycle Bin first".into(),
                button: "Delete",
            };
            self.confirm_row(question);
        }
    }

    pub(crate) fn delete_row(&mut self) {
        let Some(page) = &self.database else { return };
        if let (Some(key), Some(table)) = (page.chosen_key(), page.current()) {
            page.ask(Ask::Delete { table: table.name.clone(), key });
        }
    }

    /// Ask where to, then write the file.
    pub(crate) fn export_database(&mut self, ctx: &egui::Context, goal: Goal) {
        let Some(page) = &self.database else { return };
        let (Some(path), Some(table)) = (&page.path, page.current()) else { return };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let clean = |name: &str| name.replace(|c: char| !c.is_alphanumeric() && !" -_.".contains(c), "_");
        let (name, extension) = match &goal {
            Goal::Table(format) => (format!("{stem} - {}", clean(&table.name)), format.extension()),
            Goal::All => (stem, "sql"),
            Goal::Value => (clean(table.columns.get(page.grid.column).map_or("value", |c| &c.name)), "bin"),
        };
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        let (id, reports, wake, window) = (page.id, self.reports.clone(), ctx.clone(), self.window);
        self.in_background(move || {
            let chosen = shell::pick_place(window, &name, extension);
            let _ = reports.send(Event::DatabasePlace(id, goal, chosen));
            wake.request_repaint();
            Ok(())
        });
    }

    pub(crate) fn database_place(&mut self, id: u64, goal: Goal, to: Option<PathBuf>) {
        let Some(page) = self.database.as_ref().filter(|p| p.id == id) else { return };
        let Some(to) = to else { return };
        // It would be emptied before it is read.
        if page.path.as_ref().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(to.as_os_str())) {
            return self.set_notice("Choose another name: this is the database itself");
        }
        match goal {
            Goal::Table(format) => {
                let Some(query) = page.query() else { return };
                page.ask(Ask::Export { query: Some(query), format, to });
            }
            Goal::All => page.ask(Ask::Export { query: None, format: Format::Sql, to }),
            Goal::Value => {
                let Panel::Value { column, key: Some(key), .. } = &page.panel else { return };
                let Some(table) = page.current() else { return };
                let (table, key, column) = (table.name.clone(), key.clone(), *column);
                page.ask(Ask::Save { table, key, column, to });
            }
        }
    }

    pub(crate) fn database_text(&mut self, text: &str) {
        let Some(page) = &mut self.database else { return };
        match &mut page.panel {
            Panel::Value { lines, is_fixed: false, .. } | Panel::Sql { lines, is_running: false, .. } => {
                lines.insert(text);
            }
            Panel::New { fields, at, .. } => {
                if let Some((_, edit)) = fields.get_mut(*at) {
                    edit.insert(text);
                }
            }
            Panel::Rows if matches!(page.phase, Phase::Open) => {
                page.search.insert(text);
                page.search_again();
            }
            _ => {}
        }
    }

    pub(crate) fn database_key(
        &mut self,
        ctx: &egui::Context,
        key: Press,
        repeat: bool,
        modifiers: Modifiers,
    ) {
        let (ctrl, shift) = (modifiers.ctrl, modifiers.shift);
        let Some(page) = &mut self.database else { return };
        ctx.request_repaint();
        if key == Press::Escape {
            if repeat {
                return;
            }
            if let (Panel::Sql { is_running: true, .. }, Some(stop)) = (&page.panel, &page.stop) {
                stop.stop();
            } else if matches!(page.panel, Panel::Rows) {
                if page.search.text().is_empty() {
                    self.database = None;
                } else {
                    page.search.set("");
                    page.search_again();
                }
            } else {
                page.show_rows();
            }
            return;
        }
        if ctrl && key == Press::O && !repeat {
            return self.choose_files(ctx, Purpose::Database);
        }
        if ctrl && key == Press::V {
            if let Some(text) = clipboard::text(self.host.window()) {
                let most = if matches!(page.panel, Panel::Rows) { 1000 } else { 4_000_000 };
                let text = text[..text.floor_char_boundary(most)].to_owned();
                self.database_text(&text);
            }
            return;
        }
        if !matches!(page.phase, Phase::Open) {
            return;
        }
        let mut copied = None;
        match &mut page.panel {
            Panel::Value { lines, is_fixed, .. } => match key {
                Press::Enter if ctrl && !repeat => page.save_value(false),
                Press::C | Press::X if ctrl => copied = Some(lines.selected()),
                Press::ArrowUp | Press::ArrowDown => lines.key(key, modifiers),
                _ if !*is_fixed => lines.key(key, modifiers),
                _ => {}
            },
            Panel::Sql { lines, is_running, .. } => match key {
                Press::Enter if ctrl && !repeat => page.run(),
                Press::C | Press::X if ctrl => copied = Some(lines.selected()),
                _ if !*is_running => lines.key(key, modifiers),
                _ => {}
            },
            Panel::New { fields, at, .. } => match key {
                Press::Enter if !repeat => page.save_new(),
                Press::ArrowDown | Press::Tab if !shift => {
                    *at = (*at + 1).min(fields.len().saturating_sub(1))
                }
                Press::ArrowUp | Press::Tab => *at = at.saturating_sub(1),
                _ => {
                    if let Some((_, edit)) = fields.get_mut(*at) {
                        edit_key(edit, key, modifiers);
                    }
                }
            },
            Panel::Structure { .. } => {
                if ctrl && key == Press::C {
                    copied = page.current().map(|t| t.sql.clone());
                }
            }
            Panel::Export => {}
            Panel::Rows => match key {
                Press::ArrowDown | Press::ArrowUp if ctrl => {
                    let next =
                        if key == Press::ArrowDown { page.table + 1 } else { page.table.wrapping_sub(1) };
                    page.choose_table(next);
                }
                Press::ArrowDown | Press::ArrowUp | Press::ArrowLeft | Press::ArrowRight => {
                    let count = page.rows().len();
                    page.grid.step(key, count);
                }
                Press::PageDown | Press::PageUp if !repeat => page.turn(key == Press::PageDown),
                Press::Enter if !repeat => page.open_value(),
                Press::N if ctrl && !repeat => page.show_new(),
                Press::R if ctrl && !repeat => page.show_sql(),
                Press::E if ctrl && !repeat => page.panel = Panel::Export,
                Press::F5 if !repeat => {
                    page.read();
                    page.ask(Ask::Tables);
                }
                Press::Delete if shift && !repeat => return self.ask_to_delete_row(),
                Press::C if ctrl => {
                    let selected = page.search.selected().to_owned();
                    let cell = page.rows().get(page.grid.row).and_then(|r| r.cells.get(page.grid.column));
                    copied = match cell {
                        _ if !selected.is_empty() => Some(selected),
                        Some(Cell::Text(text, _) | Cell::Number(text)) => Some(text.clone()),
                        _ => None,
                    };
                }
                _ => {
                    if edit_key(&mut page.search, key, modifiers).1 {
                        page.search_again();
                    }
                }
            },
        }
        if let Some(text) = copied {
            self.copy(&text, "Copied");
        }
    }

    pub(crate) fn database_keys(&self) -> Vec<(&'static str, &'static str)> {
        let Some(page) = &self.database else { return Vec::new() };
        let open = ("Ctrl O", "Open another");
        match (&page.phase, &page.panel) {
            (Phase::Open, Panel::Rows) => {
                let mut keys =
                    vec![("Enter", if page.can_change() { "Edit the value" } else { "Show the value" })];
                if page.can_change() {
                    keys.extend([("Ctrl N", "New row"), ("Shift Del", "Delete")]);
                }
                keys.extend([("Ctrl R", "SQL"), ("Esc", "Back")]);
                keys
            }
            (Phase::Open, Panel::Value { is_fixed: false, .. }) => {
                vec![("Ctrl Enter", "Save"), ("Esc", "Cancel")]
            }
            (Phase::Open, Panel::New { .. }) => vec![("Enter", "Save"), ("Esc", "Cancel")],
            (Phase::Open, Panel::Sql { is_running: true, .. }) => vec![("Esc", "Stop")],
            (Phase::Open, Panel::Sql { .. }) => vec![("Ctrl Enter", "Run"), ("Esc", "Back")],
            (Phase::Open, _) => vec![("Esc", "Back")],
            _ => vec![open, ("Esc", "Back")],
        }
    }

    pub(crate) fn database_status(&self) -> Option<String> {
        let page = self.database.as_ref()?;
        match page.phase {
            Phase::Open if page.is_slow() => Some("Searching…".into()),
            Phase::Open if !page.is_writable => Some("This database can only be read".into()),
            Phase::Open => page.place(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> Row {
        Row { key: None, cells: vec![Cell::Text(text.into(), false), Cell::Null] }
    }

    #[test]
    fn columns_are_as_wide_as_needed() {
        let titles = ["a".to_owned(), "a much longer title".to_owned()];
        let mut grid = Grid::default();
        grid.fit(&titles, &[row("x"), row(&"y".repeat(200))]);
        assert!(grid.widths[0] == 300.0 && grid.widths[1] > 150.0);
        for key in [Press::ArrowDown, Press::ArrowDown, Press::ArrowDown] {
            grid.step(key, 2);
        }
        assert_eq!(grid.row, 1);
    }

    #[test]
    fn pages_follow_each_other() {
        let mut page = DatabasePage::empty();
        let rows = |count| Some(Ok(sqlite::Page { rows: vec![row("x"); count], total: Some(700) }));
        page.page = rows(AT_ONCE);
        assert_eq!(page.place().as_deref(), Some("1–500 of 700 rows"));
        page.turn(false);
        assert_eq!(page.from, 0);
        page.turn(true);
        page.page = rows(200);
        assert_eq!((page.from, page.place().as_deref()), (500, Some("501–700 of 700 rows")));
        page.turn(true);
        assert_eq!(page.from, 500);
        page.turn(false);
        assert_eq!(page.from, 0);
    }
}
