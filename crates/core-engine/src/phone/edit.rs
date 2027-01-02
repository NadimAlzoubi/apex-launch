//! Files that are changed on the phone: text and Office files as a whole, and
//! databases row by row.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252, WINDOWS_1256};

use super::Shared;
use super::files::{self, Answer, explain, guard, guard_place, may_change};
use super::http::{Request, decode, json};
use crate::before::{Before, Copies};
use crate::desk::{free_name, free_place, name_of};
use crate::os;
use crate::sqlite::{Cell, Database, Format, Key, Query, Row, Typed, Value};

/// More than that is no fun on a phone.
pub const LARGEST_TEXT: u64 = 4 * 1024 * 1024;
pub const LARGEST_OFFICE: u64 = 80 * 1024 * 1024;
const LARGEST_VALUE: u64 = 1024 * 1024;
const ROWS: usize = 100;

const WORD: [&str; 2] = ["docx", "docm"];
const SHEET: [&str; 2] = ["xlsx", "xlsm"];
const SLIDES: [&str; 2] = ["pptx", "pptm"];

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// The part of the page that an Office file is opened with.
pub fn office(name: &str) -> Option<&'static str> {
    let extension = extension(name);
    let is = |list: &[&str]| list.contains(&&*extension);
    if is(&WORD) {
        Some("word")
    } else if is(&SHEET) {
        Some("sheet")
    } else {
        is(&SLIDES).then_some("slides")
    }
}

/// Changes whenever the file does.
fn version(path: &Path) -> Result<String, String> {
    let facts = std::fs::metadata(path).map_err(|e| explain(&e))?;
    if !facts.is_file() {
        return Err("It does not exist any more".into());
    }
    let since = facts.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    Ok(format!("{:x}-{:x}", since.map_or(0, |t| t.as_nanos()), facts.len()))
}

fn may_be_changed(path: &Path, shared: &Shared) -> bool {
    may_change(shared).is_ok()
        && guard(path, shared).is_ok()
        && std::fs::metadata(path).is_ok_and(|m| !m.permissions().readonly())
}

/// What the page has to know before it opens a file.
pub fn facts(path: &Path, shared: &Shared) -> Answer {
    Ok(format!("{{\"version\":\"{}\",\"change\":{}}}", version(path)?, may_be_changed(path, shared)))
}

// --- text

#[derive(Debug, Clone, Copy, PartialEq)]
enum Letters {
    Utf8 {
        has_mark: bool,
    },
    Utf16 {
        is_big: bool,
    },
    /// One byte for each letter, as before Unicode.
    Old(&'static Encoding),
}

impl Letters {
    fn name(self) -> &'static str {
        match self {
            Self::Utf8 { has_mark: false } => "UTF-8",
            Self::Utf8 { has_mark: true } => "UTF-8 BOM",
            Self::Utf16 { is_big: false } => "UTF-16 LE",
            Self::Utf16 { is_big: true } => "UTF-16 BE",
            Self::Old(old) => old.name(),
        }
    }

    /// `None` when a letter does not exist in it.
    fn write(self, text: &str) -> Option<Vec<u8>> {
        let bytes: fn(u16, bool) -> [u8; 2] = |u, big| if big { u.to_be_bytes() } else { u.to_le_bytes() };
        match self {
            Self::Utf8 { has_mark } => {
                Some([if has_mark { &b"\xEF\xBB\xBF"[..] } else { b"" }, text.as_bytes()].concat())
            }
            Self::Utf16 { is_big } => Some(
                std::iter::once(0xFEFF).chain(text.encode_utf16()).flat_map(|u| bytes(u, is_big)).collect(),
            ),
            Self::Old(old) => {
                let (bytes, _, has_others) = old.encode(text);
                (!has_others).then(|| bytes.into_owned())
            }
        }
    }
}

/// Arabic words are rows of bytes above 127; in other languages such letters
/// stand alone between the usual ones.
fn old_letters(bytes: &[u8]) -> &'static Encoding {
    let is_high = |at: Option<&u8>| at.is_some_and(|b| *b >= 0x80);
    let (mut all, mut together) = (0, 0);
    for (at, _) in bytes.iter().enumerate().filter(|(_, b)| **b >= 0x80) {
        all += 1;
        let before = at.checked_sub(1).and_then(|at| bytes.get(at));
        together += usize::from(is_high(before) || is_high(bytes.get(at + 1)));
    }
    if 2 * together > all { WINDOWS_1256 } else { WINDOWS_1252 }
}

/// The text, only when it can be written back exactly as it was.
fn read(bytes: &[u8]) -> Option<(String, Letters)> {
    let (text, letters) = match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => {
            (String::from_utf8(rest.into()).ok()?, Letters::Utf8 { has_mark: true })
        }
        [0xFF, 0xFE, rest @ ..] | [0xFE, 0xFF, rest @ ..] => {
            let is_big = bytes[0] == 0xFE;
            let (pairs, _) = rest.as_chunks::<2>();
            let units: Vec<u16> = pairs
                .iter()
                .map(|p| if is_big { u16::from_be_bytes(*p) } else { u16::from_le_bytes(*p) })
                .collect();
            (String::from_utf16(&units).ok()?, Letters::Utf16 { is_big })
        }
        _ => match UTF_8.decode_without_bom_handling_and_without_replacement(bytes) {
            Some(text) => (text.into_owned(), Letters::Utf8 { has_mark: false }),
            None => {
                let old = old_letters(bytes);
                let text = old.decode_without_bom_handling_and_without_replacement(bytes)?;
                (text.into_owned(), Letters::Old(old))
            }
        },
    };
    let is_same = !text.contains('\0') && letters.write(&text).as_deref() == Some(bytes);
    is_same.then_some((text, letters))
}

/// Each line with what ends it: `\r\n`, `\n`, `\r`, or nothing.
fn lines(text: &str) -> Vec<(&str, &str)> {
    let (mut lines, mut rest) = (Vec::new(), text);
    while let Some(at) = rest.find(['\r', '\n']) {
        let length = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        lines.push((&rest[..at], &rest[at..at + length]));
        rest = &rest[at + length..];
    }
    lines.push((rest, ""));
    lines
}

/// Browsers know only `\n`. Lines that stayed keep their own ending, and new
/// ones get the usual one of this file.
fn with_endings(old: &str, new: &str) -> String {
    let (old, new) = (lines(old), lines(new));
    let count = |ending: &str| old.iter().filter(|(_, e)| *e == ending).count();
    let usual = if count("\n") > count("\r\n").max(count("\r")) {
        "\n"
    } else if count("\r") > count("\r\n") {
        "\r"
    } else {
        "\r\n"
    };
    let most = old.len().min(new.len());
    let before = old.iter().zip(&new).take_while(|(a, b)| a.0 == b.0).count();
    let after = old.iter().rev().zip(new.iter().rev()).take(most - before);
    let after = after.take_while(|(a, b)| a.0 == b.0).count();
    let mut text = String::new();
    for (at, (line, ending)) in new.iter().enumerate() {
        text += line;
        let same = if at < before {
            old.get(at)
        } else if at >= new.len() - after {
            old.get(at + old.len() - new.len())
        } else {
            None
        };
        // The last line has none, and every other one has to have one.
        text += match same {
            _ if ending.is_empty() => "",
            Some((_, e)) if !e.is_empty() => e,
            _ => usual,
        };
    }
    text
}

fn read_text(path: &Path) -> Result<(String, Letters), String> {
    let size = std::fs::metadata(path).map_err(|e| explain(&e))?.len();
    if size > LARGEST_TEXT {
        return Err("Too large to change here".into());
    }
    read(&std::fs::read(path).map_err(|e| explain(&e))?).ok_or_else(|| "This is not a text file".into())
}

pub fn text(path: &Path, shared: &Shared) -> Answer {
    // Before the text, so that a change in between is noticed.
    let version = version(path)?;
    let (text, letters) = read_text(path)?;
    Ok(format!(
        "{{\"version\":\"{version}\",\"change\":{},\"letters\":\"{}\",\"text\":{}}}",
        may_be_changed(path, shared),
        letters.name(),
        json(&text)
    ))
}

/// An empty file, to be filled on the phone.
pub fn create(request: &Request, shared: &Shared) -> Answer {
    let place = files::target(request, shared)?.join(files::new_name(request)?);
    guard_place(&place, shared)?;
    std::fs::File::create_new(&place).map_err(|e| explain(&e))?;
    let number = shared.found.lock().number(&place, false);
    Ok(format!("{{\"id\":{number},\"name\":{}}}", json(&name_of(&place))))
}

// --- saving

/// Whether the phone may send this much for this file.
pub fn room_for(request: &Request, path: &Path, shared: &Shared, is_text: bool) -> Result<u64, String> {
    may_change(shared)?;
    if is_copy(request) {
        guard_place(path, shared)?;
    } else {
        guard(path, shared)?;
    }
    if is_text {
        // UTF-16 and the old letters are longer on the way than in the file.
        Ok(2 * LARGEST_TEXT)
    } else if office(&name_of(path)).is_some() {
        Ok(LARGEST_OFFICE)
    } else {
        Err("Which file?".into())
    }
}

fn is_copy(request: &Request) -> bool {
    request.parameter("copy").is_some()
}

/// Write the whole file anew. `version` says which one the phone has seen;
/// another one is not overwritten unless the phone says `any`.
pub fn save(request: &Request, path: &Path, data: Vec<u8>, shared: &Shared, is_text: bool) -> Answer {
    let _one_by_one = shared.saving.lock();
    let seen = request.parameter("version").unwrap_or_default();
    if !is_copy(request) && seen != "any" && version(path)? != seen {
        return Err("It was changed on the computer meanwhile".into());
    }
    let (data, letters) = if is_text {
        let new = String::from_utf8(data).map_err(|_| "This is not a text file")?;
        let (old, letters) = read_text(path)?;
        let new = with_endings(&old, &new);
        // A letter that the old ones do not have.
        letters.write(&new).map_or_else(|| (new.into_bytes(), "UTF-8"), |data| (data, letters.name()))
    } else {
        if !data.starts_with(b"PK\x03\x04") {
            return Err("This is not a whole Office file".into());
        }
        (data, "")
    };
    if is_copy(request) {
        let name = name_of(path);
        let place = free_place(path.parent().ok_or("This folder does not exist")?, &name);
        write_new(&place, &data)?;
        let number = shared.found.lock().number(&place, false);
        return Ok(format!(
            "{{\"id\":{number},\"name\":{},\"version\":\"{}\",\"letters\":\"{letters}\"}}",
            json(&name_of(&place)),
            version(&place)?
        ));
    }
    let before = replace(path, &data, &shared.copies)?;
    Ok(format!(
        "{{\"version\":\"{}\",\"kept\":{},\"letters\":\"{letters}\"}}",
        version(path)?,
        before == Before::Kept
    ))
}

fn write_new(place: &Path, data: &[u8]) -> Result<(), String> {
    let mut file = std::fs::File::create_new(place).map_err(|e| explain(&e))?;
    let result = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    result.map_err(|e| {
        let _ = std::fs::remove_file(place);
        explain(&e)
    })
}

/// Either the old file or the whole new one is there, whatever happens.
fn replace(path: &Path, data: &[u8], copies: &Copies) -> Result<Before, String> {
    // Says at once when another program has it, or when it is write-protected.
    drop(std::fs::File::options().write(true).open(path).map_err(|e| explain(&e))?);
    let folder = path.parent().ok_or("This folder does not exist")?;
    let part = free_name(folder, &format!("~{}", name_of(path)), "part");
    write_new(&part, data)?;
    let before = copies.keep(path, |to| std::fs::copy(path, to).is_ok());
    os::replace(&part, path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        explain(&e)
    })?;
    Ok(before)
}

// --- databases

fn open(path: &Path, shared: &Shared) -> Result<Database, String> {
    Database::open(path, shared.copies.clone())
}

fn open_to_change(path: &Path, shared: &Shared) -> Result<Database, String> {
    may_change(shared)?;
    guard(path, shared)?;
    open(path, shared)
}

fn cell(cell: &Cell) -> String {
    match cell {
        Cell::Null => "null".into(),
        Cell::Number(n) => format!("{{\"n\":{}}}", json(n)),
        Cell::Text(text, false) => json(text),
        Cell::Text(text, true) => format!("{{\"t\":{}}}", json(text)),
        Cell::Blob(size) => format!("{{\"b\":{size}}}"),
    }
}

fn list<T>(items: &[T], one: impl Fn(&T) -> String) -> String {
    format!("[{}]", items.iter().map(one).collect::<Vec<_>>().join(","))
}

fn rows(rows: &[Row]) -> String {
    list(rows, |row| {
        let key = row.key.as_ref().map_or("null".into(), |k| format!("\"{}\"", k.to_text()));
        format!("[{key},{}]", list(&row.cells, cell))
    })
}

fn optional(number: Option<u64>) -> String {
    number.map_or("null".into(), |n| n.to_string())
}

pub fn tables(path: &Path, shared: &Shared) -> Answer {
    let db = open(path, shared)?;
    let tables = list(&db.tables()?, |t| {
        let columns = list(&t.columns, |c| {
            format!(
                "{{\"name\":{},\"kind\":{},\"key\":{},\"required\":{},\"default\":{},\"computed\":{}}}",
                json(&c.name),
                json(&c.kind),
                c.is_key,
                c.is_required,
                c.default.as_deref().map_or("null".into(), json),
                c.is_computed
            )
        });
        format!(
            "{{\"name\":{},\"view\":{},\"rows\":{},\"keys\":{},\"sql\":{},\"columns\":{columns}}}",
            json(&t.name),
            t.is_view,
            optional(t.rows),
            t.has_keys,
            json(&t.sql)
        )
    });
    let may = db.is_writable() && may_be_changed(path, shared);
    Ok(format!("{{\"change\":{may},\"tables\":{tables}}}"))
}

fn query(request: &Request) -> Result<Query, String> {
    let number = |name: &str| request.parameter(name).and_then(|n| n.parse::<usize>().ok());
    Ok(Query {
        table: request.parameter("table").ok_or("Which table?")?,
        search: request.parameter("q").unwrap_or_default(),
        within: number("in"),
        order: number("by").map(|column| (column, request.parameter("down").is_some())),
        from: number("from").unwrap_or(0) as u64,
        most: ROWS,
    })
}

pub fn page(request: &Request, path: &Path, shared: &Shared) -> Answer {
    let page = open(path, shared)?.page(&query(request)?)?;
    Ok(format!("{{\"total\":{},\"rows\":{}}}", optional(page.total), rows(&page.rows)))
}

/// Table, row and column.
fn spot(request: &Request) -> Result<(String, Key, usize), String> {
    let table = request.parameter("table").ok_or("Which table?")?;
    let key = request.parameter("key").and_then(|k| Key::from_text(&k)).ok_or("Which row?")?;
    let column = request.parameter("column").and_then(|c| c.parse().ok()).ok_or("Which column?")?;
    Ok((table, key, column))
}

/// A picture that the page may show; no SVG, which can contain a program.
fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return None,
    })
}

pub fn value(request: &Request, path: &Path, shared: &Shared) -> Answer {
    let (table, key, column) = spot(request)?;
    let (kind, text, size) = match open(path, shared)?.value(&table, &key, column)? {
        Value::Null => ("null", String::new(), 0),
        Value::Integer(n) => ("number", n.to_string(), 0),
        value @ Value::Real(_) => ("number", crate::sqlite::plain((&value).into()), 0),
        Value::Text(text) => ("text", text, 0),
        Value::Blob(bytes) => {
            (picture_type(&bytes).map_or("blob", |_| "picture"), String::new(), bytes.len())
        }
    };
    Ok(format!("{{\"kind\":\"{kind}\",\"text\":{},\"size\":{size}}}", json(&text)))
}

/// The bytes of one value, and their type when it is a picture.
pub fn bytes(
    request: &Request,
    path: &Path,
    shared: &Shared,
) -> Result<(Option<&'static str>, Vec<u8>), String> {
    let (table, key, column) = spot(request)?;
    match open(path, shared)?.value(&table, &key, column)? {
        Value::Blob(bytes) => Ok((picture_type(&bytes), bytes)),
        Value::Text(text) => Ok((None, text.into_bytes())),
        _ => Err("There is nothing in it".into()),
    }
}

/// Export into a file, which whoever calls this removes with its folder.
pub fn export(request: &Request, path: &Path, shared: &Shared) -> Result<PathBuf, String> {
    let db = open(path, shared)?;
    let format = match request.parameter("format").as_deref() {
        Some("csv") => Format::Csv,
        Some("json") => Format::Json,
        Some("sql") => Format::Sql,
        _ => return Err("Which format?".into()),
    };
    let query = request.parameter("table").map(|_| query(request)).transpose()?;
    let name = match &query {
        Some(query) => query.table.clone(),
        None => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
    };
    let folder = free_name(&shared.scans, "export", "");
    std::fs::create_dir_all(&folder).map_err(|e| explain(&e))?;
    let place = folder.join(crate::desk::safe_name(&format!("{name}.{}", format.extension())));
    let write = || {
        let file = std::fs::File::create(&place).map_err(|e| explain(&e))?;
        let mut out = std::io::BufWriter::new(file);
        match &query {
            Some(query) => db.export(query, format, &mut out)?,
            None => db.dump(&mut out)?,
        };
        out.flush().map_err(|e| explain(&e))
    };
    write().map(|()| place.clone()).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&folder);
    })
}

/// What is sent with a change may be this long.
pub const LONGEST_CHANGE: u64 = LARGEST_VALUE;

/// `set`, `insert`, `erase` or `run`.
pub fn change(what: &str, request: &Request, path: &Path, body: Vec<u8>, shared: &Shared) -> Answer {
    let text = String::from_utf8(body).map_err(|_| "This is not text")?;
    if what == "run" {
        let may = may_be_changed(path, shared);
        let outcome = open(path, shared)?.run(&text, may)?;
        return Ok(format!(
            "{{\"columns\":{},\"rows\":{},\"cut\":{},\"changed\":{}}}",
            list(&outcome.columns, |c| json(c)),
            rows(&outcome.rows),
            outcome.is_cut,
            optional(outcome.changed)
        ));
    }
    let db = open_to_change(path, shared)?;
    let before = match what {
        "set" => {
            let (table, key, column) = spot(request)?;
            let typed = if request.parameter("null").is_some() { Typed::Null } else { Typed::Text(text) };
            db.set(&table, &key, column, &typed)?
        }
        // `0=text&3`: the second one has no value.
        "insert" => {
            let values = text.split('&').filter(|v| !v.is_empty()).map(|pair| {
                let (column, typed) = match pair.split_once('=') {
                    Some((column, value)) => (column, Typed::Text(decode(value))),
                    None => (pair, Typed::Null),
                };
                column.parse().map(|column| (column, typed)).map_err(|_| "Which column?")
            });
            let values = values.collect::<Result<Vec<_>, _>>()?;
            db.insert(&request.parameter("table").ok_or("Which table?")?, &values)?
        }
        "erase" => {
            let keys: Option<Vec<Key>> = text.lines().map(Key::from_text).collect();
            let keys = keys.filter(|k| !k.is_empty()).ok_or("Which row?")?;
            db.delete(&request.parameter("table").ok_or("Which table?")?, &keys)?
        }
        _ => return Err("Which way?".into()),
    };
    Ok(format!("{{\"kept\":{}}}", before == Before::Kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_come_back_as_they_were() {
        let arabic = WINDOWS_1256.encode("مرحبا بالعالم, ok").0.into_owned();
        let german = WINDOWS_1252.encode("Größe für Öl").0.into_owned();
        let wide: Vec<u8> = "\u{feff}سطر\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        for (bytes, text, name) in [
            (b"plain".to_vec(), "plain", "UTF-8"),
            ("\u{feff}مع".into(), "مع", "UTF-8 BOM"),
            (arabic, "مرحبا بالعالم, ok", "windows-1256"),
            (german, "Größe für Öl", "windows-1252"),
            (wide, "سطر\n", "UTF-16 LE"),
        ] {
            let (read, letters) = read(&bytes).unwrap();
            assert_eq!((&*read, letters.name()), (text, name));
            assert_eq!(letters.write(&read).unwrap(), bytes);
        }
        assert_eq!(Letters::Old(WINDOWS_1252).write("مرحبا"), None);
        for binary in [&b"a\0b"[..], b"\xFF\xFEa", b"\xEF\xBB\xBF\xFF"] {
            assert!(read(binary).is_none(), "{binary:?}");
        }
    }

    #[test]
    fn lines_keep_their_endings() {
        assert_eq!(with_endings("a\r\nb\nc\r\n", "a\nb\nc\n"), "a\r\nb\nc\r\n");
        assert_eq!(with_endings("a\r\nb\nc\r\n", "a\nnew\nb\nc\n"), "a\r\nnew\r\nb\nc\r\n");
        assert_eq!(with_endings("a\nb\nc", "a\nc"), "a\nc");
        assert_eq!(with_endings("a\nb", "a\nb\n\n"), "a\nb\n\n");
        assert_eq!(with_endings("", "a\nb"), "a\r\nb");
        assert_eq!(with_endings("a\r\na\r\n", "a\n"), "a\r\n");
        assert_eq!(with_endings("one", ""), "");
    }
}
