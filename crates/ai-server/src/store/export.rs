//! The complete export: every record as a line of text, compressed, from which the store can be rebuilt
//! without `ai`. `README.md` beside this file says how; each export carries it.
//!
//! It is compressed so that a program that searches the disk does not come across what the records say.
//! [`write_text`] writes it as plain text, where the user asks for that.
//!
//! The export only grows. A snapshot brings it up to date and notes, with the date, how far each
//! device's records reached.

pub mod gzip;

use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock, PoisonError},
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use jiff::Timestamp;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{SCHEMA, Store, damage_note, damage_of, reached, reader};
use crate::api::{Export, SnapshotStatus};

const README: &str = include_str!("README.md");
const IMPORT: &str = include_str!("import.sql");
const LOAD: &str = include_str!("load.sql");

/// The file that marks a folder as an export. Whoever writes the export holds it locked.
const MARK: &str = "ai-export.lock";

/// What the name of a device's file ends in, after the device.
const SUFFIX: &str = ".jsonl.gz";

/// How a snapshot's file is named: by its time, so that their order is that of the snapshots.
const NAME: &str = "%Y%m%dT%H%M%SZ.json";

/// How often the server looks whether a snapshot is due. It cannot sleep until then: a sleeping computer
/// stops the clock that sleep goes by.
pub const LOOK: Duration = Duration::from_secs(60);
/// After how many steps of SQLite's an [`Exporter`] looks whether it is to stop.
const STEPS: i32 = 1000;
/// How long the server waits after a snapshot failed.
const RETRY: Duration = Duration::from_secs(10 * 60);
/// How often it looks whether the export is free to be written to.
const POLL: Duration = Duration::from_millis(50);

/// Where the export goes, and how often a snapshot brings it up to date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshots {
    pub folder: PathBuf,
    pub every: Duration,
}

impl Snapshots {
    /// Takes a snapshot of `store` whenever one is due, on a thread of its own, until the [`Schedule`] is
    /// dropped.
    pub(crate) fn start(self, store: &Store) -> io::Result<Schedule> {
        let exporter = Arc::new(Exporter::of(store, self.folder));
        let status = Arc::new(Mutex::default());
        let thread = {
            let (exporter, status) = (exporter.clone(), status.clone());
            thread::Builder::new()
                .name("snapshots".to_owned())
                .spawn(move || exporter.keep_up(self.every, &status))?
        };
        Ok(Schedule {
            exporter,
            status,
            thread: Some(thread),
        })
    }
}

/// The snapshots of a store that are taken as they come due, and those taken on request.
pub struct Schedule {
    exporter: Arc<Exporter>,
    status: Arc<Mutex<SnapshotStatus>>,
    /// `None` once its end has been waited for.
    thread: Option<JoinHandle<()>>,
}

impl Schedule {
    pub fn exporter(&self) -> Arc<Exporter> {
        self.exporter.clone()
    }

    /// How the last snapshot went.
    pub fn status(&self) -> SnapshotStatus {
        let status = self.status.lock();
        status.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// It cuts off a snapshot under way, and one on request too, and waits for the thread's end.
impl Drop for Schedule {
    fn drop(&mut self) {
        self.exporter.stop.tell();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("The thread that takes snapshots had failed.");
        }
    }
}

/// Tells an [`Exporter`] to stop, whether it works or waits.
#[derive(Default)]
pub struct Stop {
    is_told: Mutex<bool>,
    told: Condvar,
}

impl Stop {
    pub fn tell(&self) {
        *self.is_told.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.told.notify_all();
    }

    /// Waits for `time`, or until it is told, and says whether it is.
    pub fn wait(&self, time: Duration) -> bool {
        let is_told = self.is_told.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self
            .told
            .wait_timeout_while(is_told, time, |is_told| !*is_told);
        *waited.unwrap_or_else(PoisonError::into_inner).0
    }

    pub fn is_told(&self) -> bool {
        self.wait(Duration::ZERO)
    }
}

/// A line of the export: a record.
#[derive(Serialize)]
struct Line<'a> {
    device: &'a str,
    sequence_number: u64,
    kind: &'a str,
    time: &'a str,
    body: &'a RawValue,
}

/// How far the export reached at a time.
#[derive(Serialize, Deserialize)]
struct Snapshot {
    time: Timestamp,
    /// The last sequence number of each device.
    reached: BTreeMap<String, u64>,
}

/// How much of what the export holds is compared with the store before more is added.
#[derive(Clone, Copy)]
enum Compared {
    Whole,
    /// The last member of each file, and what was cut off after it.
    End,
}

/// The number of a line of the export.
#[derive(Deserialize)]
struct Numbered {
    sequence_number: u64,
}

/// Writes the export of a store to a folder.
pub struct Exporter {
    store: PathBuf,
    folder: PathBuf,
    /// Set once the store is found damaged. The store adds nothing from then on.
    damage: Arc<OnceLock<String>>,
    stop: Arc<Stop>,
}

impl Exporter {
    pub fn of(store: &Store, folder: PathBuf) -> Exporter {
        Exporter {
            store: store.path.clone(),
            folder,
            damage: store.damage.clone(),
            stop: Arc::default(),
        }
    }

    /// Takes a snapshot whenever one is due, and notes in `status` how it went, until told to stop.
    fn keep_up(&self, every: Duration, status: &Mutex<SnapshotStatus>) {
        loop {
            let now = Timestamp::now();
            let outcome = self.is_due(every, now).and_then(|is_due| {
                if is_due {
                    self.take().map(Some)
                } else {
                    Ok(None)
                }
            });
            // What fails then was cut off.
            if self.stop.is_told() {
                return;
            }
            let last = self.last(now);
            let mut status = status.lock().unwrap_or_else(PoisonError::into_inner);
            if let Ok(last) = last {
                status.last = last;
            }
            let wait = match outcome {
                Ok(taken) => {
                    status.failure = None;
                    if let Some(taken) = taken {
                        status.last = Some(taken.time);
                        status.strays = taken.strays;
                    }
                    LOOK.min(every)
                }
                Err(e) => {
                    eprintln!("The snapshot failed: {e:#}");
                    status.failure = Some(format!("{e:#}"));
                    RETRY
                }
            };
            drop(status);
            if self.stop.wait(wait) {
                return;
            }
        }
    }

    /// Brings the export up to date with the store. Cut off, it leaves an export that the next one
    /// completes.
    ///
    /// It first looks through the whole store for damage, and then compares all that the export holds
    /// with it. Each is the only check on what the other has kept.
    pub fn take(&self) -> Result<Export> {
        self.bring_up_to_date()
            .with_context(|| format!("Cannot bring {} up to date", self.folder.display()))
    }

    fn bring_up_to_date(&self) -> Result<Export> {
        let mut db = self.reader()?;
        self.look_for_damage(&*db.transaction()?)?;

        let _held = self.hold()?;
        // What this reads is the store at one moment, whatever is added meanwhile. It begins once the export
        // is held, as another may have added newer records before.
        let view = db.transaction()?;
        let reached = reached(&view)?;
        let time = Timestamp::now();
        let strays = self.add(&view, &reached, Compared::Whole)?;
        let snapshots = snapshots(&self.folder);
        make_folder(&snapshots)?;
        let snapshot = serde_json::to_string(&Snapshot { time, reached })? + "\n";
        put(&snapshots.join(time.strftime(NAME).to_string()), &snapshot)?;
        Ok(Export {
            folder: self.folder.clone(),
            time,
            strays,
        })
    }

    /// Adds to the export what it lacks, without a snapshot. It compares only the end of the export with
    /// the store and looks for no damage, so that it can be asked for often; the next snapshot does both.
    /// An export that has no snapshot yet gets one.
    pub fn update(&self) -> Result<Export> {
        if let Some(damage) = self.damage.get() {
            bail!(damage.clone());
        }
        if self.last(Timestamp::now())?.is_none() {
            return self.take();
        }
        self.add_new()
            .with_context(|| format!("Cannot add to {}", self.folder.display()))
    }

    fn add_new(&self) -> Result<Export> {
        let mut db = self.reader()?;
        let _held = self.hold()?;
        let view = db.transaction()?;
        let reached = reached(&view)?;
        let time = Timestamp::now();
        Ok(Export {
            folder: self.folder.clone(),
            time,
            strays: self.add(&view, &reached, Compared::End)?,
        })
    }

    /// A connection to the store that is cut off, with an error, when this is told to stop: all that takes
    /// long here is between the steps of a query.
    fn reader(&self) -> Result<Connection> {
        let mut db = reader(&self.store)?;
        let stop = self.stop.clone();
        db.progress_handler(STEPS, Some(move || stop.is_told()))?;
        Ok(db)
    }

    /// Adds to the export, which is held, what `view` has and it lacks. Gives the files in the folder of
    /// records that are of no export.
    fn add(
        &self,
        view: &Connection,
        reached: &BTreeMap<String, u64>,
        compared: Compared,
    ) -> Result<Vec<PathBuf>> {
        let records = records(&self.folder);
        make_folder(&records)?;
        let strays = strays(&records, reached)?;
        put(&self.folder.join("README.md"), README)?;
        let rebuild = format!(".bail on\nBEGIN;\n\n{SCHEMA}{IMPORT}{LOAD}\nCOMMIT;\n");
        put(&self.folder.join("rebuild.sql"), &rebuild)?;
        for device in reached.keys() {
            let path = records.join(format!("{device}{SUFFIX}"));
            append(view, device, &path, compared)
                .with_context(|| format!("Cannot add to {}", path.display()))?;
        }
        Ok(strays)
    }

    /// Fails if the store is damaged, and has it take no more records, also after a restart.
    fn look_for_damage(&self, view: &Connection) -> Result<()> {
        if let Some(damage) = damage_of(view)? {
            let _ = self.damage.set(damage.clone());
            let note = damage_note(&self.store);
            fs::write(&note, &damage)
                .with_context(|| format!("{damage}. Cannot note it in {}", note.display()))?;
            bail!(damage);
        }
        Ok(())
    }

    /// Locks the folder, which it makes if there is none. Refuses one that holds other files.
    fn hold(&self) -> Result<File> {
        make_folder(&self.folder)?;
        let mark = self.folder.join(MARK);
        if !mark.try_exists()? {
            ensure!(
                fs::read_dir(&self.folder)?.next().is_none(),
                "It holds files that are of no export. Name an empty folder, or one that is not there \
                 yet."
            );
        }
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&mark)?;
        // Another snapshot of this server may hold it, or one of another process.
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => {
                    ensure!(!self.stop.wait(POLL), "The server stops.");
                }
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }

    pub(super) fn is_due(&self, every: Duration, now: Timestamp) -> Result<bool> {
        Ok(match self.last(now)? {
            Some(last) => {
                Duration::try_from(now.duration_since(last)).is_ok_and(|since| since >= every)
            }
            None => true,
        })
    }

    /// The time of the last snapshot. One of a time still to come was taken by a clock that was wrong,
    /// and does not count.
    fn last(&self, now: Timestamp) -> Result<Option<Timestamp>> {
        let snapshots = snapshots(&self.folder);
        let now = now.strftime(NAME).to_string();
        let mut last = None;
        for path in files(&snapshots)? {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.ends_with(".json") && *name <= *now {
                last = last.max(Some(path));
            }
        }
        last.map(|path| {
            let cannot = || format!("Cannot read the snapshot {}", path.display());
            let text = fs::read(&path).with_context(cannot)?;
            let snapshot: Snapshot = serde_json::from_slice(&text).with_context(cannot)?;
            Ok(snapshot.time)
        })
        .transpose()
    }
}

/// Refuses a store that lacks records which the export in `folder` holds: it is an older copy, or a new
/// store in place of one that was lost. `reached` is how far the store's records go.
///
/// It reads the end of each file. That the rest is alike is for a snapshot to see, and so is damage.
pub fn refuse_older_store(folder: &Path, reached: &BTreeMap<String, u64>) -> Result<()> {
    for path in files(&records(folder))? {
        let Some(device) = device_of(&path) else {
            continue;
        };
        let last = match last_line(&path) {
            Err(e) if is_damage(&e) => continue,
            last => last.with_context(|| format!("Cannot read {}", path.display()))?,
        };
        let Some(Ok(last)) = last.map(|line| serde_json::from_slice::<Numbered>(&line)) else {
            continue;
        };
        let (folder, last) = (folder.display(), last.sequence_number);
        match reached.get(device) {
            Some(store) => ensure!(
                *store >= last,
                "The store is older than its export in {folder}. The export has the records of {device} \
                 up to number {last}, and the store up to {store}. Only the export holds the rest: keep \
                 it, and rebuild the store from it, as its README.md says."
            ),
            None => bail!(
                "The export in {folder} has records of {device}, and the store has none of them. If the \
                 store was lost or is an older copy, only the export holds them: keep it, and rebuild \
                 the store from it, as its README.md says. If the export is of another store, name \
                 another folder under [snapshots] in ai.toml."
            ),
        }
    }
    Ok(())
}

/// Adds the records of `device` that the file at `path` does not have yet, after seeing that those of it
/// that are `compared` are the store's. A member that was cut off gives way to a whole one.
fn append(db: &Connection, device: &str, path: &Path, compared: Compared) -> Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    let (end, next) = compare(db, device, &file, compared)?;
    if file.metadata()?.len() > end {
        file.set_len(end)?;
    }
    let mut out = gzip::Writer::new(&file);
    each_line(db, device, next, |_, line| {
        out.add(line)?;
        Ok(true)
    })?;
    out.finish()?;
    file.sync_all()?;
    Ok(())
}

/// Sees that what `file` holds, as much of it as is `compared`, is the store's. Gives where the last whole
/// member of the file ends, and the number of the first record that is not in one.
fn compare(db: &Connection, device: &str, file: &File, compared: Compared) -> Result<(u64, u64)> {
    // Also where all is compared, as reading the text does not tell of a wrong length.
    let last = gzip::last_member(file).context("It is damaged")?;
    let from = match compared {
        Compared::Whole => 0,
        Compared::End => last,
    };
    let first = match from {
        0 => 0,
        from => first_number(file, from).context("It is damaged at its end")?,
    };
    let mut there = gzip::Reader::new(file, from)?;
    let mut held = Vec::new();
    // Where in the text the next line begins.
    let mut at = 0;
    let mut first_open = first;
    let ended = each_line(db, device, first, |sequence_number, line| {
        held.clear();
        (&mut there)
            .take(line.len() as u64)
            .read_to_end(&mut held)
            .with_context(|| format!("It is damaged at record {sequence_number}"))?;
        ensure!(
            line.starts_with(&held),
            "Record {sequence_number} is not in it as the store has it. One of the two is damaged, or \
             they are not of one store. Neither was changed."
        );
        if there.whole().in_text == at {
            first_open = sequence_number;
        }
        at += line.len() as u64;
        let is_whole = held.len() == line.len();
        ensure!(
            is_whole || held.is_empty() || there.is_cut_off(),
            "It ends within record {sequence_number}, and was not cut off there. Neither was changed."
        );
        Ok(is_whole)
    })?;
    if let Some(count) = ended {
        ensure!(
            there
                .read(&mut [0])
                .context("It is damaged after its last record")?
                == 0,
            "It holds more than the store. Keep it: it may be the only one with those records. Neither \
             was changed."
        );
        if there.whole().in_text == at {
            first_open = count;
        }
    }
    Ok((there.whole().in_file, first_open))
}

/// The number of the first record in the member of `file` that begins at `at`.
fn first_number(file: &File, at: u64) -> Result<u64> {
    let mut line = Vec::new();
    BufReader::new(gzip::Reader::new(file, at)?).read_until(b'\n', &mut line)?;
    Ok(serde_json::from_slice::<Numbered>(&line)?.sequence_number)
}

/// Gives `each` the records of `device` from the number `first` on, as lines of the export, until it says
/// `false`. The number that would come next, where it never did.
fn each_line(
    db: &Connection,
    device: &str,
    first: u64,
    mut each: impl FnMut(u64, &[u8]) -> Result<bool>,
) -> Result<Option<u64>> {
    let mut select = db.prepare(
        "SELECT sequence_number, kind, time, body FROM record
         WHERE device = ? AND sequence_number >= ? ORDER BY sequence_number",
    )?;
    let mut rows = select.query((device, first))?;
    let mut next = first;
    while let Some(row) = rows.next()? {
        let sequence_number: u64 = row.get(0)?;
        ensure!(
            sequence_number == next,
            "The store is damaged: record {next} of {device} is missing."
        );
        let mut line = serde_json::to_vec(&Line {
            device,
            sequence_number,
            kind: row.get_ref(1)?.as_str()?,
            time: row.get_ref(2)?.as_str()?,
            body: serde_json::from_str(row.get_ref(3)?.as_str()?)?,
        })?;
        line.push(b'\n');
        if !each(sequence_number, &line)? {
            return Ok(None);
        }
        next += 1;
    }
    Ok(Some(next))
}

/// Whether `e` says that a file is no whole gzip, not that it could not be read.
fn is_damage(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData
    )
}

/// The last line of a device's file that has its line break, without it.
fn last_line(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = File::open(path)?;
    let mut text = BufReader::new(gzip::Reader::new(&file, gzip::last_member(&file)?)?);
    let mut last = None;
    loop {
        let mut line = Vec::new();
        text.read_until(b'\n', &mut line)?;
        if line.pop() != Some(b'\n') {
            return Ok(last);
        }
        last = Some(line);
    }
}

/// Writes the records of the export in the folder `export` to the folder `to` as plain text, a file for
/// each device. It refuses a folder that holds something.
pub fn write_text(export: &Path, to: &Path) -> Result<()> {
    let _held = hold_to_read(export)?;
    make_folder(to)?;
    ensure!(
        files(to)?.is_empty(),
        "{} holds files. Name an empty folder, or one that is not there yet.",
        to.display()
    );
    for path in files(&records(export))? {
        let Some(device) = device_of(&path) else {
            continue;
        };
        let text = to.join(format!("{device}.jsonl"));
        let cannot = || format!("Cannot write {} to {}", path.display(), text.display());
        let file = File::open(&path).with_context(cannot)?;
        let mut from = gzip::Reader::new(&file, 0).with_context(cannot)?;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&text)
            .with_context(cannot)?;
        io::copy(&mut from, &mut out).with_context(cannot)?;
        ensure!(!from.is_cut_off(), "{} was cut off.", path.display());
    }
    Ok(())
}

/// Keeps the export in `folder` from being written to as long as what it gives is held.
pub fn hold_to_read(folder: &Path) -> Result<File> {
    let mark = folder.join(MARK);
    let cannot = || format!("Cannot lock {}", mark.display());
    let file = File::open(&mark).with_context(cannot)?;
    file.lock_shared().with_context(cannot)?;
    Ok(file)
}

/// [`hold_to_read`] without waiting: `None` while the export is written to, or where there is none.
pub fn try_hold_to_read(folder: &Path) -> Result<Option<File>> {
    let mark = folder.join(MARK);
    let cannot = || format!("Cannot lock {}", mark.display());
    let file = match File::open(&mark) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file.with_context(cannot)?,
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e).with_context(cannot),
    }
}

/// What is in the folder of records and is no file of a device's. Refuses the file of a device that the
/// store has no records of.
fn strays(records: &Path, reached: &BTreeMap<String, u64>) -> Result<Vec<PathBuf>> {
    let (of_devices, strays): (Vec<PathBuf>, _) = files(records)?
        .into_iter()
        .partition(|path| device_of(path).is_some());
    let other = of_devices
        .iter()
        .find(|path| device_of(path).is_some_and(|device| !reached.contains_key(device)));
    if let Some(other) = other {
        bail!(
            "The store has none of the records in {}. The export is of another store, or this store \
             lost them. Keep it: it may be the only one with those records.",
            other.display()
        );
    }
    Ok(strays)
}

/// The device whose records the file at `path` holds, by its name.
fn device_of(path: &Path) -> Option<&str> {
    path.file_name()?
        .to_str()?
        .strip_suffix(SUFFIX)
        .filter(|name| name.starts_with("device_"))
}

fn records(folder: &Path) -> PathBuf {
    folder.join("records")
}

fn snapshots(folder: &Path) -> PathBuf {
    folder.join("snapshots")
}

/// The paths of what is in `folder`; none if it is not there.
fn files(folder: &Path) -> Result<Vec<PathBuf>> {
    let cannot = || format!("Cannot read {}", folder.display());
    match fs::read_dir(folder) {
        Ok(files) => files
            .map(|file| Ok(file.with_context(cannot)?.path()))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(cannot),
    }
}

fn make_folder(path: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("Cannot make {}", path.display()))
}

/// Has the file at `path` hold `text`. It is replaced whole, and only if it holds something else.
fn put(path: &Path, text: &str) -> Result<()> {
    let cannot = || format!("Cannot write {}", path.display());
    match fs::read(path) {
        Ok(held) if held == text.as_bytes() => return Ok(()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e).with_context(cannot),
        _ => {}
    }
    let aside = path.with_extension("new");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&aside)
        .with_context(cannot)?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&aside, path))
        .with_context(cannot)
}
