use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use rusqlite::Connection;
use serde::Serialize;
use serde_json::value::RawValue;
use tempfile::TempDir;

use super::{NewRecord, Store, export::Exporter, path};

/// A store in a folder of its own, as a device that is told by `place`.
struct Place {
    folder: TempDir,
}

impl Place {
    fn new() -> Place {
        Place {
            folder: TempDir::new().unwrap(),
        }
    }

    fn open(&self, place: &str) -> anyhow::Result<Store> {
        Store::open(self.folder.path(), place, &self.export())
    }

    fn store(&self) -> PathBuf {
        path(self.folder.path())
    }

    fn export(&self) -> PathBuf {
        self.folder.path().join("export")
    }

    /// A connection that is not the store's.
    fn connect(&self) -> Connection {
        Connection::open(self.store()).unwrap()
    }

    fn records_of(&self, device: &str) -> PathBuf {
        self.export().join(format!("records/{device}.jsonl"))
    }
}

fn add(store: &mut Store, records: &[(&str, &dyn erased::Body)]) {
    let records: Vec<_> = records
        .iter()
        .map(|(kind, body)| body.record(kind))
        .collect();
    store.add(&records).unwrap();
}

/// Bodies of several types in one list.
mod erased {
    use super::{NewRecord, Serialize};

    pub trait Body {
        fn record(&self, kind: &str) -> NewRecord;
    }

    impl<T: Serialize> Body for T {
        fn record(&self, kind: &str) -> NewRecord {
            NewRecord::new(kind, self).unwrap()
        }
    }
}

fn records(db: &Connection) -> Vec<(String, u64, String, String, String)> {
    db.prepare("SELECT device, sequence_number, kind, time, body FROM record ORDER BY 1, 2")
        .unwrap()
        .query_map([], |row| row.try_into())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_database_refuses_to_change_or_remove_a_record() {
    let here = Place::new();
    let mut store = here.open("here").unwrap();
    add(&mut store, &[("a", &1), ("b", &2)]);
    let db = here.connect();
    let before = records(&db);
    let again = "INTO record SELECT device, sequence_number, 'changed', time, body FROM record";
    for (sql, why) in [
        ("UPDATE record SET kind = 'changed'", "never changed"),
        (
            "UPDATE OR REPLACE record SET sequence_number = 1",
            "never changed",
        ),
        (
            "DELETE FROM record WHERE sequence_number = 1",
            "never removed",
        ),
        (
            &format!("INSERT OR REPLACE {again}"),
            "next sequence number",
        ),
        (
            "INSERT OR REPLACE INTO record (rowid, device, sequence_number, kind, time, body)
             SELECT rowid, 'other', 0, kind, time, body FROM record LIMIT 1",
            "next sequence number",
        ),
        (
            "INSERT INTO record (rowid, device, sequence_number, kind, time, body)
             SELECT -1, 'other', 0, kind, time, body FROM record LIMIT 1",
            "the rowid that SQLite gives",
        ),
        (
            "INSERT INTO record SELECT device, 7, kind, time, body FROM record LIMIT 1",
            "next sequence number",
        ),
    ] {
        let refused = db.execute(sql, []).unwrap_err().to_string();
        assert!(refused.contains(why), "{sql}: {refused}");
    }
    assert_eq!(records(&db), before);
}

/// What the database would take and an export could not give back.
#[test]
fn a_body_that_a_rebuilt_store_would_have_otherwise_is_refused() {
    let here = Place::new();
    let mut store = here.open("here").unwrap();
    let deep = |depth: usize| "[".repeat(depth) + &"]".repeat(depth);
    for body in ["[1, 2]", " 1", "1,2", &deep(1000)] {
        let add = "INSERT INTO record VALUES ('device_x', 0, 'a', 't', ?)";
        assert!(here.connect().execute(add, [body]).is_err(), "{body}");
    }
    let deepest = RawValue::from_string(deep(999)).unwrap();
    add(&mut store, &[("deepest", &deepest)]);
    Exporter::of(&store, here.export()).take().unwrap();
    assert_eq!(records(&rebuilt(&here)), records(&here.connect()));
}

/// The database that the script of the export makes with SQLite's shell.
fn rebuilt(place: &Place) -> Connection {
    let file = place.folder.path().join("rebuilt.db");
    let _ = fs::remove_file(&file);
    let made = Command::new("sqlite3")
        .arg(&file)
        .current_dir(place.export())
        .stdin(File::open(place.export().join("rebuild.sql")).unwrap())
        .output()
        .unwrap();
    assert!(made.status.success() && made.stderr.is_empty(), "{made:?}");
    Connection::open(file).unwrap()
}

/// The bodies are what SQLite's and serde's JSON could each write in another way than it was given.
#[test]
fn a_store_rebuilt_from_its_export_is_equal_and_the_export_only_grows() {
    let here = Place::new();
    let mut store = here.open("here").unwrap();
    let raw = |text: &str| RawValue::from_string(text.to_owned()).unwrap();
    add(
        &mut store,
        &[
            (
                "a \"quoted\"\nkind",
                &raw(r#"{"b":1,"a":{"z":[],"y":null},"b":2}"#),
            ),
            (
                "escapes",
                &raw(r#""é \u00e9 \ud83d\ude00 \ud800 \/ \n \u0000 ' 😀""#),
            ),
            ("a line of a harness", &"{ \"a\": 1 }\r\n\0\u{1b}\u{7f}$'"),
            (
                "numbers",
                &raw("[1.10,1E+5,-0,123456789012345678901234567890]"),
            ),
            ("floats", &[0.1, 1e300, 1e10, -0.0]),
            ("long", &"long ".repeat(50_000)),
        ],
    );
    Exporter::of(&store, here.export()).take().unwrap();
    assert_eq!(records(&rebuilt(&here)), records(&here.connect()));

    let file = here.records_of(&store.device);
    let first = fs::read(&file).unwrap();
    drop(store);
    let mut store = here.open("there").unwrap();
    add(&mut store, &[("of the second device", &())]);
    Exporter::of(&store, here.export()).take().unwrap();
    assert_eq!(fs::read(&file).unwrap(), first);
    assert_eq!(records(&rebuilt(&here)), records(&here.connect()));
    assert_eq!(store.status(Default::default()).unwrap().records, 7);
}

#[test]
fn a_cut_off_export_is_completed_and_one_that_differs_is_refused() {
    let here = Place::new();
    let mut store = here.open("here").unwrap();
    add(&mut store, &[("a", &1), ("b", &2), ("c", &3)]);
    let export = Exporter::of(&store, here.export());
    export.take().unwrap();
    let file = here.records_of(&store.device);
    let whole = fs::read(&file).unwrap();
    let cut_to = |length: usize| {
        let file = OpenOptions::new().write(true).open(&file).unwrap();
        file.set_len(length as u64).unwrap();
    };

    let line = whole.len() / 3;
    for length in [0, 5, line - 1, line, line + 5, whole.len() - 1] {
        cut_to(length);
        export.take().unwrap();
        assert_eq!(fs::read(&file).unwrap(), whole, "cut to {length} bytes");
    }

    let other = String::from_utf8(whole).unwrap().replace(":1}", ":4}");
    fs::write(&file, &other).unwrap();
    let refused = export.take().unwrap_err();
    assert!(
        format!("{refused:#}").contains("Record 0 is not in it"),
        "{refused:#}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), other);
}

#[test]
fn a_folder_of_other_files_is_not_written_to() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    fs::create_dir(here.export()).unwrap();
    fs::write(here.export().join("README.md"), "of another").unwrap();
    Exporter::of(&store, here.export()).take().unwrap_err();
    assert_eq!(fs::read_dir(here.export()).unwrap().count(), 1);
}

#[test]
fn a_damaged_store_takes_no_more_records() {
    let here = Place::new();
    let mut store = here.open("here").unwrap();
    add(&mut store, &[("long", &"long ".repeat(50_000))]);
    drop(store);
    let mut bytes = fs::read(here.store()).unwrap();
    let page = bytes.len() / 2 / 4096 * 4096;
    bytes[page..page + 4].fill(0xff);
    fs::write(here.store(), bytes).unwrap();

    let mut store = here.open("here").unwrap();
    Exporter::of(&store, here.export()).take().unwrap_err();
    let refused = store.add(&[NewRecord::new("a", &1).unwrap()]).unwrap_err();
    assert!(refused.to_string().contains("is damaged"), "{refused}");
    assert_eq!(store.status(Default::default()).unwrap().records, 1);
}

#[test]
fn a_copied_store_adds_as_a_new_device() {
    let [first, second] = [Place::new(), Place::new()];
    let mut store = first.open("here").unwrap();
    add(&mut store, &[("a", &1)]);
    let device = store.device.clone();
    drop(store);
    assert_eq!(first.open("here").unwrap().device, device);

    fs::copy(first.store(), second.store()).unwrap();
    let mut copy = second.open("there").unwrap();
    assert_ne!(copy.device, device);
    add(&mut copy, &[("b", &2)]);
    let held: Vec<_> = records(&second.connect())
        .into_iter()
        .map(|(device, number, kind, ..)| (kind, device, number))
        .collect();
    assert!(held.contains(&("a".to_owned(), device, 0)));
    assert!(held.contains(&("b".to_owned(), copy.device.clone(), 0)));
}

#[test]
fn a_store_that_this_ai_cannot_write_is_refused() {
    let nothing =
        "CREATE TRIGGER record_is_never_changed BEFORE UPDATE ON record BEGIN SELECT 1; END";
    let hollow = format!("DROP TRIGGER record_is_never_changed; {nothing}");
    for (damage, why) in [
        ("PRAGMA user_version = 2", "Update ai."),
        (&hollow, "the trigger record_is_never_changed is missing"),
        (
            "CREATE TRIGGER other BEFORE INSERT ON record BEGIN SELECT RAISE(IGNORE); END",
            "a trigger that ai did not make, other",
        ),
        (
            "ALTER TABLE record DROP COLUMN time",
            "the table record is missing",
        ),
    ] {
        let here = Place::new();
        drop(here.open("here").unwrap());
        here.connect().execute_batch(damage).unwrap();
        refuses(&here, why);
    }
    // Cut to nothing by a crash or a full disk. SQLite takes that for a new database.
    let here = Place::new();
    fs::write(here.store(), "").unwrap();
    assert!(here.open("here").is_err());
}

fn refuses(place: &Place, why: &str) {
    let refused = place.open("here").err().unwrap();
    assert!(format!("{refused:#}").contains(why), "{refused:#}");
}

/// What a person does to get a store back, and what goes wrong in it.
#[test]
fn a_store_put_in_place_of_a_newer_one_is_refused() {
    let here = Place::new();
    let mut store = here.open("here").unwrap();
    add(&mut store, &[("a", &1)]);
    Exporter::of(&store, here.export()).take().unwrap();
    let rebuilt = here.folder.path().join("rebuilt.db");
    self::rebuilt(&here);
    add(&mut store, &[("b", &2)]);

    // The server was killed: its log is still there.
    let copy = |from: &Path, to: &str| fs::copy(from, here.folder.path().join(to)).unwrap();
    copy(&here.store().with_extension("db-wal"), "log");
    Exporter::of(&store, here.export()).take().unwrap();
    drop(store);
    copy(&here.folder.path().join("log"), "store.db-wal");
    copy(&rebuilt, "store.db");
    refuses(&here, "was left by another store");

    fs::remove_file(here.store().with_extension("db-wal")).unwrap();
    refuses(&here, "The store is older than its export");
    fs::remove_file(here.store()).unwrap();
    refuses(&here, "the store has none of them");
    assert!(!here.store().exists());
}

/// Work that a stop cut off still has the store, and must not add to it under the next server.
#[test]
fn the_next_server_waits_until_nothing_uses_the_store() {
    let here = Place::new();
    let store = Arc::new(here.open("here").unwrap());
    let writes = store.clone();
    drop(store);
    refuses(&here, "A server already runs");
    drop(writes);
    here.open("here").unwrap();
}
