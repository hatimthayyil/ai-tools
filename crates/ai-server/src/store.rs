//! The store: every record, in one SQLite database in the data folder, which only the server opens.
//!
//! The table of records is the truth. The database itself keeps a record from being changed or removed,
//! and a device's sequence numbers from having gaps; `store/schema.sql` says how. The schema is the
//! store's format, so a store is never made twice in one format with different schemas: a change to
//! the file takes a new [`FORMAT`].
//!
//! `record` is what the records say. `model` is the sessions and threads that they add up to, in memory,
//! and `memory` the notes, which it has too.

pub mod block;
pub mod export;
pub mod ingest;
mod landing;
mod memory;
mod model;
pub mod place;
mod record;

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, RwLockReadGuard},
};

use ai_core::thread::Address;
use anyhow::{Context, Result, anyhow, bail, ensure};
use jiff::Timestamp;
use mti::prelude::{MagicTypeIdExt, V4};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Statement, TransactionBehavior,
};
use tokio::sync::watch;

pub use self::memory::Due;
use self::{
    export::{Schedule, Snapshots},
    model::{At, Model},
    record::{Device, Placement, Record},
};
use crate::{
    api::{
        self, AnyId, ArchiveStatus, Changes, HarnessOperation, Item, ItemId, ListedThread,
        NameProject, Operation, OperationId, Point, ProjectId, Refusal, SnapshotStatus,
        StoreStatus, ThreadId, ThreadOperation,
    },
    archive::{Archive, Checks},
    lock::{self, Lock},
};

/// The format that this `ai` writes and reads. `schema.sql` sets it as the database's `user_version`.
const FORMAT: i64 = 1;
const SCHEMA: &str = include_str!("store/schema.sql");

pub struct Store {
    /// The connection that writes, and the only one that does.
    db: Mutex<Connection>,
    /// None after a change that failed, until it is read again: it may be ahead of the records.
    model: RwLock<Option<Model>>,
    path: PathBuf,
    device: String,
    /// How many operations are in the log, for those who wait for the next.
    placed: watch::Sender<u64>,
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
        let mut db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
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
                let change = db.transaction()?;
                let after = reached(&change)?;
                change.execute(
                    "INSERT OR REPLACE INTO own_device (one, id, place) VALUES (1, ?, ?)",
                    (&id, place),
                )?;
                Writer::new(&change, &id)?.add(&Record::Device(Device { after }))?;
                change.commit()?;
                id
            }
        };
        let model = Model::read(&db)?;
        Ok(Store {
            placed: watch::Sender::new(model.placed()),
            model: RwLock::new(Some(model)),
            db: Mutex::new(db),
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
            records: reached(&reader(&self.path)?)?
                .values()
                .map(|last| last + 1)
                .sum(),
            snapshot,
            archive: ArchiveStatus::default(),
            damage: self.damage.get().cloned(),
        })
    }

    /// Does `operations` one after another and records them, in one change, up to the first that the model
    /// refuses. One that is recorded already, by a client that sends it again, counts as done.
    pub fn operate(&self, operations: &[Operation]) -> Result<Result<(), Refusal>> {
        self.change(|change| do_and_record(change, operations))
    }

    /// Fails if the store was found damaged.
    pub fn takes_records(&self) -> Result<()> {
        match self.damage.get() {
            Some(damage) => bail!("{damage}. It takes no more records."),
            None => Ok(()),
        }
    }

    /// Does `work`, which changes the model and records that. If it fails, neither is changed.
    fn change<T>(&self, work: impl FnOnce(&mut Change) -> Result<T>) -> Result<T> {
        self.takes_records()?;
        let mut db = self.db.lock().map_err(failed)?;
        let mut held = self.model.write().map_err(failed)?;
        let mut model = match held.take() {
            Some(model) => model,
            None => Model::read(&db)?,
        };
        // Where this fails, the model is not put back.
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let writer = Writer::new(&transaction, &self.device)?;
        if model.next_of(&self.device) != Some(writer.next) {
            // Something else added to the store. The lock is to prevent it, and a record that is added
            // on top of a wrong model could never be taken back.
            model = Model::read(&transaction)?;
        }
        let mut change = Change {
            db: &transaction,
            model: &mut model,
            writer,
        };
        let outcome = work(&mut change)?;
        let next = change.writer.next;
        drop(change);
        model.has_seen(&self.device, next);
        transaction.commit()?;
        let placed = model.placed();
        *held = Some(model);
        drop(held);
        self.placed.send_if_modified(|before| {
            let is_more = *before != placed;
            *before = placed;
            is_more
        });
        Ok(outcome)
    }

    /// The threads of `project`, or of every project.
    pub fn threads(&self, project: Option<ProjectId>) -> Result<Vec<ListedThread>> {
        self.read(|model| Ok(model.threads(project)))
    }

    /// The threads that changed since a point, and the present point.
    pub fn changes(&self, since: Option<&Point>) -> Result<Changes> {
        self.read(|model| Ok(model.changes(since)))
    }

    /// The thread, but for the folder of its latest session, which the archive tells and not the records.
    pub fn thread(&self, id: ThreadId) -> Result<Option<api::Thread>> {
        self.read(|model| Ok(model.told(id)))
    }

    /// The ids of the items at an address of a thread; `None` if nothing is there.
    pub fn items_at(&self, thread: ThreadId, address: Address) -> Result<Option<Vec<ItemId>>> {
        self.read(|model| Ok(model.items_at(thread, address)))
    }

    pub fn item_reader(&self) -> Result<ItemReader<'_>> {
        let db = reader(&self.path)?;
        Ok(ItemReader { store: self, db })
    }

    /// What `look` finds in the model. It waits for a write under way, and a write waits for it.
    fn read<T>(&self, look: impl FnOnce(&Model) -> Result<T>) -> Result<T> {
        let held: RwLockReadGuard<_> = self.model.read().map_err(failed)?;
        if let Some(model) = &*held {
            return look(model);
        }
        drop(held);
        let mut held = self.model.write().map_err(failed)?;
        let model = match held.take() {
            Some(model) => model,
            None => Model::read(&reader(&self.path)?)?,
        };
        look(held.insert(model))
    }
}

/// Reads one item after another. It holds up no write for longer than it takes to look something up.
pub struct ItemReader<'a> {
    store: &'a Store,
    db: Connection,
}

/// An item, and the session that it is of, as its harness names it.
pub struct HeldItem {
    pub item: Item,
    pub harness: String,
    pub key: String,
}

impl ItemReader<'_> {
    /// `None` if there is no such item.
    pub fn read(&self, id: ItemId) -> Result<Option<HeldItem>> {
        let record = self.store.read(|model| {
            let record = model.record_of(id);
            Ok(record.map(|(device, sequence_number)| (device.to_owned(), sequence_number)))
        })?;
        let Some((device, sequence_number)) = record else {
            return Ok(None);
        };
        let (kind, body): (String, String) =
            self.db
                .query_row(RECORD, (&device, sequence_number), |row| row.try_into())?;
        let Some((session, item)) = Record::read(&kind, &body)?.into_item() else {
            bail!("Record {sequence_number} of {device} does not make the item {id}.");
        };
        let of = self.store.read(|model| {
            let of = model.harness_of(session);
            Ok(of.map(|(harness, key)| (harness.to_owned(), key.to_owned())))
        })?;
        let (harness, key) = of.with_context(|| format!("There is no session {session}"))?;
        Ok(Some(HeldItem { item, harness, key }))
    }
}

/// A change to the store under way.
struct Change<'a> {
    db: &'a Connection,
    model: &'a mut Model,
    writer: Writer<'a>,
}

impl Change<'_> {
    /// Where the next record is to be.
    fn next(&self) -> Result<At> {
        self.model.at(self.writer.device, self.writer.next)
    }

    /// Does and records an operation on a thread. Refused, it changes nothing and says why.
    fn thread(&mut self, operation: &ThreadOperation) -> Result<Result<(), String>> {
        let at = self.next()?;
        let place = match self.model.thread(operation, at) {
            Ok(place) => place,
            Err(why) => return Ok(Err(why)),
        };
        let record = Record::Operation(record::Operation::of(operation));
        self.add_placed(&record, operation.id, place)?;
        Ok(Ok(()))
    }

    /// Does and records the naming of a project. Refused, it changes nothing and says why.
    fn name_project(&mut self, operation: &NameProject) -> Result<Result<(), String>> {
        let at = self.next()?;
        let place = match self.model.name_project(operation, at) {
            Ok(place) => place,
            Err(why) => return Ok(Err(why)),
        };
        let record = Record::ProjectName(operation.clone());
        self.add_placed(&record, operation.id, place)?;
        Ok(Ok(()))
    }

    /// Records an operation with its place in the log.
    fn add_placed(&mut self, record: &Record, operation: OperationId, place: u64) -> Result<()> {
        self.writer.add(record)?;
        let placement = Record::Placement(Placement { operation, place });
        self.writer.add(&placement)
    }
}

fn do_and_record(change: &mut Change, operations: &[Operation]) -> Result<Result<(), Refusal>> {
    for (done, operation) in operations.iter().enumerate() {
        let record = match operation {
            Operation::Harness(operation) => Record::of_harness(operation.clone().into()),
            Operation::Thread(operation) => Record::Operation(record::Operation::of(operation)),
            Operation::NameProject(operation) => Record::ProjectName(operation.clone()),
        };
        if is_recorded(change.db, change.model, operation, &record)? {
            continue;
        }
        let outcome = match operation {
            Operation::Harness(operation) => {
                let at = change.next()?;
                let outcome = change.model.harness(operation, at);
                if outcome.is_ok() {
                    change.writer.add(&record)?;
                }
                outcome
            }
            Operation::Thread(operation) => change.thread(operation)?,
            Operation::NameProject(operation) => change.name_project(operation)?,
        };
        if let Err(error) = outcome {
            return Ok(Err(Refusal { error, done }));
        }
    }
    Ok(Ok(()))
}

/// What a record says.
const RECORD: &str = "SELECT kind, body FROM record WHERE device = ? AND sequence_number = ?";

/// Adds records to a store, as one device and in one change.
struct Writer<'a> {
    insert: Statement<'a>,
    device: &'a str,
    /// The sequence number of the next record.
    next: u64,
    time: String,
}

impl<'a> Writer<'a> {
    fn new(change: &'a Connection, device: &'a str) -> Result<Writer<'a>> {
        Ok(Writer {
            next: change.query_row(
                "SELECT coalesce(max(sequence_number) + 1, 0) FROM record WHERE device = ?",
                [device],
                |row| row.get(0),
            )?,
            insert: change.prepare(
                "INSERT INTO record (device, sequence_number, kind, time, body)
                 VALUES (?, ?, ?, ?, ?)",
            )?,
            device,
            // Always to the millisecond, so that times are in order as text too.
            time: format!("{:.3}", Timestamp::now()),
        })
    }

    fn add(&mut self, record: &Record) -> Result<()> {
        let (kind, body) = record.write()?;
        let added = self
            .insert
            .execute((self.device, self.next, kind, &self.time, body))?;
        ensure!(added == 1, "The database took a record and did not add it.");
        self.next += 1;
        Ok(())
    }
}

/// Whether `record`, which is of `operation`, is in the store: a record made the thing that it makes, and
/// says the same. Of the end of a turn, whether the turn has ended.
fn is_recorded(
    db: &Connection,
    model: &Model,
    operation: &Operation,
    record: &Record,
) -> Result<bool> {
    let makes: AnyId = match operation {
        Operation::Harness(HarnessOperation::BeginSession(session)) => session.id.into(),
        Operation::Harness(HarnessOperation::BeginTurn(turn)) => turn.id.into(),
        Operation::Harness(HarnessOperation::AddItem(item)) => item.item.id.into(),
        Operation::Harness(HarnessOperation::EndTurn(end)) => return Ok(model.has_ended(end)),
        Operation::Thread(operation) => operation.id.into(),
        Operation::NameProject(operation) => operation.id.into(),
    };
    let Some((device, sequence_number)) = model.record_of(makes) else {
        return Ok(false);
    };
    let (kind, body) = record.write()?;
    let is_same = db.query_row(RECORD, (device, sequence_number), |row| {
        Ok(row.get_ref(0)?.as_str()? == kind && row.get_ref(1)?.as_str()? == body)
    })?;
    Ok(is_same)
}

/// The answer once a use of the store panicked. A change that was under way is not in the database.
fn failed<T>(_: PoisonError<T>) -> anyhow::Error {
    anyhow!("The server failed while it used the store. Restart it.")
}

/// The store as the server's async code reaches it, on threads that may wait for the disk.
pub struct Shared {
    // It goes before the store: its thread has ended then.
    snapshots: Schedule,
    // So does this.
    checks: Checks,
    archive: Arc<Archive>,
    store: Arc<Store>,
}

impl Shared {
    pub fn new(store: Store, snapshots: Snapshots) -> io::Result<Shared> {
        let every = snapshots.every;
        let snapshots = snapshots.start(&store)?;
        let store = Arc::new(store);
        let folder = store
            .path
            .parent()
            .expect("the store is in its data folder");
        let archive = Arc::new(Archive::of(folder));
        Ok(Shared {
            snapshots,
            checks: Checks::start(archive.clone(), store.clone(), every)?,
            archive,
            store,
        })
    }

    /// The store itself, for a thread that may wait for the disk.
    pub fn store(&self) -> Arc<Store> {
        self.store.clone()
    }

    /// How many operations on threads and projects were done, which tells whoever waits that there is another.
    pub fn placed(&self) -> watch::Receiver<u64> {
        self.store.placed.subscribe()
    }

    pub async fn status(&self) -> Result<StoreStatus> {
        let snapshot = self.snapshots.status();
        let archive = self.checks.status();
        let status = self.with(move |store| store.status(snapshot)).await?;
        Ok(StoreStatus { archive, ..status })
    }

    pub fn archive(&self) -> Arc<Archive> {
        self.archive.clone()
    }

    /// Brings the export up to date now.
    pub async fn export(&self) -> Result<api::Export> {
        let exporter = self.snapshots.exporter();
        self.with(move |_| exporter.take()).await
    }

    /// Adds to the export what it lacks.
    pub async fn update_export(&self) -> Result<api::Export> {
        let exporter = self.snapshots.exporter();
        self.with(move |_| exporter.update()).await
    }

    pub async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || work(&store))
            .await
            .context("The server failed while it used the store")?
    }
}

/// Whether `data_folder` has a store.
pub fn exists(data_folder: &Path) -> io::Result<bool> {
    path(data_folder).try_exists()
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
