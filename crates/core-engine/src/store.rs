//! Local SQLite storage: clipboard history, snippets and file usage.

use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Result, params};

use crate::rank::fold;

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
/// Searches that are remembered.
const MOST_SEARCHES: i64 = 50;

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
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// FNV-1a: stable between versions, unlike the standard library's hasher.
fn hash(text: &str) -> i64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
        as i64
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
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut db: Connection) -> Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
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
        Ok(Self { db })
    }

    /// Record a copied text. Repeats move the existing clip to the top.
    pub fn add_clip(&self, text: &str, max_items: usize) -> Result<Option<i64>> {
        let text = plain_text(text);
        if text.trim().is_empty() {
            return Ok(None);
        }
        let hash = hash(&text);
        let existing = self
            .db
            .query_row("SELECT id FROM clips WHERE hash = ?1 AND text = ?2", params![hash, text], |r| {
                r.get(0)
            })
            .optional()?;
        let id = if let Some(id) = existing {
            self.touch_clip(id)?;
            id
        } else {
            self.db.execute(
                "INSERT INTO clips (text, hash, last_used) VALUES (?1, ?2, ?3)",
                params![text, hash, now_ms()],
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
            "SELECT id, text, pinned, last_used FROM clips ORDER BY pinned DESC, last_used DESC, id DESC",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Clip { id: r.get(0)?, text: r.get(1)?, pinned: r.get(2)?, last_used: r.get(3)? })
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
        self.db.execute(
            "INSERT INTO snippets (name, body) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET body = excluded.body, name = excluded.name",
            [name, body],
        )?;
        Ok(())
    }

    pub fn delete_snippet(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM snippets WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn snippets(&self, query: &str, limit: usize) -> Result<Vec<Snippet>> {
        let words = words(query);
        let mut statement = self.db.prepare_cached("SELECT id, name, body FROM snippets ORDER BY name")?;
        let rows =
            statement.query_map([], |r| Ok(Snippet { id: r.get(0)?, name: r.get(1)?, body: r.get(2)? }))?;
        let mut found: Vec<Snippet> = rows
            .filter(|s| s.as_ref().map_or(true, |s| matches(&words, &format!("{} {}", s.name, s.body))))
            .collect::<Result<_>>()?;
        // Name matches before body matches.
        found.sort_by_key(|s| !matches(&words, &s.name));
        found.truncate(limit);
        Ok(found)
    }

    /// Remember a search that led to something.
    pub fn record_search(&self, text: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO searches (text, last_used) VALUES (?1, ?2)
             ON CONFLICT(text) DO UPDATE SET text = excluded.text, last_used = excluded.last_used",
            params![text, now_ms()],
        )?;
        self.db.execute(
            "DELETE FROM searches WHERE text NOT IN
             (SELECT text FROM searches ORDER BY last_used DESC LIMIT ?1)",
            [MOST_SEARCHES],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn searches(&self, limit: usize) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT text FROM searches ORDER BY last_used DESC LIMIT ?1")?
            .query_map([limit as i64], |r| r.get(0))?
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
        assert_eq!(version, SCHEMA.len() as i64);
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

    #[test]
    fn older_databases_are_upgraded() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db.execute("INSERT INTO snippets (name, body) VALUES ('a', 'b')", []).unwrap();
        let store = Store::init(db).unwrap();
        store.record_search("x").unwrap();
        assert_eq!((store.snippets("", 9).unwrap().len(), store.searches(9).unwrap().len()), (1, 1));
    }
}
