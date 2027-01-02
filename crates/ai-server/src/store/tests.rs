mod landing;
mod operations;

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::Arc,
    thread,
};

use flate2::read::MultiGzDecoder;
use rusqlite::Connection;
use tempfile::TempDir;

use super::{Store, export::Exporter, path};
use crate::api::{
    HarnessOperation::{AddItem, BeginSession, BeginTurn},
    Item, ItemId, NewItem, NewSession, NewTurn, Operation, SessionId, SnapshotStatus, TurnId,
};

/// A data folder of its own. The place that a store in it is told of is given where it is opened.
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
        self.export().join(format!("records/{device}.jsonl.gz"))
    }
}

fn item(content: &str) -> Item<String> {
    Item {
        id: ItemId::new(),
        content: content.to_owned(),
    }
}

/// The operations of a harness that make a session of one turn, with these items.
fn session_of(contents: &[&str]) -> Vec<Operation> {
    let session = SessionId::new();
    let mut items = contents.iter().map(|content| item(content));
    let begun = BeginSession(NewSession {
        id: session,
        harness: "claude".to_owned(),
        key: session.to_string(),
    });
    let turn = BeginTurn(NewTurn {
        id: TurnId::new(),
        session,
        first_item: items.next().unwrap(),
    });
    let rest = items.map(|item| AddItem(NewItem { session, item }));
    [begun, turn]
        .into_iter()
        .chain(rest)
        .map(Operation::Harness)
        .collect()
}

/// Adds a session of one turn: a record for the session, one for the turn with its first item, and one
/// for each other item.
fn add(store: &Store, contents: &[&str]) {
    store.operate(&session_of(contents)).unwrap().unwrap();
}

fn count(store: &Store) -> u64 {
    store.status(SnapshotStatus::default()).unwrap().records
}

type Row = (String, u64, String, String, String);

fn records(db: &Connection) -> Vec<Row> {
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
    let store = here.open("here").unwrap();
    add(&store, &["a"]);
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

/// What the script of the export says when SQLite's shell runs it to make the database `file`.
fn rebuild(place: &Place, file: &Path) -> Output {
    let _ = fs::remove_file(file);
    Command::new("sqlite3")
        .arg(file)
        .current_dir(place.export())
        .stdin(File::open(place.export().join("rebuild.sql")).unwrap())
        .output()
        .unwrap()
}

/// The database that it makes.
fn rebuilt(place: &Place) -> Connection {
    let file = place.folder.path().join("rebuilt.db");
    let made = rebuild(place, &file);
    assert!(made.status.success() && made.stderr.is_empty(), "{made:?}");
    Connection::open(file).unwrap()
}

/// What the program `gzip` makes of `input`; it must find nothing wrong.
fn gzip(option: &str, input: &[u8]) -> Vec<u8> {
    let mut gzip = Command::new("gzip")
        .arg(option)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = gzip.stdin.take().unwrap();
    let made = thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(input).unwrap());
        gzip.wait_with_output().unwrap()
    });
    assert!(made.status.success() && made.stderr.is_empty(), "{made:?}");
    made.stdout
}

/// What SQLite could write in another way than it was given is refused, or comes back as it was.
#[test]
fn a_body_is_the_same_in_a_rebuilt_store_or_is_refused() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let db = here.connect();
    let add = |number: usize, body: &str| {
        let add = "INSERT INTO record VALUES ('device_x', ?, 'a \"kind\"' || char(10), 't', ?)";
        db.execute(add, (number, body))
    };
    let deep = |depth: usize| "[".repeat(depth) + &"]".repeat(depth);
    for body in ["[1, 2]", " 1", "1,2", &deep(1000)] {
        assert!(add(0, body).is_err(), "{body}");
    }
    let bodies = [
        &deep(999),
        r#"{"b":1,"a":{"z":[],"y":null},"b":2}"#,
        r#""é \u00e9 \ud83d\ude00 \ud800 \/ \n \u0000 ' 😀""#,
        "[1.10,1E+5,-0,123456789012345678901234567890]",
    ];
    for (number, body) in bodies.into_iter().enumerate() {
        add(number, body).unwrap();
    }
    Exporter::of(&store, here.export()).take().unwrap();
    assert_eq!(records(&rebuilt(&here)), records(&db));
}

#[test]
fn a_store_rebuilt_from_its_export_is_equal_and_the_export_only_grows() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let long = "long ".repeat(50_000);
    add(
        &store,
        &[
            "{ \"a\": 1 }\r\n\0\u{1b}\u{1f}\u{7f}$'\\ é \\u00e9 \\ud800 😀",
            "",
            &long,
        ],
    );
    Exporter::of(&store, here.export()).take().unwrap();
    assert_eq!(records(&rebuilt(&here)), records(&here.connect()));

    let file = here.records_of(&store.device);
    let first = fs::read(&file).unwrap();
    drop(store);
    let store = here.open("there").unwrap();
    add(&store, &["of the second device"]);
    Exporter::of(&store, here.export()).take().unwrap();
    assert_eq!(fs::read(&file).unwrap(), first);
    assert_eq!(records(&rebuilt(&here)), records(&here.connect()));
    assert_eq!(count(&store), 8);

    let file = here.records_of(&store.device);
    let first = fs::read(&file).unwrap();
    add(&store, &["later"]);
    Exporter::of(&store, here.export()).take().unwrap();
    let later = fs::read(&file).unwrap();
    assert!(later.len() > first.len() && later.starts_with(&first));
    assert_eq!(records(&rebuilt(&here)), records(&here.connect()));

    // Each line that is left of a file that was cut off is whole, so that gzip alone can tell.
    for length in [first.len() / 2, later.len() - 1] {
        fs::write(&file, &later[..length]).unwrap();
        let made = rebuild(&here, &here.folder.path().join("rebuilt.db"));
        assert!(!made.status.success());
        let said = String::from_utf8(made.stdout).unwrap();
        assert!(said.contains("Not a whole record"), "{said}");
    }
}

/// By an update too, which compares only the end of the export, and so must find that end.
#[test]
fn a_cut_off_export_is_completed_and_one_that_differs_is_refused() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let export = Exporter::of(&store, here.export());
    let file = here.records_of(&store.device);
    add(&store, &["a", "b"]);
    export.update().unwrap();
    let first = fs::read(&file).unwrap();
    add(&store, &["c", "d"]);
    export.update().unwrap();
    let whole = fs::read(&file).unwrap();
    let text = gzip("-dc", &whole);

    // The lengths near an end of a member, where its header and its checksum are, and some between.
    let near = |end: usize, length: usize| end.abs_diff(length) < 24;
    let lengths = (0..=whole.len()).filter(|length| {
        length % 11 == 0
            || [0, first.len(), whole.len()]
                .iter()
                .any(|end| near(*end, *length))
    });
    for is_update in [true, false] {
        for length in lengths.clone() {
            let cut = OpenOptions::new().write(true).open(&file).unwrap();
            cut.set_len(length as u64).unwrap();
            // It is no older store that lacks what was cut off.
            super::export::refuse_older_store(
                &here.export(),
                &super::reached(&here.connect()).unwrap(),
            )
            .unwrap();
            match is_update {
                true => export.update().unwrap(),
                false => export.take().unwrap(),
            };
            let completed = fs::read(&file).unwrap();
            // In this process: while one is started, it can hold the locks of other tests.
            let mut held = Vec::new();
            MultiGzDecoder::new(&*completed)
                .read_to_end(&mut held)
                .unwrap();
            assert_eq!(held, text, "cut to {length} bytes");
            if length >= first.len() {
                assert_eq!(completed, whole, "cut to {length} bytes");
            }
            fs::write(&file, &whole).unwrap();
        }
        if is_update {
            // That of the first, as an export without a snapshot gets one.
            let snapshots = fs::read_dir(here.export().join("snapshots")).unwrap();
            assert_eq!(snapshots.count(), 1);
            assert_eq!(records(&rebuilt(&here)), records(&here.connect()));
        }
    }

    let changed = |bytes: &[u8], from: &str, to: &str| {
        let text = String::from_utf8(gzip("-dc", bytes)).unwrap();
        gzip("-c", text.replacen(from, to, 1).as_bytes())
    };
    let other = changed(&whole, "after", "under");
    fs::write(&file, &other).unwrap();
    let refused = format!("{:#}", export.take().unwrap_err());
    assert!(refused.contains("Record 0 is not in it"), "{refused}");
    assert_eq!(fs::read(&file).unwrap(), other);
    let other = [&first[..], &changed(&whole[first.len()..], "turn", "tern")].concat();
    fs::write(&file, &other).unwrap();
    export.update().unwrap_err();
    assert_eq!(fs::read(&file).unwrap(), other);

    let mut damaged = whole.clone();
    let middle = first.len() / 2;
    damaged[middle] ^= 1;
    fs::write(&file, &damaged).unwrap();
    export.take().unwrap_err();
    assert_eq!(fs::read(&file).unwrap(), damaged);

    // A wrong length in the header of a member, which its checksum does not cover, stops no server.
    let mut damaged = whole;
    damaged[16..20].fill(0);
    fs::write(&file, &damaged).unwrap();
    export.take().unwrap_err();
    export.update().unwrap_err();
    drop(store);
    here.open("here").unwrap();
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
    let store = here.open("here").unwrap();
    add(&store, &["a"]);
    drop(store);
    // Something that reading the records does not come across.
    let db = here.connect();
    let page: usize = db
        .query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name = 'sqlite_autoindex_record_1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    drop(db);
    let mut bytes = fs::read(here.store()).unwrap();
    // The free space of the page of an index, which must be of zeros to its number of fragments.
    bytes[(page - 1) * 4096 + 7] = 9;
    fs::write(here.store(), bytes).unwrap();

    let store = here.open("here").unwrap();
    Exporter::of(&store, here.export()).take().unwrap_err();
    let refused = store.operate(&session_of(&["b"])).unwrap_err();
    assert!(refused.to_string().contains("is damaged"), "{refused}");
    assert_eq!(count(&store), 3);

    drop(store);
    let store = here.open("here").unwrap();
    store.operate(&session_of(&["b"])).unwrap_err();
}

#[test]
fn a_copied_store_adds_as_a_new_device() {
    let [first, second] = [Place::new(), Place::new()];
    let store = first.open("here").unwrap();
    add(&store, &["a"]);
    let device = store.device.clone();
    drop(store);
    assert_eq!(first.open("here").unwrap().device, device);

    fs::copy(first.store(), second.store()).unwrap();
    let copy = second.open("there").unwrap();
    assert_ne!(copy.device, device);
    add(&copy, &["b"]);
    let held: Vec<_> = records(&second.connect())
        .into_iter()
        .map(|(device, number, kind, ..)| (device, number, kind))
        .collect();
    assert!(held.contains(&(device, 2, "turn".to_owned())));
    assert!(held.contains(&(copy.device.clone(), 2, "turn".to_owned())));
}

fn refuses(place: &Place, why: &str) {
    let refused = format!("{:#}", place.open("here").err().unwrap());
    assert!(refused.contains(why), "{refused}");
}

#[test]
fn a_store_that_this_ai_cannot_write_is_refused() {
    let hollow = "DROP TRIGGER record_is_never_changed;
                  CREATE TRIGGER record_is_never_changed BEFORE UPDATE ON record
                  BEGIN SELECT 1; END";
    for (damage, why) in [
        ("PRAGMA user_version = 2", "Update ai."),
        (hollow, "the trigger record_is_never_changed is missing"),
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

/// What a person does to get a store back, and what goes wrong in it.
#[test]
fn a_store_put_in_place_of_a_newer_one_is_refused() {
    let here = Place::new();
    let file = |name: &str| here.folder.path().join(name);
    let copy = |from: &Path, to: &Path| fs::copy(from, to).unwrap();
    let store = here.open("here").unwrap();
    add(&store, &["a"]);
    let export = Exporter::of(&store, here.export());
    export.take().unwrap();
    drop(rebuilt(&here));
    add(&store, &["b"]);
    export.take().unwrap();

    // The server was killed: its log is still there.
    copy(&file("store.db-wal"), &file("log"));
    drop(store);
    copy(&file("log"), &file("store.db-wal"));
    copy(&file("rebuilt.db"), &here.store());
    refuses(&here, "was left by another store");

    fs::remove_file(file("store.db-wal")).unwrap();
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
