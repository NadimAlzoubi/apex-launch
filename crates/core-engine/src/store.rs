//! Local SQLite storage: clipboard history, snippets, searches and file usage.
//!
//! What the user copied, wrote or searched for is encrypted, with a key that
//! Windows opens only for this user. See [`crate::seal`].

use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Error, Result, Row, Transaction, params};

use crate::rank::fold;
use crate::seal::Seal;

/// One step per version; a database gets the ones it does not have yet.
const SCHEMA: [&str; 2] = [
    "
CREATE TABLE clips (
    id        INTEGER PRIMARY KEY,
    text      TEXT    NOT NULL,
    hash      INTEGER NOT NULL,
    pinned    INTEGER NOT NULL DEFAULT 0,
    last_used INTEGER NOT NULL
);
CREATE INDEX clips_hash   ON clips(hash);
CREATE INDEX clips_recent ON clips(pinned DESC, last_used DESC);
CREATE TABLE snippets (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    body TEXT NOT NULL
);
CREATE TABLE usage (
    target    TEXT    PRIMARY KEY,
    count     INTEGER NOT NULL,
    last_used INTEGER NOT NULL
) WITHOUT ROWID;
",
    "
CREATE TABLE searches (
    text      TEXT    PRIMARY KEY COLLATE NOCASE,
    last_used INTEGER NOT NULL
) WITHOUT ROWID;
",
];
/// The version whose texts are encrypted. Needs the key, so it is no SQL above.
const ENCRYPTED: i64 = 3;
const ENCRYPTED_SCHEMA: &str = "
CREATE TABLE lock (key BLOB NOT NULL);
ALTER TABLE clips    RENAME TO old_clips;
ALTER TABLE snippets RENAME TO old_snippets;
ALTER TABLE searches RENAME TO old_searches;
DROP INDEX clips_hash;
DROP INDEX clips_recent;
CREATE TABLE clips (
    id        INTEGER PRIMARY KEY,
    sealed    BLOB    NOT NULL,
    mark      INTEGER NOT NULL,
    pinned    INTEGER NOT NULL DEFAULT 0,
    last_used INTEGER NOT NULL
);
CREATE INDEX clips_mark   ON clips(mark);
CREATE INDEX clips_recent ON clips(pinned DESC, last_used DESC);
CREATE TABLE snippets (
    id   INTEGER PRIMARY KEY,
    name BLOB NOT NULL,
    body BLOB NOT NULL
);
CREATE TABLE searches (
    mark      INTEGER PRIMARY KEY,
    sealed    BLOB    NOT NULL,
    last_used INTEGER NOT NULL
);
";
/// Searches that are remembered.
const MOST_SEARCHES: i64 = 50;
const LOST_KEY: &str = "Windows does not open the key of the history any more";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub id: i64,
    pub text: String,
    pub pinned: bool,
    pub last_used: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub id: i64,
    pub name: String,
    pub body: String,
}

pub struct Store {
    db: Connection,
    seal: Seal,
}

fn failed(why: &str) -> Error {
    Error::InvalidParameterName(why.into())
}

fn close(seal: &Seal, text: &str) -> Result<Vec<u8>> {
    seal.close(text.as_bytes()).ok_or_else(|| failed("Windows cannot encrypt"))
}

/// The text in this column; one that was damaged is empty.
fn text(seal: &Seal, row: &Row, column: usize) -> Result<String> {
    let bytes = seal.open(row.get_ref(column)?.as_blob()?).unwrap_or_default();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The same for `One` and `ONE`.
fn search_mark(seal: &Seal, text: &str) -> i64 {
    seal.mark(&text.to_ascii_lowercase())
}

fn encrypt(tx: &Transaction, seal: &Seal, key: &[u8]) -> Result<()> {
    tx.execute_batch(ENCRYPTED_SCHEMA)?;
    tx.execute("INSERT INTO lock (key) VALUES (?1)", [key])?;
    let mut clips = tx.prepare("SELECT id, text, pinned, last_used FROM old_clips")?;
    let mut rows = clips.query([])?;
    while let Some(row) = rows.next()? {
        let (id, pinned, used): (i64, bool, i64) = (row.get(0)?, row.get(2)?, row.get(3)?);
        let text: String = row.get(1)?;
        tx.execute(
            "INSERT INTO clips (id, sealed, mark, pinned, last_used) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, close(seal, &text)?, seal.mark(&text), pinned, used],
        )?;
    }
    let mut snippets = tx.prepare("SELECT id, name, body FROM old_snippets")?;
    let mut rows = snippets.query([])?;
    while let Some(row) = rows.next()? {
        let (id, name, body): (i64, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        tx.execute(
            "INSERT INTO snippets (id, name, body) VALUES (?1, ?2, ?3)",
            params![id, close(seal, &name)?, close(seal, &body)?],
        )?;
    }
    let mut searches = tx.prepare("SELECT text, last_used FROM old_searches")?;
    let mut rows = searches.query([])?;
    while let Some(row) = rows.next()? {
        let (text, used): (String, i64) = (row.get(0)?, row.get(1)?);
        tx.execute(
            "INSERT OR REPLACE INTO searches (mark, sealed, last_used) VALUES (?1, ?2, ?3)",
            params![search_mark(seal, &text), close(seal, &text)?, used],
        )?;
    }
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Case- and Arabic-variant-insensitive "contains every word".
fn matches(words: &[String], haystack: &str) -> bool {
    let haystack = fold(haystack).to_lowercase();
    words.iter().all(|w| haystack.contains(w.as_str()))
}

fn words(query: &str) -> Vec<String> {
    fold(query).to_lowercase().split_whitespace().map(str::to_owned).collect()
}

/// Text that is safe to paste anywhere: consistent newlines, and none of the
/// invisible characters that web pages and Office documents leave behind.
/// Joiners (ZWJ/ZWNJ) stay because Arabic, Persian and emoji depend on them.
pub fn plain_text(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    unified
        .chars()
        .filter(|c| !matches!(c, '\0' | '\u{FEFF}' | '\u{200B}' | '\u{00AD}' | '\u{FFFC}'))
        .map(|c| if matches!(c, '\u{00A0}' | '\u{202F}') { ' ' } else { c })
        .collect()
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            // If this fails, opening the database reports the real error.
            let _ = std::fs::create_dir_all(parent);
        }
        Self::init(Connection::open(path)?, true)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, false)
    }

    /// The same, but when Windows no longer opens the key of this file, it is
    /// put aside under another name, and a new one begins. True if so.
    pub fn open_or_begin(path: &Path) -> Result<(Self, bool)> {
        match Self::open(path) {
            Err(Error::InvalidParameterName(why)) if why == LOST_KEY => {
                let aside = (1..).map(|n| path.with_extension(format!("unreadable-{n}.db")));
                let aside = aside.into_iter().find(|p| !p.exists()).unwrap_or_default();
                std::fs::rename(path, aside).map_err(|e| failed(&e.to_string()))?;
                Ok((Self::open(path)?, true))
            }
            result => result.map(|store| (store, false)),
        }
    }

    fn init(mut db: Connection, is_kept: bool) -> Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        // What is deleted is overwritten, not only forgotten.
        db.query_row("PRAGMA secure_delete = ON", [], |_| Ok(()))?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // Overwrite deleted clips on disk instead of leaving them recoverable.
        db.pragma_update(None, "secure_delete", "ON")?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        for (step, sql) in (1i64..).zip(SCHEMA).filter(|(step, _)| *step > version) {
            let tx = db.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", step)?;
            tx.commit()?;
        }
        if version >= ENCRYPTED {
            let key: Vec<u8> = db.query_row("SELECT key FROM lock", [], |r| r.get(0))?;
            let seal = Seal::load(&key).ok_or_else(|| failed(LOST_KEY))?;
            return Ok(Self { db, seal });
        }
        let seal = Seal::new().map_err(|e| failed(&e))?;
        let key = if is_kept { seal.save() } else { Some(Vec::new()) };
        let key = key.ok_or_else(|| failed("Windows cannot protect the key"))?;
        let tx = db.transaction()?;
        encrypt(&tx, &seal, &key)?;
        tx.execute_batch("DROP TABLE old_clips; DROP TABLE old_snippets; DROP TABLE old_searches;")?;
        tx.pragma_update(None, "user_version", ENCRYPTED)?;
        tx.commit()?;
        // Write the file anew and empty the log: nothing readable stays behind.
        db.execute_batch("VACUUM")?;
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(Self { db, seal })
    }

    /// Record a copied text. Repeats move the existing clip to the top.
    pub fn add_clip(&self, text: &str, max_items: usize) -> Result<Option<i64>> {
        let text = plain_text(text);
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mark = self.seal.mark(&text);
        let existing = self
            .db
            .prepare_cached("SELECT id, sealed FROM clips WHERE mark = ?1")?
            .query_map([mark], |r| Ok((r.get(0)?, self::text(&self.seal, r, 1)?)))?
            .find_map(|clip: Result<(i64, String)>| clip.ok().filter(|c| c.1 == text))
            .map(|clip| clip.0);
        let id = if let Some(id) = existing {
            self.touch_clip(id)?;
            id
        } else {
            self.db.execute(
                "INSERT INTO clips (sealed, mark, last_used) VALUES (?1, ?2, ?3)",
                params![close(&self.seal, &text)?, mark, now_ms()],
            )?;
            self.db.last_insert_rowid()
        };
        self.db.execute(
            "DELETE FROM clips WHERE pinned = 0 AND id NOT IN
             (SELECT id FROM clips WHERE pinned = 0 ORDER BY last_used DESC, id DESC LIMIT ?1)",
            [max_items as i64],
        )?;
        Ok(Some(id))
    }

    pub fn touch_clip(&self, id: i64) -> Result<()> {
        self.db.execute("UPDATE clips SET last_used = ?2 WHERE id = ?1", [id, now_ms()])?;
        Ok(())
    }

    /// Pinned clips first, then most recent.
    pub fn clips(&self, query: &str, limit: usize) -> Result<Vec<Clip>> {
        let words = words(query);
        let mut statement = self.db.prepare_cached(
            "SELECT id, sealed, pinned, last_used FROM clips ORDER BY pinned DESC, last_used DESC, id DESC",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Clip { id: r.get(0)?, text: text(&self.seal, r, 1)?, pinned: r.get(2)?, last_used: r.get(3)? })
        })?;
        rows.filter(|clip| clip.as_ref().map_or(true, |c| matches(&words, &c.text))).take(limit).collect()
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> Result<()> {
        self.db.execute("UPDATE clips SET pinned = ?2 WHERE id = ?1", params![id, pinned])?;
        Ok(())
    }

    pub fn delete_clip(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Delete everything that is not pinned; returns how many went.
    pub fn clear_clips(&self) -> Result<usize> {
        let deleted = self.db.execute("DELETE FROM clips WHERE pinned = 0", [])?;
        // Flush the write-ahead log too, so cleared text does not linger there.
        self.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(deleted)
    }

    /// Create a snippet, or replace the one with the same name.
    pub fn save_snippet(&self, name: &str, body: &str) -> Result<()> {
        let id = self.all_snippets()?.into_iter().find(|s| s.name.eq_ignore_ascii_case(name)).map(|s| s.id);
        self.db.execute(
            "INSERT OR REPLACE INTO snippets (id, name, body) VALUES (?1, ?2, ?3)",
            params![id, close(&self.seal, name)?, close(&self.seal, body)?],
        )?;
        Ok(())
    }

    pub fn delete_snippet(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM snippets WHERE id = ?1", [id])?;
        Ok(())
    }

    fn all_snippets(&self) -> Result<Vec<Snippet>> {
        let mut statement = self.db.prepare_cached("SELECT id, name, body FROM snippets")?;
        let rows = statement.query_map([], |r| {
            Ok(Snippet { id: r.get(0)?, name: text(&self.seal, r, 1)?, body: text(&self.seal, r, 2)? })
        })?;
        rows.collect()
    }

    pub fn snippets(&self, query: &str, limit: usize) -> Result<Vec<Snippet>> {
        let words = words(query);
        let mut found = self.all_snippets()?;
        found.retain(|s| matches(&words, &format!("{} {}", s.name, s.body)));
        // Name matches before body matches.
        found.sort_by_cached_key(|s| (!matches(&words, &s.name), s.name.clone()));
        found.truncate(limit);
        Ok(found)
    }

    /// Remember a search that led to something.
    pub fn record_search(&self, text: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO searches (mark, sealed, last_used) VALUES (?1, ?2, ?3)",
            params![search_mark(&self.seal, text), close(&self.seal, text)?, now_ms()],
        )?;
        self.db.execute(
            "DELETE FROM searches WHERE mark NOT IN
             (SELECT mark FROM searches ORDER BY last_used DESC LIMIT ?1)",
            [MOST_SEARCHES],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn searches(&self, limit: usize) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT sealed FROM searches ORDER BY last_used DESC LIMIT ?1")?
            .query_map([limit as i64], |r| text(&self.seal, r, 0))?
            .collect()
    }

    pub fn clear_searches(&self) -> Result<()> {
        self.db.execute("DELETE FROM searches", [])?;
        self.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
    }

    pub fn record_use(&self, target: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO usage (target, count, last_used) VALUES (?1, 1, ?2)
             ON CONFLICT(target) DO UPDATE SET count = count + 1, last_used = excluded.last_used",
            params![target, now_ms()],
        )?;
        Ok(())
    }

    pub fn forget_use(&self, target: &str) -> Result<()> {
        self.db.execute("DELETE FROM usage WHERE target = ?1", [target])?;
        Ok(())
    }

    pub fn clear_use(&self) -> Result<()> {
        self.db.execute("DELETE FROM usage", [])?;
        self.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
    }

    /// Most recently opened targets, newest first.
    pub fn recent(&self, limit: usize) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT target FROM usage ORDER BY last_used DESC LIMIT ?1")?
            .query_map([limit as i64], |r| r.get(0))?
            .collect()
    }

    /// Ranking boost (0-60) per target: frequent and recent use scores higher.
    pub fn boosts(&self) -> Result<HashMap<String, u32>> {
        let now = now_ms();
        self.db
            .prepare_cached("SELECT target, count, last_used FROM usage ORDER BY last_used DESC LIMIT 1000")?
            .query_map([], |r| {
                let (count, last_used): (i64, i64) = (r.get(1)?, r.get(2)?);
                let days = (now - last_used).max(0) / 86_400_000;
                let recency = match days {
                    0 => 30,
                    1..=7 => 20,
                    8..=30 => 10,
                    _ => 0,
                };
                Ok((r.get(0)?, recency + (count.clamp(0, 10) as u32) * 3))
            })?
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(store: &Store, query: &str) -> Vec<String> {
        store.clips(query, 100).unwrap().into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn schema_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/rustydash.db");
        Store::open(&path).unwrap().add_clip("kept", 10).unwrap();
        let store = Store::open(&path).unwrap();
        assert_eq!(texts(&store, ""), ["kept"]);
        let version: i64 = store.db.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, ENCRYPTED);
    }

    #[test]
    fn repeats_move_to_the_top_without_duplicating() {
        let store = Store::in_memory().unwrap();
        let first = store.add_clip("one", 10).unwrap();
        store.add_clip("two", 10).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        assert_eq!(store.add_clip("one", 10).unwrap(), first);
        assert_eq!(texts(&store, ""), ["one", "two"]);
        assert_eq!(store.add_clip(" \n ", 10).unwrap(), None);
    }

    #[test]
    fn pruning_and_clearing_keep_pinned_clips() {
        let store = Store::in_memory().unwrap();
        let pinned = store.add_clip("pinned", 2).unwrap().unwrap();
        store.set_pinned(pinned, true).unwrap();
        for text in ["a", "b", "c"] {
            store.add_clip(text, 2).unwrap();
        }
        assert_eq!(texts(&store, ""), ["pinned", "c", "b"]);
        assert_eq!(store.clear_clips().unwrap(), 2);
        assert_eq!(texts(&store, ""), ["pinned"]);
        store.delete_clip(pinned).unwrap();
        assert!(texts(&store, "").is_empty());
    }

    #[test]
    fn search_ignores_case_and_arabic_variants() {
        let store = Store::in_memory().unwrap();
        store.add_clip("Hello World 100%", 10).unwrap();
        store.add_clip("أهلا وسهلا", 10).unwrap();
        assert_eq!(texts(&store, "world hello"), ["Hello World 100%"]);
        assert_eq!(texts(&store, "%"), ["Hello World 100%"]);
        assert_eq!(texts(&store, "اهلا"), ["أهلا وسهلا"]);
    }

    #[test]
    fn plain_text_strips_invisible_formatting() {
        assert_eq!(plain_text("a\u{00A0}b\u{200B}c\r\nd\re\0"), "a bc\nd\ne");
        assert_eq!(plain_text("می\u{200C}خواهم"), "می\u{200C}خواهم");
    }

    #[test]
    fn snippets_upsert_and_rank_names_first() {
        let store = Store::in_memory().unwrap();
        store.save_snippet("address", "sig street 1").unwrap();
        store.save_snippet("sig", "old").unwrap();
        store.save_snippet("SIG", "new").unwrap();
        let found = store.snippets("sig", 10).unwrap();
        assert_eq!(found.iter().map(|s| s.body.as_str()).collect::<Vec<_>>(), ["new", "sig street 1"]);
        store.delete_snippet(found[0].id).unwrap();
        assert_eq!(store.snippets("", 10).unwrap().len(), 1);
    }

    #[test]
    fn usage_boosts_and_recents() {
        let store = Store::in_memory().unwrap();
        store.record_use("a").unwrap();
        for _ in 0..20 {
            store.record_use("b").unwrap();
        }
        let boosts = store.boosts().unwrap();
        assert_eq!((boosts["a"], boosts["b"]), (33, 60));
        store.forget_use("a").unwrap();
        assert_eq!(store.recent(5).unwrap(), ["b"]);
        store.clear_use().unwrap();
        assert!(store.recent(5).unwrap().is_empty() && store.boosts().unwrap().is_empty());
    }

    #[test]
    fn searches_are_remembered_once_and_can_be_cleared() {
        let store = Store::in_memory().unwrap();
        for text in ["one", "ملف", "ONE"] {
            store.record_search(text).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        assert_eq!(store.searches(9).unwrap(), ["ONE", "ملف"]);
        for n in 0..60 {
            store.record_search(&format!("n{n}")).unwrap();
        }
        assert_eq!(store.searches(99).unwrap().len(), 50);
        store.clear_searches().unwrap();
        assert!(store.searches(9).unwrap().is_empty());
    }

    /// Everything that is on the disk, whatever file it is in.
    fn on_disk(folder: &Path) -> Vec<u8> {
        let files = std::fs::read_dir(folder).unwrap().flatten();
        files.flat_map(|f| std::fs::read(f.path()).unwrap()).collect()
    }

    fn holds(data: &[u8], text: &str) -> bool {
        data.windows(text.len()).any(|w| w.eq_ignore_ascii_case(text.as_bytes()))
    }

    #[test]
    fn nothing_readable_is_left_on_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rustydash.db");
        let long = "SECRET-long ".repeat(2000);
        {
            // As the versions before wrote it.
            let db = Connection::open(&path).unwrap();
            db.pragma_update(None, "journal_mode", "WAL").unwrap();
            for (step, sql) in (1..).zip(SCHEMA) {
                db.execute_batch(sql).unwrap();
                db.pragma_update(None, "user_version", step).unwrap();
            }
            let add = "INSERT INTO clips (text, hash, pinned, last_used) VALUES (?1, 1, ?2, ?3)";
            db.execute(add, params!["SECRET-clip", true, 5]).unwrap();
            db.execute(add, params![long, false, 7]).unwrap();
            db.execute("INSERT INTO snippets (name, body) VALUES ('SECRET-name', 'SECRET-body')", [])
                .unwrap();
            db.execute("INSERT INTO searches VALUES ('SECRET-search', 9)", []).unwrap();
            db.execute("INSERT INTO usage VALUES ('C:\\\\kept', 3, 9)", []).unwrap();
        }
        assert!(holds(&on_disk(dir.path()), "secret-"));
        for _ in 0..2 {
            let (store, is_new) = Store::open_or_begin(&path).unwrap();
            assert!(!is_new && !holds(&on_disk(dir.path()), "secret-"));
            let clips = store.clips("", 9).unwrap();
            assert_eq!((&*clips[0].text, clips[0].pinned, clips[0].last_used), ("SECRET-clip", true, 5));
            assert_eq!(clips[1].text, long);
            assert_eq!(store.snippets("name", 9).unwrap()[0].body, "SECRET-body");
            assert_eq!(
                (store.searches(9).unwrap(), store.recent(9).unwrap().len()),
                (vec!["SECRET-search".into()], 1)
            );
        }
        let store = Store::open(&path).unwrap();
        store.add_clip("SECRET-clip", 9).unwrap();
        store.add_clip("SECRET-new", 9).unwrap();
        store.save_snippet("SECRET-NAME", "SECRET-other").unwrap();
        store.record_search("SECRET-SEARCH").unwrap();
        assert_eq!((store.clips("", 9).unwrap().len(), store.snippets("", 9).unwrap().len()), (3, 1));
        assert_eq!(store.searches(9).unwrap(), ["SECRET-SEARCH"]);
        assert!(!holds(&on_disk(dir.path()), "secret-"));

        // As if it came from another PC: nothing is thrown away.
        store.db.execute("UPDATE lock SET key = x'0102'", []).unwrap();
        drop(store);
        let (store, is_new) = Store::open_or_begin(&path).unwrap();
        assert!(is_new && store.clips("", 9).unwrap().is_empty());
        assert!(dir.path().join("rustydash.unreadable-1.db").is_file());
    }

    #[test]
    fn older_databases_are_upgraded() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db.execute("INSERT INTO snippets (name, body) VALUES ('a', 'b')", []).unwrap();
        let store = Store::init(db, false).unwrap();
        store.record_search("x").unwrap();
        assert_eq!((store.snippets("", 9).unwrap().len(), store.searches(9).unwrap().len()), (1, 1));
    }
}
