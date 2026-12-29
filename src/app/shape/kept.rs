//! The threads that were read, held so that the next page of one does not read it again. One that has grown is
//! brought on by what is new in its files, where that is enough ([`Growth`]), and else read anew.
//!
//! `ai app` is left running, so this takes care of its memory. A thread is held without the words of its tool
//! calls and their outputs, which are most of it: a page that shows them reads them from the store, by where
//! they are in its files. The old copy of one that is read anew goes before the new one is made. And all
//! reading is on one thread of its own: glibc keeps memory for each thread that asks for it, so readings on
//! many would take that many times as much.

use std::{
    collections::HashMap,
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, mpsc},
    thread,
};

use ai_core::thread_v1::{self as core, Id, Segment, view};
use anyhow::{Context, Result, anyhow, bail};
use app_core::ThreadId;
use jiff::Timestamp;
use serde_json::Value;

use super::{files::Files, watch::Watched};
use crate::{
    file::pretty,
    harness::Harness,
    project::{PROJECTS, read_id},
    settings_file::Homes,
    thread::{
        Kind, Rows, Store, THREADS, check_name,
        shape::{Growth, Holder, NewItem, Place, Shape, Spot, StoredItem, growing, item_id},
    },
};

/// How many threads are held, so that the pages that are opened next find them.
const HELD: usize = 3;

/// How many are held while pages follow them: with one that is let go, each of its changes would be a reading of
/// the whole. A browser has six connections to a server, and each page that follows takes one; the seventh is
/// for one that is opened. The largest thread takes about 55 MB, so that seven like it take about 400.
const FOLLOWED: usize = 7;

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
    /// The tool calls that have no output yet, by where they are and what the harness calls them.
    waiting: Waiting,
    growth: Growth,
}

type Waiting = HashMap<(Holder, String), Id>;

/// A thread that is held. It stays as it is while a page is drawn from it, and can have grown by the next.
#[derive(Clone)]
pub struct Shared(pub Arc<RwLock<Read>>);

impl Shared {
    pub fn get(&self) -> RwLockReadGuard<'_, Read> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }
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
    /// The number of that sidethread. An item can be linked in several, and has their links in their order.
    sidethread: usize,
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

/// A thread that is held, and the files that it was read from, as they were.
struct Known {
    thread: ThreadId,
    files: Files,
    read: Shared,
}

/// The threads that are held.
struct Held {
    /// The one that was asked for last is the last.
    threads: Mutex<Vec<Known>>,
    watched: Arc<Watched>,
}

impl Held {
    fn threads(&self) -> MutexGuard<'_, Vec<Known>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `thread`, if it was read from `files` as they are.
    fn get(&self, thread: &ThreadId, files: &Files) -> Option<Shared> {
        let mut threads = self.threads();
        let is_it = |known: &Known| known.thread == *thread && known.files == *files;
        let at = threads.iter().position(is_it)?;
        let known = threads.remove(at);
        let read = known.read.clone();
        threads.push(known);
        Some(read)
    }

    /// `thread` as it was read last, though it may have changed since.
    fn last(&self, thread: &ThreadId) -> Option<Shared> {
        let threads = self.threads();
        let known = threads.iter().find(|known| known.thread == *thread);
        known.map(|known| known.read.clone())
    }

    /// Lets go of `thread` as it was.
    fn take(&self, thread: &ThreadId) -> Option<Known> {
        let mut threads = self.threads();
        let at = threads.iter().position(|known| known.thread == *thread)?;
        Some(threads.remove(at))
    }

    /// Holds a thread that was read, and lets go of those for which there is no more room.
    fn hold(&self, known: Known) {
        let mut threads = self.threads();
        threads.push(known);
        self.make_room(&mut threads);
    }

    /// Lets go of the oldest threads for which there is no room. The last one is about to be shown, and stays.
    fn make_room(&self, threads: &mut Vec<Known>) {
        for (is_followed, most) in [(false, HELD), (true, FOLLOWED)] {
            let mut too_many = threads.len().saturating_sub(most);
            let mut later = threads.len();
            threads.retain(|known| {
                later -= 1;
                let is_let_go = too_many > 0
                    && later > 0
                    && self.watched.is_followed(&known.thread) == is_followed;
                too_many -= usize::from(is_let_go);
                !is_let_go
            });
        }
    }
}

/// A thread to read, and where the answer goes.
type Ask = (ThreadId, PathBuf, mpsc::Sender<Result<Shared>>);

pub struct Kept {
    homes: Homes,
    held: Arc<Held>,
    asks: mpsc::Sender<Ask>,
}

impl Kept {
    /// Starts the thread that reads, which ends when this is dropped.
    pub fn new(homes: Homes, watched: Arc<Watched>) -> Kept {
        let held = Arc::new(Held {
            threads: Mutex::default(),
            watched,
        });
        let (asks, asked) = mpsc::channel::<Ask>();
        let (own, of) = (held.clone(), homes.clone());
        thread::spawn(move || {
            for (thread, dir, answer) in asked {
                // After a panic there is no answer, and whoever waits for it is told so.
                let brought = catch_unwind(AssertUnwindSafe(|| bring_on(&own, &thread, &dir)));
                if let Ok(Ok(Some(read))) = brought {
                    // The page may be gone by now.
                    let _ = answer.send(Ok(read));
                    continue;
                }
                let read = catch_unwind(AssertUnwindSafe(|| read(&of, &own, &thread, &dir)));
                if let Ok(read) = read {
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
    pub fn call(&self, thread: &ThreadId, id: Id) -> Result<Option<(Shared, Call)>> {
        let last = self.held.last(thread);
        let call = last.as_ref().map(|read| read.get().call(id));
        if let Some(read) = last
            && let Some(Ok(Some(call))) = call
            && call.call.is_some()
            && call.output.is_some()
        {
            return Ok(Some((read, call)));
        }
        let Some(read) = self.read(thread)? else {
            return Ok(None);
        };
        let call = read.get().call(id)?;
        Ok(call.map(|call| (read, call)))
    }

    /// Lets go of what was held because a page followed it, once none does.
    pub fn make_room(&self) {
        let (before, after) = {
            let mut threads = self.held.threads();
            let before = threads.len();
            self.held.make_room(&mut threads);
            (before, threads.len())
        };
        if after < before {
            give_back();
        }
    }

    /// The folder of `thread` in the store. None if there is no such thread.
    pub fn dir(&self, thread: &ThreadId) -> Option<PathBuf> {
        let ThreadId { project, name } = thread;
        // These come from an address, and are to lead nowhere else.
        let mut parts = Path::new(project).components();
        let is_folder = matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == project.as_str());
        if !is_folder || check_name(name).is_err() {
            return None;
        }
        let root = self.homes.repo.join(PROJECTS).join(project);
        Some(root.join(THREADS).join(name)).filter(|dir| dir.is_dir())
    }

    /// `thread`, brought on or read anew if its files have changed since. None if there is no such thread.
    pub fn read(&self, thread: &ThreadId) -> Result<Option<Shared>> {
        let Some(dir) = self.dir(thread) else {
            return Ok(None);
        };
        if let Some(read) = self.held.get(thread, &Files::of(&dir)?) {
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

/// `thread`, whose folder is `dir`, if it was read or brought on while this waited its turn, or if what its
/// files have at their ends is all that is new. Else it is held no more, and is to be read.
fn bring_on(held: &Held, thread: &ThreadId, dir: &Path) -> Result<Option<Shared>> {
    // Before the reading, so that what changes during it is seen the next time.
    let files = Files::of(dir)?;
    if let Some(read) = held.get(thread, &files) {
        return Ok(Some(read));
    }
    let Some(Known {
        files: before,
        read,
        ..
    }) = held.take(thread)
    else {
        return Ok(None);
    };
    let Some(longer) = before.longer_in(&files) else {
        return Ok(None);
    };
    let is_whole = {
        let mut read = read.0.write().unwrap_or_else(PoisonError::into_inner);
        read.take_in(&longer)?
    };
    if !is_whole {
        return Ok(None);
    }
    held.hold(Known {
        thread: thread.clone(),
        files,
        read: read.clone(),
    });
    Ok(Some(read))
}

/// Reads `thread`, whose folder is `dir`.
fn read(homes: &Homes, held: &Held, thread: &ThreadId, dir: &Path) -> Result<Shared> {
    let files = Files::of(dir)?;
    let read = Shared(Arc::new(RwLock::new(Read::new(homes, thread)?)));
    held.hold(Known {
        thread: thread.clone(),
        files,
        read: read.clone(),
    });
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
        let (shape, growth) = growing(&snapshot, &id, &thread.name)?;
        Ok(Read::of(thread.clone(), at, shape, growth))
    }

    fn of(thread: ThreadId, at: Timestamp, mut shape: Shape, growth: Growth) -> Read {
        let (pairs, waiting) = pairs(&shape);
        let items = mem::take(&mut shape.items).into_iter();
        let mut read = Read {
            places: shape.places(),
            thread,
            at,
            items: items.map(|(id, item)| (id, item.into())).collect(),
            links: HashMap::new(),
            before: HashMap::new(),
            after: HashMap::new(),
            waiting,
            growth,
            shape,
        };
        for (call, output) in pairs {
            read.pair(call, output);
        }
        let sidethreads = read.shape.thread.sidethreads.iter();
        let links: Vec<(usize, core::Link)> = (0..)
            .zip(sidethreads)
            .flat_map(|(n, s)| s.links.iter().map(move |&link| (n, link)))
            .collect();
        for (sidethread, link) in links {
            read.link(sidethread, link);
        }
        read.mark(0);
        read
    }

    /// Takes in what the files at `longer` have at their ends. False if the thread is to be read anew.
    fn take_in(&mut self, longer: &[PathBuf]) -> Result<bool> {
        let misfits = self.shape.misfits.len();
        let Some(new) = self.growth.take_in(&mut self.shape, longer)? else {
            return Ok(false);
        };
        self.at = Timestamp::now();
        for NewItem { id, item, after } in new.items {
            let Some(place) = self.places.get(&after) else {
                return Ok(false);
            };
            let place = place.next(item.item.kind.opens());
            self.places.insert(id, place);
            let call = match &item.item.kind {
                Kind::ToolCall { id: name, .. } => {
                    self.waiting.insert((place.holder, name.clone()), id);
                    None
                }
                Kind::ToolResult { id: name, .. } => {
                    self.waiting.remove(&(place.holder, name.clone()))
                }
                _ => None,
            };
            self.items.insert(id, item.into());
            if let Some(call) = call {
                self.pair(call, id);
            }
        }
        for (sidethread, link) in new.links {
            let mut sidethreads = self.shape.thread.sidethreads.iter();
            if let Some(sidethread) = sidethreads.position(|s| s.id == sidethread) {
                self.link(sidethread, link);
            }
        }
        self.mark(misfits);
        Ok(true)
    }

    /// Tells a call and its output of each other.
    fn pair(&mut self, call: Id, output: Id) {
        for (id, of) in [(call, output), (output, call)] {
            if let Some(Shown {
                says: Says::Call { output: pair, .. } | Says::Output { call: pair, .. },
                ..
            }) = self.items.get_mut(&id)
            {
                *pair = Some(of);
            }
        }
    }

    /// Tells the two items of a link of each other. It is the last one yet of the sidethread with this number.
    fn link(&mut self, sidethread: usize, (one, other): core::Link) {
        let own = self.shape.thread.sidethreads[sidethread].id;
        for (id, other) in [(one, other), (other, one)] {
            let place = self.places.get(&other).map(|place| place.holder);
            let leads_in = place == Some(Holder::Sidethread(own));
            let links = self.links.entry(id).or_default();
            let before = links.partition_point(|link| link.sidethread <= sidethread);
            let link = Link {
                other,
                leads_in,
                sidethread,
            };
            links.insert(before, link);
        }
    }

    /// Finds the items beside the misfits from number `from` on.
    fn mark(&mut self, from: usize) {
        for (n, misfit) in self.shape.misfits.iter().enumerate().skip(from) {
            let (side, id) = match misfit.spot {
                Some(Spot::Before(id)) => (&mut self.before, id),
                Some(Spot::After(id)) => (&mut self.after, id),
                None => continue,
            };
            side.entry(id).or_default().push(n);
        }
    }
}

/// Each tool call of a thread and its output, by the name that the harness gives them both, and the calls that
/// have none. A session can have the output of a call that the one before it on the branch made.
fn pairs(shape: &Shape) -> (Vec<(Id, Id)>, Waiting) {
    let thread = &shape.thread;
    let sidethreads = thread.sidethreads.iter();
    let sidethreads = sidethreads.map(|s| (Holder::Sidethread(s.id), vec![&s.segment]));
    let deleted = thread.deleted_branches.iter().map(|(_, branch)| branch);
    let branches = thread.branches.values().chain(deleted);
    let branches = branches.map(|branch| {
        let view = view(&thread.trunk, branch).collect();
        (Holder::Branch(branch.id), view)
    });
    let (mut pairs, mut waiting) = (Vec::new(), HashMap::new());
    for (holder, segments) in branches.chain(sidethreads) {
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
        let calls = calls.into_iter();
        waiting.extend(calls.map(|(name, id)| ((holder, name.to_owned()), id)));
    }
    (pairs, waiting)
}
