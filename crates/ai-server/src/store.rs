//! The store: every record, in one SQLite database in the data folder, which only the server opens.
//!
//! The table of records is the truth. The database itself keeps a record from being changed or removed,
//! and a device's sequence numbers from having gaps; `store/schema.sql` says how. The schema is the
//! store's format, so a store is never made twice in one format with different schemas: a change to
//! the file takes a new [`FORMAT`].

pub mod export;
pub mod place;

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    ops::Range,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use jiff::Timestamp;
use mti::prelude::{MagicTypeIdExt, V4};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Serialize;

use self::export::{Schedule, Snapshots};
use crate::{
    api::{SnapshotStatus, StoreStatus},
    lock::{self, Lock},
};

/// The format that this `ai` writes and reads. `schema.sql` sets it as the database's `user_version`.
const FORMAT: i64 = 1;
const SCHEMA: &str = include_str!("store/schema.sql");

/// A record to add. The store gives it its device, its sequence number and its time.
#[cfg_attr(not(test), expect(dead_code, reason = "no route writes records yet"))]
pub struct NewRecord {
    kind: String,
    body: String,
}

#[cfg_attr(not(test), expect(dead_code, reason = "no route writes records yet"))]
impl NewRecord {
    pub fn new(kind: &str, body: &impl Serialize) -> serde_json::Result<NewRecord> {
        Ok(NewRecord {
            kind: kind.to_owned(),
            // Without spaces, as the database wants it.
            body: serde_json::to_string(body)?,
        })
    }
}

pub struct Store {
    db: Connection,
    path: PathBuf,
    device: String,
    /// Why the store takes no more records, once it is found damaged.
    damage: Arc<OnceLock<String>>,
    /// It goes last, after the database is closed.
    _lock: Lock,
}

impl Store {
    /// Opens the store in `data_folder`, making it if there is none. It takes the folder's lock, and holds
    /// it as long as anything uses the store.
    ///
    /// `place` is [`place::of`] the folder. A store that was last opened in another one takes a new
    /// device id. One of a newer format, or that cannot be read, is an error; so is one that lacks
    /// records which its export, in the folder `export`, holds.
    pub fn open(data_folder: &Path, place: &str, export: &Path) -> Result<Store> {
        let lock = lock::take(data_folder)?;
        let path = path(data_folder);
        let cannot = || format!("Cannot open the store {}", path.display());
        if path.try_exists().with_context(cannot)? {
            refuse_foreign_log(&path).with_context(cannot)?;
        } else {
            export::refuse_older_store(export, &BTreeMap::new()).with_context(cannot)?;
            make(&path).with_context(|| format!("Cannot make the store {}", path.display()))?;
        }
        Store::at(path.clone(), place, export, lock).with_context(cannot)
    }

    fn at(path: PathBuf, place: &str, export: &Path, lock: Lock) -> Result<Store> {
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        check(&db)?;
        export::refuse_older_store(export, &reached(&db)?)?;
        let damage = OnceLock::new();
        let note = damage_note(&path);
        if note.try_exists()? {
            // It is of this store, or of one that this was put in place of.
            match damage_of(&db)? {
                Some(found) => drop(damage.set(found)),
                None => fs::remove_file(note)?,
            }
        }
        // Readers do not wait for a change that way, and a change is on the disk once it is made.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let own: Option<(String, String)> = db
            .query_row("SELECT id, place FROM own_device", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let device = match own {
            Some((id, at)) if at == place => id,
            _ => {
                let id = "device".create_type_id::<V4>().to_string();
                db.execute(
                    "INSERT OR REPLACE INTO own_device (one, id, place) VALUES (1, ?, ?)",
                    (&id, place),
                )?;
                id
            }
        };
        Ok(Store {
            db,
            path,
            device,
            damage: Arc::new(damage),
            _lock: lock,
        })
    }

    /// What the store is, with how its snapshots go, which it does not know itself.
    pub fn status(&self, snapshot: SnapshotStatus) -> Result<StoreStatus> {
        Ok(StoreStatus {
            device: self.device.clone(),
            // A device's numbers start at 0 and have no gaps. Counting the rows would read them all.
            records: reached(&self.db)?.values().map(|last| last + 1).sum(),
            snapshot,
            damage: self.damage.get().cloned(),
        })
    }

    /// Adds `records` in one change, all or none, and tells the sequence numbers they took.
    #[cfg_attr(not(test), expect(dead_code, reason = "no route writes records yet"))]
    pub fn add(&mut self, records: &[NewRecord]) -> Result<Range<u64>> {
        if let Some(damage) = self.damage.get() {
            bail!("{damage}. It takes no more records.");
        }
        // Always to the millisecond, so that times are in order as text too.
        let time = format!("{:.3}", Timestamp::now());
        let change = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first: u64 = change.query_row(
            "SELECT coalesce(max(sequence_number) + 1, 0) FROM record WHERE device = ?",
            [&self.device],
            |row| row.get(0),
        )?;
        let mut next = first;
        {
            let mut insert = change.prepare(
                "INSERT INTO record (device, sequence_number, kind, time, body)
                 VALUES (?, ?, ?, ?, ?)",
            )?;
            for record in records {
                insert.execute((&self.device, next, &record.kind, &time, &record.body))?;
                next += 1;
            }
        }
        change.commit()?;
        Ok(first..next)
    }
}

/// The store as the server's async code reaches it: one caller at a time, on a thread that may wait for
/// the disk.
pub struct Shared {
    // It goes before the store: its thread has ended then.
    snapshots: Schedule,
    store: Arc<Mutex<Store>>,
}

impl Shared {
    pub fn new(store: Store, snapshots: Snapshots) -> io::Result<Shared> {
        Ok(Shared {
            snapshots: snapshots.start(&store)?,
            store: Arc::new(Mutex::new(store)),
        })
    }

    pub async fn status(&self) -> Result<StoreStatus> {
        let snapshot = self.snapshots.status();
        self.with(move |store| store.status(snapshot)).await
    }

    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| anyhow!("The server failed while it used the store. Restart it."))?;
            work(&mut store)
        })
        .await
        .context("The server failed while it used the store")?
    }
}

pub fn path(data_folder: &Path) -> PathBuf {
    data_folder.join("store.db")
}

/// A second connection to the store at `path`, which can only read. It does not hold up the first.
fn reader(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

/// The last sequence number of each device that has records in the store.
fn reached(db: &Connection) -> Result<BTreeMap<String, u64>> {
    // It steps from device to device in the table's key. DISTINCT or GROUP BY would read every record.
    let mut devices = db.prepare(
        "WITH RECURSIVE device (id) AS (
           SELECT min(device) FROM record
           UNION ALL
           SELECT (SELECT min(device) FROM record WHERE device > id) FROM device WHERE id IS NOT NULL
         )
         SELECT id, (SELECT max(sequence_number) FROM record WHERE device = id)
         FROM device WHERE id IS NOT NULL",
    )?;
    let reached = devices
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(reached)
}

/// The file that notes that the store at `path` was found damaged, and how.
fn damage_note(path: &Path) -> PathBuf {
    path.with_extension("damage")
}

/// What is wrong with the store, if it is damaged. This reads all of it.
fn damage_of(db: &Connection) -> Result<Option<String>> {
    let check = db.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0));
    let found: String = match check {
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            ) =>
        {
            e.to_string()
        }
        check => check?,
    };
    Ok((found != "ok").then(|| format!("The store is damaged: {found}")))
}

/// Makes an empty store at `path`. It gets its name once it is whole, so that a file of that name which
/// is not whole was damaged, and is not taken for a store about to be made.
fn make(path: &Path) -> Result<()> {
    // SQLite keeps the latest changes in this file. It would take them into the new store.
    let log = path.with_extension("db-wal");
    ensure!(
        !log.try_exists()?,
        "The store is gone, but {} was left of it. Bring the store back, or move that file away too.",
        log.display()
    );
    let new = path.with_extension("db.new");
    match fs::remove_file(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // SQLite gives the files it makes beside it the same mode.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    let db = Connection::open(&new)?;
    db.execute_batch(&format!("BEGIN;{SCHEMA}COMMIT;"))?;
    db.close().map_err(|(_, e)| e)?;
    fs::rename(&new, path)?;
    let folder = path.parent().context("The store's path has no folder")?;
    File::open(folder)?.sync_all()?;
    Ok(())
}

/// Refuses the log of another database. SQLite keeps the latest changes of a store in a log beside it, and
/// would put what a server that was killed left there into any database that takes the store's name. A
/// database that never had such a log says so in its header.
fn refuse_foreign_log(path: &Path) -> Result<()> {
    let log = path.with_extension("db-wal");
    if !log.try_exists()? {
        return Ok(());
    }
    let mut header = [0; 20];
    File::open(path)?.read_exact(&mut header)?;
    ensure!(
        header[18..] == [2, 2],
        "{} was left by another store. Move it away, and {} with it.",
        log.display(),
        path.with_extension("db-shm").display()
    );
    Ok(())
}

/// Refuses a database that is not a store this `ai` can write to: one of a newer format, or without
/// something that [`SCHEMA`] makes, or with another in its place or beside it, such as a trigger that does
/// nothing or one that drops what is added.
fn check(db: &Connection) -> Result<()> {
    let format: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if format > FORMAT {
        bail!("It has format {format}, and this ai knows formats up to {FORMAT}. Update ai.");
    }
    ensure!(format == FORMAT, "It is damaged, or no store of ai.");
    let whole = Connection::open_in_memory()?;
    whole.execute_batch(SCHEMA)?;
    let found = parts(db)?;
    let made = parts(&whole)?;
    for part in &made {
        ensure!(
            found.contains(part),
            "It is damaged: the {} {} is missing, or is not what ai made.",
            part.kind,
            part.name
        );
    }
    for part in &found {
        ensure!(
            made.contains(part),
            "It has a {} that ai did not make, {}, which may change what it keeps.",
            part.kind,
            part.name
        );
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Part {
    kind: String,
    name: String,
    /// The statement that made it, as SQLite keeps it.
    sql: String,
}

/// The tables and triggers of `db`, but for those that SQLite makes for itself.
fn parts(db: &Connection) -> Result<Vec<Part>> {
    let parts = db
        .prepare(
            "SELECT type, name, sql FROM sqlite_schema
             WHERE type IN ('table', 'trigger') AND name NOT GLOB 'sqlite_*'",
        )?
        .query_map([], |row| {
            Ok(Part {
                kind: row.get(0)?,
                name: row.get(1)?,
                sql: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(parts)
}

#[cfg(test)]
mod tests;
