//! What was read of threads from `ai`'s server: each from its end upwards, as far as a page asked for it,
//! and brought on as it grows. The tabs share it.
//!
//! Of a thread with several branches a tab shows one, with the part of the trunk that it stands on, or the
//! trunk alone: at first the one with the newest item. It stays with that one until its reader asks for
//! another, and is told which others gain.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fmt,
    ops::Range,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use ai_core::thread::{Address, ItemAddress, Run, TurnAddress};
use ai_server::{
    api::{self, BranchId, ItemId, Items, Portion, Segment, SegmentId, ToldItem},
    client::{Client, Error},
};
use anyhow::{Context, Result, bail, ensure};
use app_core::{BlockId, BranchKey, Other, Part, ReadList, Reading, ThreadKey, Turn};
use axum::http::StatusCode;
use jiff::Timestamp;
use maud::Html;

use super::{
    blocks::{self, Pieces},
    list::{ANSWER, running, still_runs},
};
use crate::settings_file::Homes;

/// How many items are read first, which fill a page, and then each time more are asked for.
const FIRST: usize = 60;
const MORE: usize = 300;

/// The most items that a thread may have gained for what was read of it to be gone on with. Where it gained
/// more, it is read from its end again.
const GAP: usize = 1000;

/// How often a thread is read anew that changed under the reading otherwise than by growing.
const TRIES: usize = 3;

pub struct Readings {
    homes: Homes,
    threads: Mutex<HashMap<ThreadKey, Arc<Held>>>,
    /// How often everything was forgotten.
    forgotten: AtomicU64,
}

#[derive(Default)]
struct Held {
    /// Goes up with each change of the thread, from 1.
    version: AtomicU64,
    thread: Mutex<Thread>,
}

/// What a tab shows of a thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Shown {
    Trunk,
    Branch(BranchId),
}

/// What was read of a thread's blocks, up to its end.
pub struct Read {
    /// `None` while the thread has no item.
    shown: Option<Shown>,
    /// How many items each branch had of its own, landed or not.
    lengths: HashMap<BranchId, usize>,
    /// The branches beside the one shown that have gained since the tab opened the thread.
    others: HashSet<BranchId>,
    pieces: Arc<Pieces>,
}

impl Read {
    pub fn html(&self, id: &BlockId) -> Option<Html> {
        self.pieces.get(id).map(|piece| piece.html().clone())
    }
}

/// The thread is not any more as it was told.
#[derive(Debug)]
struct Moved;

impl fmt::Display for Moved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The thread changed while it was read.")
    }
}

impl std::error::Error for Moved {}

impl Readings {
    pub fn new(homes: Homes) -> Readings {
        Readings {
            homes,
            threads: Mutex::default(),
            forgotten: AtomicU64::new(0),
        }
    }

    fn threads(&self) -> MutexGuard<'_, HashMap<ThreadKey, Arc<Held>>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `thread` has changed. What was read of it is kept only where it is open.
    pub fn changed(&self, thread: &ThreadKey, is_open: bool) {
        let mut threads = self.threads();
        if let Some(held) = threads.get(thread) {
            held.version.fetch_add(1, Ordering::SeqCst);
            if !is_open {
                threads.remove(thread);
            }
        }
    }

    /// What was read of every thread is forgotten: the server tells it otherwise, or has another store.
    /// Where a tab reads on, it is read again from the same place.
    pub fn forget(&self) {
        self.forgotten.fetch_add(1, Ordering::SeqCst);
    }

    /// Reads what is `asked` for, and gives all that was read of the thread. `before` is what the tab has of
    /// it, unless it opens the thread.
    pub fn read(&self, asked: &ReadList, before: Option<&Read>) -> Result<(Reading, Arc<Read>)> {
        let held = self
            .threads()
            .entry(asked.thread.clone())
            .or_default()
            .clone();
        let mut thread = held.thread.lock().unwrap_or_else(PoisonError::into_inner);
        let server = Server {
            id: asked.thread.0.parse()?,
            client: running(&self.homes)?,
            homes: self.homes.clone(),
        };
        let asks = Asks {
            part: asked.part,
            // One that is no branch's is as one that the thread does not have.
            branch: asked.branch.as_ref().and_then(|b| b.0.parse().ok()),
            before: before.filter(|_| asked.part != Part::End),
        };
        for _ in 1..TRIES {
            match self.try_to(&held, &mut thread, &server, &asks) {
                Err(e) if e.is::<Moved>() => thread.version = 0,
                read => return read,
            }
        }
        self.try_to(&held, &mut thread, &server, &asks)
    }

    fn try_to(
        &self,
        held: &Held,
        thread: &mut Thread,
        server: &Server,
        asks: &Asks,
    ) -> Result<(Reading, Arc<Read>)> {
        let forgotten = self.forgotten.load(Ordering::SeqCst);
        if thread.forgotten != forgotten {
            thread.items.0.clear();
            thread.version = 0;
            thread.forgotten = forgotten;
        }
        let version = held.version.load(Ordering::SeqCst) + 1;
        if thread.version != version {
            thread.told = Some(server.client()?.thread(server.id, ANSWER)?);
            thread.version = version;
            thread.times += 1;
        }
        thread.read(server, asks)
    }
}

/// What a tab asks for.
struct Asks<'a> {
    part: Part,
    /// The branch that its reader asked for.
    branch: Option<BranchId>,
    /// What it has of the thread.
    before: Option<&'a Read>,
}

/// The server, asked about one thread.
struct Server {
    homes: Homes,
    id: api::ThreadId,
    client: Client,
}

impl Server {
    /// For one request.
    fn client(&self) -> Result<&Client> {
        still_runs(&self.homes, &self.client)?;
        Ok(&self.client)
    }
}

/// A thread, as the server tells it, and what was read of it.
#[derive(Default)]
struct Thread {
    /// The one that it is as of, 0 for none.
    version: u64,
    told: Option<api::Thread>,
    /// How often it was told.
    times: u64,
    /// Goes up as the items are forgotten.
    forgotten: u64,
    items: Told,
    views: HashMap<Shown, View>,
}

/// The items that were read.
#[derive(Default)]
struct Told(HashMap<ItemId, Arc<ToldItem>>);

/// The items of a branch and of the trunk below it in their order, and how far they were read.
#[derive(Default)]
struct View {
    /// As of which [`Thread::times`] it is, 0 for none.
    times: u64,
    turns: Vec<TurnOf>,
    slots: Vec<Slot>,
    /// Where what was read begins. It goes to the end.
    from: usize,
    /// Whether the segment of its last item is open.
    is_open: bool,
    /// As of which [`Thread::forgotten`] the pieces are.
    forgotten: u64,
    pieces: Arc<Pieces>,
}

struct TurnOf {
    address: TurnAddress,
    first: ItemId,
    length: usize,
}

/// The place of an item.
#[derive(Clone, Copy)]
struct Slot {
    item: ItemId,
    turn: usize,
    /// In its turn.
    number: usize,
}

impl Shown {
    /// Its segments in `thread`, those of the trunk first; `None` if the thread has it no more.
    fn segments(self, thread: &api::Thread) -> Option<Vec<&Segment>> {
        let trunk = thread.trunk.iter().map(|landed| &landed.segment);
        let Shown::Branch(id) = self else {
            return Some(trunk.collect());
        };
        // One that was deleted is still where it was for who has it open.
        let mut branches = thread.branches.iter().chain(&thread.deleted_branches);
        let branch = branches.find(|b| b.id == id)?;
        Some(trunk.take(branch.base).chain(&branch.stack).collect())
    }
}

/// How many items each branch of `thread` has of its own: to land them leaves it as it is.
fn lengths(thread: &api::Thread) -> HashMap<BranchId, usize> {
    let of = |segment: &Segment| segment.turns.iter().map(|t| t.items.len()).sum::<usize>();
    let mut lengths: HashMap<BranchId, usize> = HashMap::new();
    for landed in &thread.trunk {
        *lengths.entry(landed.branch).or_default() += of(&landed.segment);
    }
    for branch in &thread.branches {
        *lengths.entry(branch.id).or_default() += branch.stack.iter().map(of).sum::<usize>();
    }
    lengths
}

/// What a tab goes on to show now that the thread is as `told`: what its reader asks for, else what it shows.
/// `None` where the thread has neither, as where the tab opens it and no branch was asked for.
fn kept(told: &api::Thread, asks: &Asks) -> Option<Shown> {
    let asked = asks.branch.map(Shown::Branch);
    let had = asks.before.and_then(|before| before.shown);
    let mut both = asked.into_iter().chain(had);
    both.find(|shown| shown.segments(told).is_some())
}

/// The branches that have gained since the tab opened the thread, each while it has turns of its own, landed
/// or not, that are not in what is `shown`. One that was deleted is not there to be shown.
fn others(
    told: &api::Thread,
    lengths: &HashMap<BranchId, usize>,
    before: &Read,
    shown: Option<Shown>,
) -> HashSet<BranchId> {
    let segments = shown.and_then(|shown| shown.segments(told));
    let shown: HashSet<SegmentId> = segments.iter().flatten().map(|s| s.id).collect();
    let of = |all: &HashMap<BranchId, usize>, b: &api::Branch| all.get(&b.id).copied();
    let has_gained = |b: &api::Branch| {
        before.others.contains(&b.id) || of(lengths, b) > of(&before.lengths, b).or(Some(0))
    };
    let has_more = |b: &api::Branch| {
        let landed = told.trunk.iter().filter(|landed| landed.branch == b.id);
        let mut own = landed.map(|landed| &landed.segment).chain(&b.stack);
        own.any(|segment| !segment.turns.is_empty() && !shown.contains(&segment.id))
    };
    let all = told.branches.iter();
    all.filter(|b| has_gained(b) && has_more(b))
        .map(|b| b.id)
        .collect()
}

impl Thread {
    fn read(&mut self, server: &Server, asks: &Asks) -> Result<(Reading, Arc<Read>)> {
        let Thread { told, views, .. } = self;
        let told = told.as_ref().context("The thread was not told.")?;
        let items = &mut self.items;
        let lengths = lengths(told);
        let shown = match kept(told, asks) {
            Some(shown) => Some(shown),
            None => newest(server, told, items, every(told))?,
        };
        let others = match asks.before {
            Some(before) => others(told, &lengths, before, shown),
            None => HashSet::new(),
        };
        let Some(shown) = shown else {
            let read = Read {
                shown,
                lengths,
                others,
                pieces: Arc::default(),
            };
            return Ok((Reading::default(), Arc::new(read)));
        };
        let view = views.entry(shown).or_default();
        if view.times != self.times {
            view.take(&shown.segments(told).unwrap_or_default())?;
            view.times = self.times;
        }
        if view.forgotten != self.forgotten {
            view.pieces = Arc::default();
            view.forgotten = self.forgotten;
        }
        view.read(server, items, asks.part)?;
        let mut reading = view.told(items);
        let other = told.branches.iter().filter(|b| others.contains(&b.id));
        reading.others = other
            .map(|b| Other {
                branch: BranchKey(b.id.to_string()),
                // One that nobody named goes by its address.
                name: match b.name.is_empty() {
                    true => b.address.clone(),
                    false => b.name.clone(),
                },
            })
            .collect();
        let read = Read {
            shown: Some(shown),
            lengths,
            others,
            pieces: view.pieces.clone(),
        };
        Ok((reading, Arc::new(read)))
    }
}

/// The trunk, if anything has landed there, and the branches that have turns beside it. The trunk is the
/// first, so that of two of one time a branch is the newest.
fn every(told: &api::Thread) -> Vec<Shown> {
    let has_own = |b: &&api::Branch| b.stack.iter().any(|segment| !segment.turns.is_empty());
    let branches = told.branches.iter().filter(has_own);
    let trunk = (!told.trunk.is_empty()).then_some(Shown::Trunk);
    let branches = branches.map(|b| Shown::Branch(b.id));
    trunk.into_iter().chain(branches).collect()
}

/// That of `all` with the newest item, if there is any.
fn newest(
    server: &Server,
    told: &api::Thread,
    items: &mut Told,
    all: Vec<Shown>,
) -> Result<Option<Shown>> {
    if all.len() < 2 {
        return Ok(all.first().copied());
    }
    let mut newest: Option<(Option<Timestamp>, Shown)> = None;
    for shown in all {
        let mut view = View::default();
        view.take(&shown.segments(told).unwrap_or_default())?;
        let time = view.newest_time(server, items)?;
        if newest.is_none_or(|(known, _)| time >= known) {
            newest = Some((time, shown));
        }
    }
    Ok(newest.map(|(_, shown)| shown))
}

impl Told {
    /// One item by itself.
    fn one(&mut self, server: &Server, id: ItemId) -> Result<()> {
        if let Entry::Vacant(place) = self.0.entry(id) {
            place.insert(Arc::new(server.client()?.item(id, ANSWER)?));
        }
        Ok(())
    }

    fn time(&self, id: ItemId) -> Option<Timestamp> {
        self.0.get(&id)?.time
    }
}

impl View {
    /// Takes in which items there are now.
    fn take(&mut self, segments: &[&Segment]) -> Result<()> {
        let first = self.slots.get(self.from).map(|slot| slot.item);
        let last = self.slots.last().map(|slot| slot.item);
        self.turns.clear();
        self.slots.clear();
        let turns = segments
            .iter()
            .flat_map(|segment| segment.turns.iter().map(|turn| (segment.is_open, turn)));
        for (is_open, told) in turns {
            let address = told.addresses.first().context("A turn has no address.")?;
            let address = match address.parse()? {
                Address::Turn(address) => address,
                other => anyhow::bail!("{other} is no turn's address."),
            };
            let Some(first) = told.items.first() else {
                continue;
            };
            let turn = self.turns.len();
            let slot = |(number, item): (usize, &ItemId)| Slot {
                item: *item,
                turn,
                number,
            };
            self.slots.extend(told.items.iter().enumerate().map(slot));
            self.turns.push(TurnOf {
                address,
                first: *first,
                length: told.items.len(),
            });
            self.is_open = is_open;
        }
        let end = self.slots.len();
        let at = |item: Option<ItemId>| self.slots.iter().position(|slot| Some(slot.item) == item);
        self.from = match (at(first), at(last)) {
            (Some(from), Some(last)) if end - last <= GAP => from,
            _ => end,
        };
        Ok(())
    }

    /// The time of the newest item that has one.
    fn newest_time(&self, server: &Server, items: &mut Told) -> Result<Option<Timestamp>> {
        let (mut end, mut length) = (self.slots.len(), 1);
        while end > 0 {
            let from = end.saturating_sub(length);
            self.fetch(server, items, from..end)?;
            let mut times = self.slots[from..end].iter().rev();
            if let Some(time) = times.find_map(|slot| items.time(slot.item)) {
                return Ok(Some(time));
            }
            (end, length) = (from, (4 * length).min(MORE));
        }
        Ok(None)
    }

    fn read(&mut self, server: &Server, items: &mut Told, part: Part) -> Result<()> {
        let end = self.slots.len();
        let from = match part {
            _ if self.from == end => end.saturating_sub(FIRST),
            Part::End | Part::News => self.from,
            Part::Earlier => self.from.saturating_sub(MORE),
        };
        self.fetch(server, items, from..end)?;
        // The time of the turn that what was read begins in.
        if let Some(slot) = self.slots.get(from) {
            items.one(server, self.turns[slot.turn].first)?;
        }
        self.from = from;
        Ok(())
    }

    /// Reads those of the items in `range` that were not read.
    fn fetch(&self, server: &Server, items: &mut Told, range: Range<usize>) -> Result<()> {
        let lacks = |at: &usize| !items.0.contains_key(&self.slots[*at].item);
        let missing: Vec<usize> = range.filter(lacks).collect();
        for run in missing.chunk_by(|a, b| a + 1 == *b) {
            for (address, slots) in self.addresses(run[0]..run[run.len() - 1] + 1) {
                self.fetch_at(server, items, address, slots)?;
            }
        }
        Ok(())
    }

    /// The fewest addresses that have the items in `range`, each with its own part of the range: one for
    /// turns that follow each other, and one for each turn of which a part is meant.
    fn addresses(&self, range: Range<usize>) -> Vec<(Address, Range<usize>)> {
        let mut addresses = Vec::new();
        // The turns that are whole and follow each other, so far.
        let mut whole: Option<(TurnAddress, usize, Range<usize>)> = None;
        let of_run = |(first, how_many, slots): (TurnAddress, usize, Range<usize>)| {
            let run = Run::new(first, how_many).map(Address::Turns);
            (run.unwrap_or(Address::Turn(first)), slots)
        };
        let mut at = range.start;
        while at < range.end {
            let Slot { turn, number, .. } = self.slots[at];
            let TurnOf {
                address, length, ..
            } = self.turns[turn];
            let end = range.end.min(at - number + length);
            if end - at == length {
                match &mut whole {
                    Some((first, how_many, slots))
                        if first.on == address.on && first.number + *how_many == address.number =>
                    {
                        *how_many += 1;
                        slots.end = end;
                    }
                    _ => addresses.extend(whole.replace((address, 1, at..end)).map(of_run)),
                }
            } else {
                addresses.extend(whole.take().map(of_run));
                let first = ItemAddress {
                    turn: address,
                    number,
                };
                let run = Run::new(first, end - at).map(Address::Items);
                addresses.push((run.unwrap_or(Address::Item(first)), at..end));
            }
            at = end;
        }
        addresses.extend(whole.map(of_run));
        addresses
    }

    fn fetch_at(
        &self,
        server: &Server,
        read: &mut Told,
        address: Address,
        slots: Range<usize>,
    ) -> Result<()> {
        let mut expected = self.slots[slots.clone()].iter().map(|slot| slot.item);
        let mut from = None;
        loop {
            let portion = Portion { from, most: None };
            let answer = server
                .client()?
                .items_at(server.id, address, portion, ANSWER);
            let Items { items, rest } = match answer {
                // Nothing is there any more, as where a branch landed or was deleted.
                Err(Error::Refused { status, .. }) if status == StatusCode::NOT_FOUND => {
                    bail!(Moved)
                }
                answer => answer?,
            };
            ensure!(
                !items.is_empty() || rest.is_none(),
                "The server's answer for {address} was cut short: it has no item, and says there are more."
            );
            for item in items {
                match expected.next() {
                    Some(id) if id == item.id => drop(read.0.insert(id, Arc::new(item))),
                    Some(_) => bail!(Moved),
                    // The turn has gained it since. It comes with that change.
                    None => return Ok(()),
                }
            }
            if rest.is_none() {
                break;
            }
            from = rest;
        }
        let left = expected.count();
        ensure!(
            left == 0,
            "The server's answer for {address} was cut short: it lacks {left} of {} items.",
            slots.len()
        );
        Ok(())
    }

    fn told(&mut self, items: &Told) -> Reading {
        let slots = &self.slots[self.from..];
        let item = |slot: &Slot| &*items.0[&slot.item];
        let turn = |slot: &Slot| Turn {
            number: slot.turn as u64,
            time: items.time(self.turns[slot.turn].first),
        };
        let told = slots.iter().map(|slot| (turn(slot), item(slot)));
        let (blocks, pieces) = blocks::of(told, &self.pieces, self.forgotten);
        let reading = Reading {
            blocks,
            has_earlier: self.from > 0,
            is_within_turn: slots.first().is_some_and(|slot| slot.number > 0),
            // A session that was killed in the middle of a call ends in it for good.
            is_working: self.is_open && blocks::is_working(slots.iter().rev().map(item)),
            others: Vec::new(),
        };
        self.pieces = Arc::new(pieces);
        reading
    }
}

#[cfg(test)]
mod tests {
    use ai_core::thread::Place;
    use ai_server::api::ProjectId;

    use super::*;

    /// A tab stays where it is as long as that is there, and else has the branch that its opening would.
    #[test]
    fn a_tab_keeps_what_it_shows_unless_its_reader_asks_or_the_thread_has_it_no_more() {
        let branch = |count: usize| api::Branch {
            id: BranchId::new(),
            address: format!("b{count}"),
            count,
            name: String::new(),
            base: 0,
            stack: Vec::new(),
        };
        let mut told = api::Thread {
            id: api::ThreadId::new(),
            project: ProjectId::new(),
            name: "main".into(),
            trunk: Vec::new(),
            branches: vec![branch(0), branch(1)],
            deleted_branches: Vec::new(),
            sidethreads: Vec::new(),
            latest_session: None,
        };
        let [first, second] = [0, 1].map(|at| told.branches[at].id);
        let before = |shown| Read {
            shown: Some(shown),
            lengths: HashMap::new(),
            others: HashSet::new(),
            pieces: Arc::default(),
        };
        let (on_first, on_trunk) = (before(Shown::Branch(first)), before(Shown::Trunk));
        let keeps = |told: &api::Thread, before, branch| {
            let part = Part::News;
            let asks = Asks {
                part,
                branch,
                before,
            };
            kept(told, &asks)
        };
        let of_first = Some(Shown::Branch(first));
        assert_eq!(keeps(&told, None, None), None);
        assert_eq!(keeps(&told, Some(&on_first), None), of_first);
        assert_eq!(keeps(&told, Some(&on_trunk), None), Some(Shown::Trunk));
        let asked = keeps(&told, Some(&on_first), Some(second));
        assert_eq!(asked, Some(Shown::Branch(second)));
        let unknown = keeps(&told, Some(&on_first), Some(BranchId::new()));
        assert_eq!(unknown, of_first);
        let deleted = told.branches.remove(0);
        told.deleted_branches.push(deleted);
        assert_eq!(keeps(&told, Some(&on_first), None), of_first);
        told.deleted_branches.clear();
        assert_eq!(keeps(&told, Some(&on_first), None), None);
    }

    /// An address that is wrong would show other items, and one for each item would ask far too often.
    #[test]
    fn items_are_asked_for_by_as_few_addresses_as_have_them() {
        let mut view = View::default();
        for (turn, (on, number, length)) in [
            (Place::Trunk, 0, 2),
            (Place::Trunk, 1, 3),
            (Place::Branch(2), 4, 4),
            (Place::Branch(2), 5, 1),
            (Place::Branch(2), 6, 2),
        ]
        .into_iter()
        .enumerate()
        {
            let items: Vec<ItemId> = (0..length).map(|_| ItemId::new()).collect();
            let slot = |(number, item): (usize, &ItemId)| Slot {
                item: *item,
                turn,
                number,
            };
            view.slots.extend(items.iter().enumerate().map(slot));
            view.turns.push(TurnOf {
                address: TurnAddress { on, number },
                first: items[0],
                length,
            });
        }
        let addresses = |range: Range<usize>| {
            let all = view.addresses(range);
            let told = all
                .iter()
                .map(|(at, r)| format!("{at} {}..{}", r.start, r.end));
            told.collect::<Vec<_>>().join(", ")
        };
        assert_eq!(addresses(0..12), "0+2 0..5, b2.4+3 5..12");
        assert_eq!(addresses(1..8), "0.1 1..2, 1 2..5, b2.4.0+3 5..8");
        assert_eq!(addresses(6..10), "b2.4.1+3 6..9, b2.5 9..10");
        assert_eq!(addresses(3..4), "1.1 3..4");
    }
}
