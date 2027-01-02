use super::*;

const SCHEMA: &str = "
CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT NOT NULL, age INT, photo BLOB, extra,
    twice INT GENERATED ALWAYS AS (age * 2) VIRTUAL);
CREATE TABLE \"odd \"\"name\" (rowid TEXT, \"a b\" REAL);
CREATE TABLE pairs (a TEXT, b INT, note TEXT, PRIMARY KEY (a, b)) WITHOUT ROWID;
CREATE TABLE books (id INTEGER PRIMARY KEY, owner INT REFERENCES people(id));
CREATE INDEX by_age ON people(age);
CREATE VIEW grown AS SELECT name FROM people WHERE age > 17;
CREATE VIRTUAL TABLE words USING fts5(body);
INSERT INTO people (name, age, photo, extra) VALUES
    ('Sara, \"S\"', 30, x'89504e47', 5), ('عمر', 12, NULL, 'x'), ('100%', NULL, NULL, 1.5);
INSERT INTO \"odd \"\"name\" VALUES ('r', 2), ('s', 2.25);
INSERT INTO pairs VALUES ('k', 1, 'one'), ('k', 2, 'two');
INSERT INTO books VALUES (1, 1);
INSERT INTO words VALUES ('hello world');
";

fn with(sql: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.bin");
    Connection::open(&path).unwrap().execute_batch(sql).unwrap();
    (dir, path)
}

fn open(path: &Path) -> Database {
    Database::open(path, Arc::default()).unwrap()
}

fn all(table: &str) -> Query {
    Query { table: table.into(), most: 50, ..Query::default() }
}

fn texts(page: &Page, column: usize) -> Vec<String> {
    let text = |cell: &Cell| match cell {
        Cell::Null => "NULL".into(),
        Cell::Number(t) | Cell::Text(t, _) => t.clone(),
        Cell::Blob(n) => format!("{n} bytes"),
    };
    page.rows.iter().map(|r| text(&r.cells[column])).collect()
}

#[test]
fn what_is_in_it() {
    let (_dir, path) = with(SCHEMA);
    assert!(is_database(&path) && has_name("a.SQLite3") && !has_name("a.txt"));
    let db = open(&path);
    let tables = db.tables().unwrap();
    let names: Vec<_> = tables.iter().map(|t| &*t.name).collect();
    assert_eq!(names, ["books", "odd \"name", "pairs", "people", "words", "grown"]);
    let people = &tables[3];
    assert!(people.rows == Some(3) && people.has_keys && people.sql.contains("CREATE INDEX by_age"));
    assert!(people.columns[0].is_key && people.columns[1].is_required && people.columns[5].is_computed);
    assert!(tables[5].is_view && !tables[5].has_keys && tables[5].rows.is_none());

    let page = db.page(&all("people")).unwrap();
    assert_eq!(texts(&page, 1), ["Sara, \"S\"", "عمر", "100%"]);
    assert_eq!(texts(&page, 3), ["4 bytes", "NULL", "NULL"]);
    assert_eq!(texts(&page, 4), ["5", "x", "1.5"]);
    assert_eq!(page.total, Some(3));
    let down = Query { order: Some((2, true)), ..all("people") };
    assert_eq!(texts(&db.page(&down).unwrap(), 2), ["30", "12", "NULL"]);
    for (text, within, count) in [("%", None, 1), ("sara", None, 1), ("عم", Some(1), 1), ("12", Some(1), 0)]
    {
        let query = Query { search: text.into(), within, ..all("people") };
        assert_eq!(db.page(&query).unwrap().total, Some(count), "{text}");
    }
    let second = Query { from: 1, most: 1, ..all("people") };
    let page = db.page(&second).unwrap();
    assert!(page.total == Some(3) && texts(&page, 1) == ["عمر"]);
    assert_eq!(texts(&db.page(&all("grown")).unwrap(), 0), ["Sara, \"S\""]);
    assert_eq!(texts(&db.page(&all("odd \"name")).unwrap(), 1), ["2.0", "2.25"]);
    assert!(db.page(&all("nothing")).is_err());
}

#[test]
fn changes_to_rows() {
    let (dir, path) = with(SCHEMA);
    let db = open(&path);
    let key = |table: &str, at: usize| db.page(&all(table)).unwrap().rows[at].key.clone().unwrap();
    let text = |t: &str| Typed::Text(t.into());
    let omar = key("people", 1);
    assert_eq!(Key::from_text(&omar.to_text()), Some(omar.clone()));
    db.set("people", &omar, 1, &text("Omar's")).unwrap();
    db.set("people", &omar, 2, &text("13")).unwrap();
    db.set("people", &omar, 4, &text("7")).unwrap();
    assert_eq!(db.value("people", &omar, 2), Ok(Value::Integer(13)));
    assert_eq!(db.value("people", &omar, 4), Ok(Value::Integer(7)));
    db.set("people", &omar, 4, &text("007")).unwrap();
    assert_eq!(db.value("people", &omar, 4), Ok(Value::Text("007".into())));
    db.set("people", &omar, 2, &Typed::Null).unwrap();
    assert_eq!(db.value("people", &omar, 2), Ok(Value::Null));
    assert!(db.set("people", &omar, 5, &text("1")).unwrap_err().contains("computed"));
    assert!(db.set("people", &omar, 1, &Typed::Null).unwrap_err().contains("NOT NULL"));

    // Without a row number, and with two columns as the key.
    let pair = key("pairs", 1);
    assert_eq!(Key::from_text(&pair.to_text()), Some(pair.clone()));
    db.set("pairs", &pair, 2, &text("2nd")).unwrap();
    assert_eq!(texts(&db.page(&all("pairs")).unwrap(), 2), ["one", "2nd"]);
    // A column that is called rowid is not the row number.
    db.set("odd \"name", &key("odd \"name", 1), 1, &text("3")).unwrap();
    assert_eq!(texts(&db.page(&all("odd \"name")).unwrap(), 1), ["2.0", "3.0"]);

    db.insert("people", &[(1, text("New")), (2, text("40"))]).unwrap();
    db.insert("pairs", &[(0, text("z")), (1, text("9"))]).unwrap();
    assert_eq!(texts(&db.page(&all("people")).unwrap(), 1).last().unwrap(), "New");
    // Somebody still owns a book: nobody is deleted.
    let keys = [omar.clone(), key("people", 0)];
    assert!(db.delete("people", &keys).unwrap_err().contains("FOREIGN KEY"));
    assert_eq!(db.page(&all("people")).unwrap().total, Some(4));
    db.delete("people", std::slice::from_ref(&omar)).unwrap();
    assert!(db.set("people", &omar, 1, &text("x")).unwrap_err().contains("does not exist"));

    // One copy, from before the first change.
    let copies: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.path()).collect();
    let old: Vec<_> = copies.iter().filter(|p| p.to_string_lossy().contains("(before ")).collect();
    assert_eq!(old.len(), 1);
    assert_eq!(texts(&open(old[0]).page(&all("people")).unwrap(), 1)[1], "عمر");
}

#[test]
fn statements() {
    let (dir, path) = with(SCHEMA);
    let mut db = open(&path);
    let found = db.run("SELECT 1 AS n; SELECT name, photo FROM people ORDER BY id", false).unwrap();
    assert!(found.columns == ["name", "photo"] && found.rows.len() == 3 && found.changed.is_none());
    assert_eq!(found.rows[0].cells[1], Cell::Blob(4));
    assert!(db.run("DELETE FROM books", false).unwrap_err().contains("switched off"));
    assert_eq!(db.run("UPDATE people SET age = 1; DELETE FROM books", true).unwrap().changed, Some(4));
    // All of it or nothing.
    assert!(db.run("DELETE FROM pairs; SELECT nonsense", true).is_err());
    assert_eq!(db.page(&all("pairs")).unwrap().total, Some(2));
    assert!(db.run("BEGIN; DELETE FROM pairs", true).unwrap_err().contains("left open"));
    assert_eq!(db.page(&all("pairs")).unwrap().total, Some(2));
    assert!(db.run("  ; ", true).is_err());
    db.run("VACUUM;", true).unwrap();

    // Nothing leads to other files.
    let other = dir.path().join("other.db");
    let attach = format!("ATTACH '{}' AS x", other.display());
    let into = format!("VACUUM INTO '{}'", other.display());
    for bad in [&*attach, &into, "PRAGMA temp_store_directory = 'C:\\'", "SELECT load_extension('x')"] {
        assert!(db.run(bad, true).is_err(), "{bad}");
    }
    assert!(!other.exists());
    let stop = db.stopper();
    let endless = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n";
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        stop.stop();
    });
    assert!(db.run(endless, false).unwrap_err().contains("Stopped"));
}

#[test]
fn files_from_it() {
    let (dir, path) = with(SCHEMA);
    let db = open(&path);
    let export = |query: &Query, format| {
        let mut out = Vec::new();
        db.export(query, format, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    let csv = export(&all("people"), Format::Csv);
    assert!(
        csv.starts_with(
            "\u{feff}id,name,age,photo,extra,twice\r\n1,\"Sara, \"\"S\"\"\",30,89504e47,5,60\r\n"
        )
    );
    let one = Query { search: "عمر".into(), ..all("people") };
    assert_eq!(
        export(&one, Format::Json),
        "[\n{\"id\":2,\"name\":\"عمر\",\"age\":12,\"photo\":null,\"extra\":\"x\",\"twice\":24}\n]\n"
    );
    let mut dump = Vec::new();
    db.dump(&mut dump).unwrap();
    let copy = dir.path().join("copy.db");
    Connection::open(&copy).unwrap().execute_batch(&String::from_utf8(dump).unwrap()).unwrap();
    let copy = open(&copy);
    for table in ["people", "pairs", "odd \"name", "grown", "words"] {
        assert_eq!(copy.page(&all(table)).unwrap(), db.page(&all(table)).unwrap(), "{table}");
    }
}

#[test]
fn what_cannot_be_opened_or_changed() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("a.db");
    std::fs::write(&text, "hello, this is only text and no database").unwrap();
    assert!(Database::open(&text, Arc::default()).is_err_and(|e| e.contains("no SQLite database")));
    let (_dir, path) = with(SCHEMA);
    let mut facts = std::fs::metadata(&path).unwrap().permissions();
    facts.set_readonly(true);
    std::fs::set_permissions(&path, facts.clone()).unwrap();
    let mut db = open(&path);
    assert!(!db.is_writable() && db.page(&all("people")).unwrap().rows.len() == 3);
    assert!(db.insert("people", &[]).unwrap_err().contains("only be read"));
    assert!(db.run("DELETE FROM books", true).unwrap_err().contains("only be read"));
    drop(db);
    #[allow(clippy::permissions_set_readonly_false, reason = "a test file on Windows")]
    facts.set_readonly(false);
    std::fs::set_permissions(&path, facts).unwrap();
    // Somebody else is writing.
    let other = Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE; DELETE FROM books").unwrap();
    let db = open(&path);
    assert!(db.insert("people", &[(1, Typed::Text("x".into()))]).unwrap_err().contains("Another program"));
}

#[test]
fn long_values_are_cut_in_lists() {
    let (_dir, path) = with("CREATE TABLE t (a TEXT, b BLOB)");
    let long = "ب".repeat(1000);
    Connection::open(&path)
        .unwrap()
        .execute("INSERT INTO t VALUES (?1, zeroblob(5000000))", [&long])
        .unwrap();
    let db = open(&path);
    let page = db.page(&all("t")).unwrap();
    assert_eq!(page.rows[0].cells, [Cell::Text("ب".repeat(SHOWN), true), Cell::Blob(5_000_000)]);
    let key = page.rows[0].key.clone().unwrap();
    assert_eq!(db.value("t", &key, 0), Ok(Value::Text(long)));
}
