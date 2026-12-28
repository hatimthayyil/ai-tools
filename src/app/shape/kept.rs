//! The threads that were read, held so that the next page of one does not read it again.
//!
//! `ai app` is left running, so this takes care of its memory. A thread is held without the words of its tool
//! calls and their outputs, which are most of it: a page that shows them reads them from the store, by where
//! they are in its files. The old copy of one that has changed
//! goes before the new one is made. And all reading is on one thread of its own: glibc keeps memory for each
//! thread that asks for it, so readings on many would take that many times as much.

use std::{
    collections::HashMap,
    fs, io, mem,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::SystemTime,
};

use ai_core::thread::{Id, Segment, view};
use anyhow::{Context, Result, anyhow, bail};
use app_core::ThreadId;
use jiff::Timestamp;
use serde_json::Value;

use crate::{
    file::{AtPath, pretty},
    harness::Harness,
    project::{PROJECTS, read_id},
    settings_file::Homes,
    thread::{
        Kind, Rows, Store, THREADS, check_name,
        shape::{FILES, Holder, Place, Shape, Spot, StoredItem, Words, item_id, shape},
    },
};

/// How many threads are held.
const HELD: usize = 3;

/// A thread that was read.
pub struct Read {
    pub thread: ThreadId,
    pub at: Timestamp,
    /// Without the words of its items: `items` has those that a page shows.
    pub shape: Shape,
    pub items: HashMap<Id, Shown>,
    pub places: HashMap<Id, Place>,
    /// The items that each item is linked with.
    pub links: HashMap<Id, Vec<Link>>,
    /// The misfits that stand before and after each item, by their numbers in the shape's list.
    pub before: HashMap<Id, Vec<usize>>,
    pub after: HashMap<Id, Vec<usize>>,
}

/// What a page shows of an item.
pub struct Shown {
    pub at: Timestamp,
    /// None if this ai does not know it.
    pub harness: Option<Harness>,
    pub says: Says,
}

pub enum Says {
    /// No tool call, and no output of one.
    Words(Kind),
    /// A tool call, and the item that has its output.
    Call { row: Row, output: Option<Id> },
    /// The output of a tool call, and the item that is the call.
    Output {
        row: Row,
        is_error: bool,
        call: Option<Id>,
    },
}

/// Where the words of an item are in the store: its number in a file.
pub struct Row {
    rows: Arc<Rows>,
    seq: u64,
}

impl Row {
    /// What item `id` says, which was at this place.
    pub fn read(&self, id: Id) -> Result<Kind> {
        let (source, kind) = self.rows.read(self.seq)?;
        if item_id(&source) != id {
            bail!("The store has changed since it was read, and has something else here.");
        }
        Ok(kind)
    }
}

/// The other end of a link.
#[derive(Clone, Copy)]
pub struct Link {
    pub other: Id,
    /// Whether it leads into the sidethread whose link it is.
    pub leads_in: bool,
}

/// A tool call and its output, with their words. One of the two can be missing.
#[derive(Default)]
pub struct Call {
    /// The tool's name, and what it was given.
    pub call: Option<(String, Value)>,
    /// What came of it, and whether it is an error.
    pub output: Option<(String, bool)>,
}

impl From<StoredItem> for Shown {
    fn from(StoredItem { item, rows, seq }: StoredItem) -> Shown {
        let row = Row { rows, seq };
        Shown {
            at: item.ts,
            harness: item.id.harness.parse().ok(),
            // [`pair`] tells the two of each other.
            says: match item.kind {
                Kind::ToolCall { .. } => Says::Call { row, output: None },
                Kind::ToolResult { is_error, .. } => Says::Output {
                    row,
                    is_error,
                    call: None,
                },
                kind => Says::Words(kind),
            },
        }
    }
}

/// The files that a thread is read from: their lengths, and when they last changed.
type Files = Vec<(PathBuf, u64, SystemTime)>;

/// The threads that are held. The one that was asked for last is the last.
#[derive(Default)]
struct Held(Mutex<Vec<(Files, Arc<Read>)>>);

impl Held {
    fn threads(&self) -> MutexGuard<'_, Vec<(Files, Arc<Read>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `thread`, if it was read from `files` as they are.
    fn get(&self, thread: &ThreadId, files: &Files) -> Option<Arc<Read>> {
        let mut threads = self.threads();
        let is_it = |(of, read): &(Files, Arc<Read>)| read.thread == *thread && of == files;
        let at = threads.iter().position(is_it)?;
        let held = threads.remove(at);
        let read = held.1.clone();
        threads.push(held);
        Some(read)
    }

    /// `thread` as it was read last, though it may have changed since.
    fn last(&self, thread: &ThreadId) -> Option<Arc<Read>> {
        let threads = self.threads();
        let is_it = |(_, read): &&(Files, Arc<Read>)| read.thread == *thread;
        threads.iter().find(is_it).map(|(_, read)| read.clone())
    }

    /// Lets go of `thread` as it was.
    fn let_go(&self, thread: &ThreadId) {
        self.threads().retain(|(_, read)| read.thread != *thread);
    }

    /// Holds a thread that was read, and lets go of those for which there is no more room.
    fn hold(&self, files: Files, read: Arc<Read>) {
        let mut threads = self.threads();
        threads.push((files, read));
        let too_many = threads.len().saturating_sub(HELD);
        threads.drain(..too_many);
    }
}

/// A thread to read, and where the answer goes.
type Ask = (ThreadId, PathBuf, mpsc::Sender<Result<Arc<Read>>>);

pub struct Kept {
    homes: Homes,
    held: Arc<Held>,
    asks: mpsc::Sender<Ask>,
}

impl Kept {
    /// Starts the thread that reads, which ends when this is dropped.
    pub fn new(homes: Homes) -> Kept {
        let held = Arc::new(Held::default());
        let (asks, asked) = mpsc::channel::<Ask>();
        let (own, of) = (held.clone(), homes.clone());
        thread::spawn(move || {
            for (thread, dir, answer) in asked {
                // After a panic there is no answer, and whoever waits for it is told so.
                let read = catch_unwind(AssertUnwindSafe(|| read(&of, &own, &thread, &dir)));
                if let Ok(read) = read {
                    // The page may be gone by now.
                    let _ = answer.send(read);
                }
                give_back();
            }
        });
        Kept { homes, held, asks }
    }

    /// The call `id` of `thread`, or the one whose output that is, and the thread. The words of an item never
    /// change. So the thread as it was read last will do if it has both, and one that grows is not read anew for
    /// each call that is opened. An output that it lacks can have come since. None if there is no such call.
    pub fn call(&self, thread: &ThreadId, id: Id) -> Result<Option<(Arc<Read>, Call)>> {
        if let Some(read) = self.held.last(thread)
            && let Ok(Some(call)) = read.call(id)
            && call.call.is_some()
            && call.output.is_some()
        {
            return Ok(Some((read, call)));
        }
        let Some(read) = self.read(thread)? else {
            return Ok(None);
        };
        let call = read.call(id)?;
        Ok(call.map(|call| (read, call)))
    }

    /// `thread`, read anew if its files have changed since. None if there is no such thread.
    pub fn read(&self, thread: &ThreadId) -> Result<Option<Arc<Read>>> {
        let ThreadId { project, name } = thread;
        // These come from an address, and are to lead nowhere else.
        let mut parts = Path::new(project).components();
        let is_folder = matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == project.as_str());
        if !is_folder || check_name(name).is_err() {
            return Ok(None);
        }
        let root = self.homes.repo.join(PROJECTS).join(project);
        let dir = root.join(THREADS).join(name);
        if !dir.is_dir() {
            return Ok(None);
        }
        if let Some(read) = self.held.get(thread, &files(&dir)?) {
            return Ok(Some(read));
        }
        let (answer, answered) = mpsc::channel();
        let failed = || {
            anyhow!("ai app failed while it read this thread. The terminal it runs in says where.")
        };
        let ask = (thread.clone(), dir, answer);
        self.asks.send(ask).map_err(|_| failed())?;
        answered.recv().map_err(|_| failed())?.map(Some)
    }
}

/// Reads `thread`, whose folder is `dir`, unless it was read while this waited its turn.
fn read(homes: &Homes, held: &Held, thread: &ThreadId, dir: &Path) -> Result<Arc<Read>> {
    // Before the reading, so that what changes during it is seen the next time.
    let files = files(dir)?;
    if let Some(read) = held.get(thread, &files) {
        return Ok(read);
    }
    held.let_go(thread);
    let read = Arc::new(Read::new(homes, thread)?);
    held.hold(files, read.clone());
    Ok(read)
}

/// Gives the memory that nothing uses back to the system, which glibc does not do by itself for what lies
/// between things that are in use.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it takes a number, and may be called from any thread at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The files of the thread in `dir` that its shape is made from.
fn files(dir: &Path) -> Result<Files> {
    let mut files = Files::new();
    let mut todo: Vec<PathBuf> = FILES.iter().map(|name| dir.join(name)).collect();
    while let Some(path) = todo.pop() {
        match fs::metadata(&path) {
            Ok(about) if about.is_dir() => {
                for entry in fs::read_dir(&path).at(&path)? {
                    todo.push(entry.at(&path)?.path());
                }
            }
            Ok(about) => files.push((path.clone(), about.len(), about.modified().at(&path)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).at(&path)?,
        }
    }
    files.sort();
    Ok(files)
}

impl Read {
    /// The call that `id` is, or that it is the output of, with the words of both. None if it is neither.
    fn call(&self, id: Id) -> Result<Option<Call>> {
        let (call, output) = match self.items.get(&id).map(|item| &item.says) {
            Some(Says::Call { output, .. }) => (Some(id), *output),
            Some(Says::Output { call, .. }) => (*call, Some(id)),
            _ => return Ok(None),
        };
        let mut both = Call::default();
        for id in [call, output].into_iter().flatten() {
            let says = self.items.get(&id).map(|item| &item.says);
            let Some(Says::Call { row, .. } | Says::Output { row, .. }) = says else {
                continue;
            };
            match row.read(id)? {
                Kind::ToolCall { name, input, .. } => both.call = Some((name, input)),
                Kind::ToolResult {
                    output, is_error, ..
                } => both.output = Some((output, is_error)),
                _ => {}
            }
        }
        Ok(Some(both))
    }

    fn new(homes: &Homes, thread: &ThreadId) -> Result<Read> {
        let at = Timestamp::now();
        let root = homes.repo.join(PROJECTS).join(&thread.project);
        let id = read_id(&root)?.with_context(|| {
            format!(
                "{} holds no id to say which project's it is.",
                pretty(&root)
            )
        })?;
        let store = Store::in_folder(homes, root, id.clone(), &homes.repo)?;
        let snapshot = store.existing(&thread.name)?.snapshot()?;
        let shape = shape(&snapshot, &id, &thread.name, Words::WithoutTools)?;
        Ok(Read::of(thread.clone(), at, shape))
    }

    fn of(thread: ThreadId, at: Timestamp, mut shape: Shape) -> Read {
        let pairs = pairs(&shape);
        let items = mem::take(&mut shape.items).into_iter();
        let mut items: HashMap<Id, Shown> = items.map(|(id, item)| (id, item.into())).collect();
        for (one, other) in pairs {
            for (id, of) in [(one, other), (other, one)] {
                if let Some(Shown {
                    says: Says::Call { output: pair, .. } | Says::Output { call: pair, .. },
                    ..
                }) = items.get_mut(&id)
                {
                    *pair = Some(of);
                }
            }
        }
        let_go_of_words(&mut shape);
        let places = shape.places();
        let mut links: HashMap<Id, Vec<Link>> = HashMap::new();
        for sidethread in &shape.thread.sidethreads {
            for &(one, other) in &sidethread.links {
                for (id, other) in [(one, other), (other, one)] {
                    let place = places.get(&other).map(|place| place.holder);
                    let leads_in = place == Some(Holder::Sidethread(sidethread.id));
                    links.entry(id).or_default().push(Link { other, leads_in });
                }
            }
        }
        let (mut before, mut after) = (HashMap::new(), HashMap::new());
        for (n, misfit) in shape.misfits.iter().enumerate() {
            let (side, id) = match misfit.spot {
                Some(Spot::Before(id)) => (&mut before, id),
                Some(Spot::After(id)) => (&mut after, id),
                None => continue,
            };
            side.entry(id).or_insert_with(Vec::new).push(n);
        }
        Read {
            thread,
            at,
            items,
            places,
            links,
            before,
            after,
            shape,
        }
    }
}

/// Each tool call of a thread and its output, by the name that the harness gives them both. A session can
/// have the output of a call that the one before it on the branch made.
fn pairs(shape: &Shape) -> Vec<(Id, Id)> {
    let thread = &shape.thread;
    let sidethreads = thread.sidethreads.iter();
    let sidethreads = sidethreads.map(|s| vec![&s.segment]);
    let deleted = thread.deleted_branches.iter().map(|(_, branch)| branch);
    let branches = thread.branches.values().chain(deleted);
    let branches = branches.map(|branch| view(&thread.trunk, branch).collect());
    let mut pairs = Vec::new();
    for segments in branches.chain(sidethreads) {
        let segments: Vec<&Segment> = segments;
        let mut calls: HashMap<&str, Id> = HashMap::new();
        let turns = segments.iter().flat_map(|segment| &segment.turns);
        for id in turns.flat_map(|turn| &turn.items).map(|item| item.id) {
            match shape.items.get(&id).map(|stored| &stored.item.kind) {
                Some(Kind::ToolCall { id: name, .. }) => {
                    calls.insert(name, id);
                }
                Some(Kind::ToolResult { id: name, .. }) => {
                    // Of a second output the call is not told; that one stands alone.
                    pairs.extend(calls.remove(&**name).map(|call| (call, id)));
                }
                _ => {}
            }
        }
    }
    pairs
}

/// Empties the contents of a thread's items.
fn let_go_of_words(shape: &mut Shape) {
    let thread = &mut shape.thread;
    let trunk = thread.trunk.iter_mut().map(|landed| &mut landed.segment);
    let deleted = thread.deleted_branches.iter_mut().map(|(_, b)| b);
    let branches = thread.branches.values_mut().chain(deleted);
    let stacks = branches.flat_map(|branch| &mut branch.stack);
    let sidethreads = thread.sidethreads.iter_mut().map(|s| &mut s.segment);
    let segments: Vec<&mut Segment> = trunk.chain(stacks).chain(sidethreads).collect();
    for turn in segments.into_iter().flat_map(|segment| &mut segment.turns) {
        for item in &mut turn.items {
            item.content = String::new();
        }
    }
}
