//! Looks into SQLite databases of other programs, and changes them carefully.
//!
//! A database from elsewhere may contain triggers and views that were made to do
//! harm, so nothing it says is trusted: no extensions, no other files, and no
//! statement runs for ever.

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rusqlite::config::DbConfig;
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
pub use rusqlite::types::Value;
use rusqlite::types::ValueRef;
use rusqlite::{Batch, Connection, Error, ErrorCode, OpenFlags, params_from_iter};

use crate::before::{Before, Copies};

const HEADER: &[u8; 16] = b"SQLite format 3\0";
/// Another program may be writing for a moment.
const PATIENCE: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(30);
/// Counting a large table must not hold up the rest.
const COUNTING: Duration = Duration::from_millis(1200);
/// Of a text in a list; the rest is there when it is opened.
const SHOWN: usize = 300;
const MOST_ANSWERS: usize = 1000;
/// Of one value that is shown as a whole.
pub const LARGEST_VALUE: usize = 16 * 1024 * 1024;

pub type Answer<T> = Result<T, String>;

/// Whether this is such a database, whatever it is called.
pub fn is_database(path: &Path) -> bool {
    let mut head = [0; 16];
    std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok_and(|()| &head == HEADER)
}

/// Whether the name says so; for lists, where nothing is opened.
pub fn has_name(name: &str) -> bool {
    const ENDS: [&str; 8] = ["db", "db3", "sqlite", "sqlite3", "sqlitedb", "s3db", "sl3", "gpkg"];
    name.rsplit_once('.').is_some_and(|(_, e)| ENDS.contains(&&*e.to_ascii_lowercase()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// As it was declared; often empty.
    pub kind: String,
    /// Part of the primary key.
    pub is_key: bool,
    pub is_required: bool,
    pub default: Option<String>,
    /// Computed from others, so that it cannot be changed.
    pub is_computed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub is_view: bool,
    /// `None` when counting would take too long.
    pub rows: Option<u64>,
    pub columns: Vec<Column>,
    /// The statements that made it and its indexes and triggers.
    pub sql: String,
    /// Each row can be told from the others, which changes need.
    pub has_keys: bool,
}

/// A value as a list shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Number(String),
    /// With whether there is more of it.
    Text(String, bool),
    /// Only how many bytes.
    Blob(u64),
}

/// What tells a row from the others: its number, or its primary key.
#[derive(Debug, Clone, PartialEq)]
pub struct Key(Vec<Value>);

impl Key {
    /// To be given back as it is.
    pub fn to_text(&self) -> String {
        let one = |value: &Value| match value {
            Value::Null => "n".into(),
            Value::Integer(n) => format!("i{n}"),
            Value::Real(n) => format!("r{:x}", n.to_bits()),
            Value::Text(t) => format!("t{}", hex(t.as_bytes())),
            Value::Blob(b) => format!("b{}", hex(b)),
        };
        self.0.iter().map(one).collect::<Vec<_>>().join(".")
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let one = |part: &str| {
            let rest = part.get(1..)?;
            Some(match part.as_bytes()[0] {
                b'n' => Value::Null,
                b'i' => Value::Integer(rest.parse().ok()?),
                b'r' => Value::Real(f64::from_bits(u64::from_str_radix(rest, 16).ok()?)),
                b't' => Value::Text(String::from_utf8(unhex(rest)?).ok()?),
                b'b' => Value::Blob(unhex(rest)?),
                _ => return None,
            })
        };
        text.split('.').map(one).collect::<Option<Vec<_>>>().map(Self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `None` in views and answers.
    pub key: Option<Key>,
    pub cells: Vec<Cell>,
}

/// Which part of a table, and in which order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub table: String,
    /// Only rows that contain this, in the column with this number or in any.
    pub search: String,
    pub within: Option<usize>,
    /// A column, and whether the largest comes first.
    pub order: Option<(usize, bool)>,
    pub from: u64,
    pub most: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub rows: Vec<Row>,
    /// All that fit the search; `None` when counting takes too long.
    pub total: Option<u64>,
}

/// What a statement answered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
    pub is_cut: bool,
    /// Rows that were changed, when something could change.
    pub changed: Option<u64>,
}

/// What the user typed for a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    Null,
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
    Sql,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Csv, Self::Json, Self::Sql];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Sql => "sql",
        }
    }
}

/// Stops what is running, from any thread.
#[derive(Debug, Clone)]
pub struct Stop(Arc<AtomicBool>);

impl PartialEq for Stop {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub struct Database {
    db: Connection,
    path: PathBuf,
    is_writable: bool,
    copies: Arc<Copies>,
    until: Arc<Mutex<Option<Instant>>>,
    stopped: Arc<AtomicBool>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    rest.is_empty().then(|| pairs.iter().map(|[a, b]| Some(digit(*a)? * 16 + digit(*b)?)).collect())?
}

/// `"na""me"`
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn explain(error: Error) -> String {
    match &error {
        Error::SqliteFailure(failure, message) => match failure.code {
            ErrorCode::NotADatabase => "This is no SQLite database, or it is encrypted".into(),
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => {
                "Another program is using this database".into()
            }
            ErrorCode::ReadOnly => "This database can only be read".into(),
            ErrorCode::DatabaseCorrupt => "This database is damaged".into(),
            ErrorCode::OperationInterrupted => "Stopped, because it took too long".into(),
            ErrorCode::AuthorizationForStatementDenied => "This statement is not allowed here".into(),
            ErrorCode::DiskFull => "Not enough room on this drive".into(),
            _ => message.clone().unwrap_or_else(|| error.to_string()),
        },
        Error::QueryReturnedNoRows => "This row does not exist any more".into(),
        Error::SqlInputError { msg, .. } => msg.clone(),
        _ => error.to_string(),
    }
}

/// Real numbers as SQLite itself writes them.
fn number(value: f64) -> String {
    if value.is_finite() && value == value.trunc() && value.abs() < 1e15 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

/// From two columns: the value or its size, and its type.
fn cell(value: ValueRef, kind: ValueRef) -> Cell {
    match value {
        ValueRef::Null => Cell::Null,
        ValueRef::Integer(n) if kind.as_str() == Ok("blob") => Cell::Blob(n as u64),
        ValueRef::Integer(n) => Cell::Number(n.to_string()),
        ValueRef::Real(n) => Cell::Number(number(n)),
        ValueRef::Text(t) => short(&String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => Cell::Blob(b.len() as u64),
    }
}

fn short(text: &str) -> Cell {
    match text.char_indices().nth(SHOWN) {
        Some((end, _)) => Cell::Text(text[..end].into(), true),
        None => Cell::Text(text.into(), false),
    }
}

/// Which type a column prefers, by the rules of SQLite.
fn takes_any(kind: &str) -> bool {
    let kind = kind.to_ascii_uppercase();
    kind.is_empty() || (kind.contains("BLOB") && !kind.contains("INT"))
}

impl Database {
    /// `copies` keeps the version before the first change.
    pub fn open(path: &Path, copies: Arc<Copies>) -> Answer<Self> {
        if !path.is_file() {
            return Err("It does not exist any more".into());
        }
        // An empty file is a database without tables, but not for anybody here.
        if !is_database(path) {
            return Err("This is no SQLite database, or it is encrypted".into());
        }
        let common = OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let try_to = |flags| {
            let db = Connection::open_with_flags(path, flags | common)?;
            db.busy_timeout(PATIENCE)?;
            // Nothing is read before this.
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
            Ok::<_, Error>(db)
        };
        let is_locked = std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly());
        let mut opened = if is_locked {
            Err(Error::InvalidQuery)
        } else {
            try_to(OpenFlags::SQLITE_OPEN_READ_WRITE)
                .and_then(|db| Ok((!db.is_readonly(rusqlite::MAIN_DB)?, db)))
        };
        if opened.is_err() {
            opened = try_to(OpenFlags::SQLITE_OPEN_READ_ONLY).map(|db| (false, db));
        }
        let (is_writable, db) = opened.map_err(explain)?;
        let mut this = Self {
            db,
            path: path.into(),
            is_writable,
            copies,
            until: Arc::default(),
            stopped: Arc::default(),
        };
        this.protect().map_err(explain)?;
        Ok(this)
    }

    fn protect(&mut self) -> Result<(), Error> {
        self.db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        self.db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        self.guard(true)?;
        let (until, stopped) = (self.until.clone(), self.stopped.clone());
        self.db.progress_handler(
            4000,
            Some(move || {
                stopped.load(Ordering::Relaxed) || until.lock().is_some_and(|until| Instant::now() > until)
            }),
        )
    }

    /// No other files, and nothing that counts for the whole program.
    fn guard(&mut self, on: bool) -> Result<(), Error> {
        fn check(context: AuthContext<'_>) -> Authorization {
            match context.action {
                AuthAction::Attach { .. } | AuthAction::Detach { .. } => Authorization::Deny,
                AuthAction::Pragma { pragma_name, .. }
                    if pragma_name.eq_ignore_ascii_case("temp_store_directory")
                        || pragma_name.eq_ignore_ascii_case("data_store_directory") =>
                {
                    Authorization::Deny
                }
                _ => Authorization::Allow,
            }
        }
        self.db.authorizer(on.then_some(check))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_writable(&self) -> bool {
        self.is_writable
    }

    pub fn stopper(&self) -> Stop {
        Stop(self.stopped.clone())
    }

    fn within<T>(&self, time: Duration, work: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        self.stopped.store(false, Ordering::Relaxed);
        *self.until.lock() = Some(Instant::now() + time);
        let result = work();
        *self.until.lock() = None;
        result
    }

    /// The tables and views, as the schema has them, without those that SQLite
    /// uses itself.
    pub fn tables(&self) -> Answer<Vec<Table>> {
        let list = self.within(LONGEST, || {
            let mut list = self.db.prepare(
                "SELECT name, type FROM pragma_table_list
                 WHERE schema = 'main' AND type <> 'shadow' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                 ORDER BY type = 'view', name COLLATE NOCASE",
            )?;
            list.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)? == "view")))?
                .collect::<Result<Vec<(String, bool)>, _>>()
        });
        let list = list.map_err(explain)?;
        let until = Instant::now() + 2 * COUNTING;
        list.into_iter()
            .map(|(name, is_view)| {
                // A view may be anything, and nobody asked for it yet.
                let rows = if is_view || Instant::now() > until { None } else { self.count(&name, "", &[]) };
                self.table(&name, is_view, rows)
            })
            .collect()
    }

    fn table(&self, name: &str, is_view: bool, rows: Option<u64>) -> Answer<Table> {
        let read = || {
            let sql: Vec<String> = self
                .db
                .prepare(
                    "SELECT sql FROM sqlite_schema WHERE tbl_name = ?1 COLLATE NOCASE AND sql IS NOT NULL
                     ORDER BY type NOT IN ('table', 'view'), name",
                )?
                .query_map([name], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            Ok::<_, Error>(Table {
                columns: self.columns(name)?,
                has_keys: !is_view && self.key_of(name).is_ok(),
                name: name.into(),
                is_view,
                rows,
                sql: sql.iter().map(|s| format!("{s};")).collect::<Vec<_>>().join("\n\n"),
            })
        };
        self.within(LONGEST, read).map_err(explain)
    }

    fn columns(&self, table: &str) -> Result<Vec<Column>, Error> {
        let mut list = self.db.prepare_cached(
            "SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1)
             WHERE hidden <> 1",
        )?;
        let columns = list.query_map([table], |r| {
            Ok(Column {
                name: r.get(0)?,
                kind: r.get(1)?,
                is_required: r.get(2)?,
                default: r.get(3)?,
                is_key: r.get::<_, i64>(4)? > 0,
                is_computed: r.get::<_, i64>(5)? >= 2,
            })
        })?;
        let columns = columns.collect::<Result<Vec<_>, _>>()?;
        if columns.is_empty() { Err(Error::InvalidColumnName(table.into())) } else { Ok(columns) }
    }

    /// The expressions that tell rows apart.
    fn key_of(&self, table: &str) -> Result<Vec<String>, Error> {
        let (kind, without_rowid): (String, bool) = self
            .db
            .prepare_cached(
                "SELECT type, wr FROM pragma_table_list WHERE schema = 'main' AND name = ?1 COLLATE NOCASE",
            )?
            .query_row([table], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if kind == "view" {
            return Err(Error::InvalidQuery);
        }
        let columns = self.columns(table)?;
        if without_rowid {
            let keys: Vec<_> = columns.iter().filter(|c| c.is_key).map(|c| quoted(&c.name)).collect();
            return if keys.is_empty() { Err(Error::InvalidQuery) } else { Ok(keys) };
        }
        // A column may have one of these names and mean something else.
        let is_free = |name: &&str| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(name));
        let name = ["rowid", "_rowid_", "oid"].into_iter().find(is_free).ok_or(Error::InvalidQuery)?;
        self.db.prepare(&format!("SELECT {name} FROM {} LIMIT 0", quoted(table)))?;
        Ok(vec![name.into()])
    }

    /// `WHERE …` for a search, with what belongs into it.
    fn condition(&self, query: &Query, columns: &[Column]) -> (String, Vec<Value>) {
        if query.search.is_empty() {
            return (String::new(), Vec::new());
        }
        let pattern = query.search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let wanted = columns.iter().enumerate().filter(|(at, _)| query.within.is_none_or(|w| w == *at));
        let parts = wanted.map(|(_, c)| {
            let name = quoted(&c.name);
            format!("(typeof({name}) <> 'blob' AND {name} LIKE ?1 ESCAPE '\\')")
        });
        let parts: Vec<_> = parts.collect();
        let parts = if parts.is_empty() { "0".into() } else { parts.join(" OR ") };
        (format!(" WHERE ({parts})"), vec![Value::Text(format!("%{pattern}%"))])
    }

    fn order(query: &Query, columns: &[Column], keys: &[String]) -> String {
        let chosen = query.order.and_then(|(at, down)| Some((columns.get(at)?, down)));
        let mut by: Vec<String> =
            chosen.iter().map(|(c, down)| quoted(&c.name) + if *down { " DESC" } else { "" }).collect();
        // Otherwise, rows with the same value could change places between pages.
        by.extend(keys.iter().cloned());
        if by.is_empty() { String::new() } else { format!(" ORDER BY {}", by.join(", ")) }
    }

    fn count(&self, table: &str, condition: &str, values: &[Value]) -> Option<u64> {
        let sql = format!("SELECT count(*) FROM {}{condition}", quoted(table));
        let count = self
            .within(COUNTING, || self.db.query_row(&sql, params_from_iter(values), |r| r.get::<_, i64>(0)));
        count.ok().map(|n| n as u64)
    }

    pub fn page(&self, query: &Query) -> Answer<Page> {
        let read = || {
            let columns = self.columns(&query.table)?;
            let keys = self.key_of(&query.table).unwrap_or_default();
            let (condition, values) = self.condition(query, &columns);
            // Large values stay where they are: only their type and size is read.
            let wanted = columns.iter().map(|c| {
                let name = quoted(&c.name);
                let (long, text) = (SHOWN + 1, "'text'");
                format!(
                    "CASE typeof({name}) WHEN 'blob' THEN length({name}) \
                     WHEN {text} THEN substr({name}, 1, {long}) ELSE {name} END, typeof({name})"
                )
            });
            let wanted: Vec<String> = keys.iter().cloned().chain(wanted).collect();
            let sql = format!(
                "SELECT {} FROM {}{condition}{} LIMIT {} OFFSET {}",
                wanted.join(", "),
                quoted(&query.table),
                Self::order(query, &columns, &keys),
                query.most,
                query.from,
            );
            let mut statement = self.db.prepare(&sql)?;
            let rows = statement.query_map(params_from_iter(&values), |r| {
                let key: Result<Vec<Value>, _> = (0..keys.len()).map(|at| r.get(at)).collect();
                let key = Some(Key(key?)).filter(|k| !k.0.is_empty());
                let cells = (0..columns.len()).map(|at| {
                    let at = keys.len() + 2 * at;
                    Ok(cell(r.get_ref(at)?, r.get_ref(at + 1)?))
                });
                Ok(Row { key, cells: cells.collect::<Result<_, Error>>()? })
            })?;
            Ok::<_, Error>((rows.collect::<Result<Vec<_>, _>>()?, condition, values))
        };
        let (rows, condition, values) = self.within(LONGEST, read).map_err(explain)?;
        let seen = query.from + rows.len() as u64;
        // The last page says it without counting.
        let is_end = rows.len() < query.most && (!rows.is_empty() || query.from == 0);
        let total = if is_end { Some(seen) } else { self.count(&query.table, &condition, &values) };
        Ok(Page { rows, total })
    }

    fn place(&self, table: &str, key: &Key) -> Result<String, Error> {
        let keys = self.key_of(table)?;
        if keys.len() != key.0.len() {
            return Err(Error::QueryReturnedNoRows);
        }
        let parts: Vec<_> = keys.iter().enumerate().map(|(at, k)| format!("{k} IS ?{}", at + 1)).collect();
        Ok(format!("{} WHERE {}", quoted(table), parts.join(" AND ")))
    }

    fn column(&self, table: &str, column: usize) -> Result<Column, Error> {
        let mut columns = self.columns(table)?;
        if column < columns.len() {
            Ok(columns.swap_remove(column))
        } else {
            Err(Error::InvalidColumnIndex(column))
        }
    }

    /// One value as a whole.
    pub fn value(&self, table: &str, key: &Key, column: usize) -> Answer<Value> {
        let read = || {
            let name = quoted(&self.column(table, column)?.name);
            let place = self.place(table, key)?;
            let size = format!("SELECT length(CAST({name} AS BLOB)) FROM {place}");
            let size = self.db.query_row(&size, params_from_iter(&key.0), |r| r.get::<_, Option<i64>>(0))?;
            if size.is_some_and(|s| s > LARGEST_VALUE as i64) {
                return Ok(None);
            }
            let value = format!("SELECT {name} FROM {place}");
            self.db.query_row(&value, params_from_iter(&key.0), |r| r.get(0)).map(Some)
        };
        self.within(LONGEST, read).map_err(explain)?.ok_or_else(|| "Too large".into())
    }

    /// Before every change: whether it is possible, and a copy.
    fn prepare(&self) -> Answer<Before> {
        if !self.is_writable {
            return Err("This database can only be read".into());
        }
        // With everything that is still in the journal beside it.
        Ok(self.copies.keep(&self.path, |to| {
            self.db.backup(rusqlite::MAIN_DB, to, None::<fn(rusqlite::backup::Progress)>).is_ok()
        }))
    }

    /// The way SQLite would store it in this column. Without a type, a number
    /// stays a number and everything else is text.
    fn typed(column: &Column, typed: &Typed) -> Value {
        match typed {
            Typed::Null => Value::Null,
            Typed::Text(text) if takes_any(&column.kind) => {
                match (text.parse::<i64>(), text.parse::<f64>()) {
                    (Ok(n), _) if n.to_string() == *text => Value::Integer(n),
                    (_, Ok(n)) if text.contains('.') && number(n) == *text => Value::Real(n),
                    _ => Value::Text(text.clone()),
                }
            }
            Typed::Text(text) => Value::Text(text.clone()),
        }
    }

    pub fn set(&self, table: &str, key: &Key, column: usize, typed: &Typed) -> Answer<Before> {
        let column = self.column(table, column).map_err(explain)?;
        if column.is_computed {
            return Err("This value is computed from others".into());
        }
        let place = self.place(table, key).map_err(explain)?;
        let before = self.prepare()?;
        let name = quoted(&column.name);
        let sql = format!("UPDATE {} SET {name} = ?{}{}", quoted(table), key.0.len() + 1, {
            let at = quoted(table).len();
            &place[at..]
        });
        let mut values = key.0.clone();
        values.push(Self::typed(&column, typed));
        let changed = self.within(LONGEST, || self.db.execute(&sql, params_from_iter(values)));
        if changed.map_err(explain)? == 0 {
            return Err("This row does not exist any more".into());
        }
        Ok(before)
    }

    /// Columns that are not named get what the table says.
    pub fn insert(&self, table: &str, values: &[(usize, Typed)]) -> Answer<Before> {
        let columns = self.columns(table).map_err(explain)?;
        let mut named = Vec::new();
        for (at, typed) in values {
            let column = columns.get(*at).filter(|c| !c.is_computed).ok_or("Which column?")?;
            named.push((quoted(&column.name), Self::typed(column, typed)));
        }
        let before = self.prepare()?;
        let sql = if named.is_empty() {
            format!("INSERT INTO {} DEFAULT VALUES", quoted(table))
        } else {
            let names: Vec<&str> = named.iter().map(|(name, _)| &**name).collect();
            let marks = vec!["?"; named.len()].join(", ");
            format!("INSERT INTO {} ({}) VALUES ({marks})", quoted(table), names.join(", "))
        };
        let values = named.into_iter().map(|(_, value)| value);
        self.within(LONGEST, || self.db.execute(&sql, params_from_iter(values))).map_err(explain)?;
        Ok(before)
    }

    /// All of them or none.
    pub fn delete(&self, table: &str, keys: &[Key]) -> Answer<Before> {
        let before = self.prepare()?;
        let work = || {
            let change = self.db.unchecked_transaction()?;
            for key in keys {
                let sql = format!("DELETE FROM {}", self.place(table, key)?);
                if self.db.execute(&sql, params_from_iter(&key.0))? == 0 {
                    return Err(Error::QueryReturnedNoRows);
                }
            }
            change.commit()
        };
        self.within(LONGEST, work).map_err(explain)?;
        Ok(before)
    }

    /// One or several statements; the answer is that of the last one that has
    /// one. When one fails, those before it are undone as well.
    pub fn run(&mut self, sql: &str, may_change: bool) -> Answer<Outcome> {
        let bare = sql.trim().trim_end_matches(';').trim_end();
        if bare.is_empty() {
            return Err("Type a statement first".into());
        }
        if bare.eq_ignore_ascii_case("vacuum") {
            return self.compact(may_change);
        }
        let mut starts =
            sql.split(';').map(|s| s.split_whitespace().next().unwrap_or_default().to_lowercase());
        const ALONE: [&str; 8] =
            ["begin", "commit", "end", "rollback", "savepoint", "release", "vacuum", "pragma"];
        let is_wrapped = !starts.any(|s| ALONE.contains(&&*s));
        let work = || -> Answer<Outcome> {
            if is_wrapped {
                self.db.execute_batch("BEGIN").map_err(explain)?;
            }
            let before = self.db.total_changes();
            let (mut outcome, mut changes) = (Outcome::default(), false);
            let mut all = Batch::new(&self.db, sql);
            while let Some(mut statement) = all.next().map_err(explain)? {
                if !statement.readonly() {
                    if !may_change {
                        return Err("Changing files is switched off on the computer".into());
                    }
                    self.prepare()?;
                    changes = true;
                }
                if statement.column_count() == 0 {
                    statement.raw_execute().map_err(explain)?;
                    continue;
                }
                let columns = statement.column_names().map(str::to_owned).collect::<Vec<_>>();
                let (mut list, mut is_cut) = (Vec::new(), false);
                let mut rows = statement.raw_query();
                while let Some(row) = rows.next().map_err(explain)? {
                    if list.len() == MOST_ANSWERS {
                        is_cut = true;
                        break;
                    }
                    let cells = (0..columns.len()).map(|at| Ok(cell(row.get_ref(at)?, ValueRef::Null)));
                    let cells = cells.collect::<Result<_, Error>>().map_err(explain)?;
                    list.push(Row { key: None, cells });
                }
                outcome = Outcome { columns, rows: list, is_cut, changed: None };
            }
            outcome.changed = changes.then(|| self.db.total_changes() - before);
            if is_wrapped {
                self.db.execute_batch("COMMIT").map_err(explain)?;
            }
            Ok(outcome)
        };
        self.stopped.store(false, Ordering::Relaxed);
        *self.until.lock() = Some(Instant::now() + LONGEST);
        let result = work();
        *self.until.lock() = None;
        // Nothing stays open behind the back of whoever uses the database.
        if !self.db.is_autocommit() {
            let _ = self.db.execute_batch("ROLLBACK");
            if result.is_ok() {
                return Err("A transaction was left open, so nothing was changed".into());
            }
        }
        result
    }

    /// Give back the room of what was deleted.
    fn compact(&mut self, may_change: bool) -> Answer<Outcome> {
        if !may_change {
            return Err("Changing files is switched off on the computer".into());
        }
        self.prepare()?;
        // It writes to a file of its own, which the guard does not allow.
        self.guard(false).map_err(explain)?;
        let result = self.db.execute_batch("VACUUM");
        self.guard(true).map_err(explain)?;
        result.map_err(explain)?;
        Ok(Outcome { changed: Some(0), ..Outcome::default() })
    }

    /// Everything that fits the search, in the order that is shown.
    pub fn export(&self, query: &Query, format: Format, out: &mut dyn Write) -> Answer<u64> {
        let columns = self.columns(&query.table).map_err(explain)?;
        let keys = self.key_of(&query.table).unwrap_or_default();
        let (condition, values) = self.condition(query, &columns);
        let names: Vec<String> = columns.iter().map(|c| quoted(&c.name)).collect();
        let sql = format!(
            "SELECT {} FROM {}{condition}{}",
            names.join(", "),
            quoted(&query.table),
            Self::order(query, &columns, &keys)
        );
        let titles: Vec<&str> = columns.iter().map(|c| &*c.name).collect();
        let is_stored: Vec<bool> = columns.iter().map(|c| !c.is_computed).collect();
        self.write(&sql, &values, &query.table, (&titles, &is_stored), format, out)
    }

    fn write(
        &self,
        sql: &str,
        values: &[Value],
        table: &str,
        (titles, is_stored): (&[&str], &[bool]),
        format: Format,
        out: &mut dyn Write,
    ) -> Answer<u64> {
        let not_saved = |e: std::io::Error| format!("Not saved: {e}");
        let mut count = 0;
        // Excel takes it for UTF-8 only with this at the beginning.
        let begin = match format {
            Format::Csv => {
                "\u{feff}".to_owned()
                    + &titles.iter().map(|t| field(t)).collect::<Vec<_>>().join(",")
                    + "\r\n"
            }
            Format::Json => "[".into(),
            Format::Sql => String::new(),
        };
        out.write_all(begin.as_bytes()).map_err(not_saved)?;
        let stored = || titles.iter().zip(is_stored).enumerate().filter(|(_, (_, is_stored))| **is_stored);
        let names: Vec<String> = stored().map(|(_, (title, _))| quoted(title)).collect();
        let into = format!("INSERT INTO {} ({}) VALUES (", quoted(table), names.join(", "));
        let mut statement = self.db.prepare(sql).map_err(explain)?;
        let mut rows = statement.query(params_from_iter(values)).map_err(explain)?;
        while let Some(row) = rows.next().map_err(explain)? {
            let get = |at| row.get_ref(at).map_err(explain);
            let line = match format {
                Format::Csv => {
                    let cells = (0..titles.len()).map(|at| Ok(field(&plain(get(at)?))));
                    cells.collect::<Answer<Vec<_>>>()?.join(",") + "\r\n"
                }
                Format::Json => {
                    let cells =
                        (0..titles.len()).map(|at| Ok(format!("{}:{}", json(titles[at]), json_of(get(at)?))));
                    let start = if count == 0 { "\n" } else { ",\n" };
                    format!("{start}{{{}}}", cells.collect::<Answer<Vec<_>>>()?.join(","))
                }
                Format::Sql => {
                    let cells = stored().map(|(at, _)| Ok(sql_of(get(at)?)));
                    format!("{into}{});\n", cells.collect::<Answer<Vec<_>>>()?.join(", "))
                }
            };
            out.write_all(line.as_bytes()).map_err(not_saved)?;
            count += 1;
        }
        if format == Format::Json {
            out.write_all(b"\n]\n").map_err(not_saved)?;
        }
        out.flush().map_err(not_saved)?;
        Ok(count)
    }

    /// The whole database as statements that make it again.
    pub fn dump(&self, out: &mut dyn Write) -> Answer<u64> {
        let not_saved = |e: std::io::Error| format!("Not saved: {e}");
        out.write_all(b"PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\n").map_err(not_saved)?;
        let parts = |which: &str| {
            let sql =
                format!("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND {which} ORDER BY rowid");
            let mut list = self.db.prepare(&sql)?;
            list.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, Error>>()
        };
        let mut count = 0;
        for table in self.tables()?.iter().filter(|t| !t.is_view) {
            let first = table.sql.split(";\n\n").next().unwrap_or_default().trim_end_matches(';');
            out.write_all(format!("{first};\n").as_bytes()).map_err(not_saved)?;
            let all = Query { table: table.name.clone(), ..Query::default() };
            count += self.export(&all, Format::Sql, out)?;
        }
        for sql in parts("type <> 'table'").map_err(explain)? {
            out.write_all(format!("{sql};\n").as_bytes()).map_err(not_saved)?;
        }
        out.write_all(b"COMMIT;\n").and_then(|()| out.flush()).map_err(not_saved)?;
        Ok(count)
    }
}

/// As people read it; bytes as digits.
pub fn plain(value: ValueRef) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(n) => number(n),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
        ValueRef::Blob(b) => hex(b),
    }
}

/// For a CSV file.
fn field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r', ';', '\t']) || text.starts_with(' ') || text.ends_with(' ') {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into()
    }
}

fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out + "\""
}

fn json_of(value: ValueRef) -> String {
    match value {
        ValueRef::Null => "null".into(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(n) if n.is_finite() => number(n),
        ValueRef::Real(_) => "null".into(),
        other => json(&plain(other)),
    }
}

fn sql_of(value: ValueRef) -> String {
    match value {
        ValueRef::Null => "NULL".into(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(n) if n.is_finite() => number(n),
        // What SQLite reads as infinite.
        ValueRef::Real(n) => if n > 0.0 { "9e999" } else { "-9e999" }.into(),
        ValueRef::Text(t) => literal(&String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => format!("X'{}'", hex(b)),
    }
}

#[cfg(test)]
mod tests;
