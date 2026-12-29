//! What each session and each subagent said, in the order in which it was said.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use ai_core::thread_v1::Id;
use anyhow::Result;
use jiff::Timestamp;

use super::{Act, Misfit, Why, Words, calls, id, item_id};
use crate::thread::{
    model::{Item, Kind, SourceId},
    record::State,
    store::{ATTACHMENTS, ITEMS, Rows, SUBAGENT_ITEMS, SUBAGENTS, Snapshot},
};

/// The files and folders of a thread's own that [`read`] reads. Whoever holds what was read tells by them
/// whether it has changed, so one that is read and is not here goes unseen.
pub const FILES: [&str; 4] = [ITEMS, ATTACHMENTS, SUBAGENTS, SUBAGENT_ITEMS];

/// The items of one session or one subagent, as its harness wrote them.
pub struct Stream {
    pub harness: String,
    /// The harness's id of the session or the subagent.
    pub name: String,
    pub of: Of,
    /// In the order in which they were said ([`arrange`]), each after the one that it follows.
    pub said: Vec<Said>,
    /// The file that holds them, in which each has its `seq`. Those of all sessions are in one.
    pub rows: Arc<Rows>,
    /// The items that lead to the last one, each following the one before it.
    pub path: Vec<usize>,
    /// The other items, but for those that were said once the session was closed.
    pub beside: Vec<Beside>,
    /// Where the items start that were said once a newer session had the branch.
    closed: usize,
    /// The turn that a session opens its segment with: where its first item is on the path.
    opening: usize,
    /// Whether it said something once the thread had it. One that did not comes in with its last item, and
    /// later with another.
    pub has_entered: bool,
}

pub enum Of {
    Session,
    Subagent {
        kind: String,
        description: String,
        /// The call that started it.
        caller: Option<At>,
        /// How many subagents stand between it and the session, itself included.
        depth: usize,
    },
}

/// An item of one of the streams.
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub stream: usize,
    pub i: usize,
}

pub struct Said {
    pub seq: u64,
    pub item: Item,
    /// The one that it was said after: only the first has none.
    follows: Option<usize>,
    /// When the thread could first have it. It never goes back within a stream.
    at: Timestamp,
    /// When it was said, by the clock of its harness, but not before the one that it follows. It tells apart
    /// those that the thread had at once.
    clock: Timestamp,
}

/// When an item was said, in the order of the thread: what [`in_order`] sorts by, but for the item's place in its
/// stream.
pub type Moment = (Timestamp, bool, Timestamp, usize, usize);

/// The moment of an item that stream `stream` said, by its `at` and its `clock`.
pub fn moment(at: Timestamp, clock: Timestamp, depth: usize, stream: usize) -> Moment {
    // A session comes in whole before the subagents that its items started.
    (at, depth > 0, clock, depth, stream)
}

/// Items that no path to the last one goes through.
#[derive(Debug, PartialEq)]
pub struct Beside {
    /// The item that does not follow the one before it.
    pub refused: usize,
    /// It is itself among `items`: the conversation has gone on from the item that it follows. Else the
    /// conversation goes on from it, and leaves `items` behind.
    pub is_late: bool,
    pub items: Vec<usize>,
}

impl Stream {
    /// How many subagents stand between its items and the session, itself included.
    pub fn depth(&self) -> usize {
        match self.of {
            Of::Session => 0,
            Of::Subagent { depth, .. } => depth,
        }
    }

    /// The `at` and the `clock` of item `i`.
    pub fn times(&self, i: usize) -> (Timestamp, Timestamp) {
        (self.said[i].at, self.said[i].clock)
    }

    fn new(
        harness: String,
        name: String,
        of: Of,
        items: Vec<(u64, Item)>,
        rows: Arc<Rows>,
    ) -> Stream {
        Stream {
            harness,
            name,
            of,
            said: arrange(items),
            rows,
            path: Vec::new(),
            beside: Vec::new(),
            closed: usize::MAX,
            opening: 0,
            has_entered: true,
        }
    }

    /// Its id as a session of the model: a subagent is one too.
    pub fn id(&self) -> Id {
        id("session", &[&self.harness, &self.name])
    }

    /// Its id as a sidethread, which it is if it is a subagent.
    pub fn sidethread_id(&self) -> Id {
        id("sidethread", &[&self.harness, &self.name])
    }

    /// As a person is told of it.
    pub fn name(&self) -> String {
        format!("{} {}", self.harness, self.name)
    }

    /// What tells a segment that starts at item `i`.
    pub fn key(&self, i: usize) -> [&str; 3] {
        [&self.harness, &self.name, &self.said[i].item.id.entry]
    }

    /// The first item of the turn that a session opens its segment with.
    pub fn opening(&self) -> usize {
        self.path[self.opening]
    }

    /// The items on the path before item `i`.
    pub fn path_to(&self, i: usize) -> impl Iterator<Item = usize> {
        self.path.iter().copied().take_while(move |&p| p < i)
    }

    /// Whether item `i` was said once a newer session had the branch.
    pub fn is_closed(&self, i: usize) -> bool {
        i >= self.closed
    }

    /// The items from item `i` on that are taken in: those on the path, and those of a closed session.
    pub fn taken_from(&self, i: usize) -> impl Iterator<Item = usize> {
        let closed = self.closed.min(self.said.len())..self.said.len();
        let all = self.path.iter().copied().chain(closed);
        all.filter(move |&other| other >= i)
    }

    /// Lets no item come before the `at` and the `clock` given, nor before one that it stands after.
    fn settle(&mut self, mut at: Timestamp, mut clock: Timestamp) {
        for said in &mut self.said {
            at = at.max(said.item.ts);
            clock = clock.max(said.item.ts);
            (said.at, said.clock) = (at, clock);
        }
    }

    /// The first item of a session that was said once the thread had the session, or the last if none was.
    /// Those before it come in with it.
    fn enter(&mut self, attached: Option<Timestamp>) -> usize {
        let first = self.said[0].item.ts;
        self.settle(first, first);
        let Some(attached) = attached else { return 0 };
        let new = self.said.iter().position(|said| said.at >= attached);
        self.has_entered = new.is_some();
        let new = new.unwrap_or(self.said.len() - 1);
        let at = self.said[new].at.max(attached);
        for said in &mut self.said[..=new] {
            said.at = at;
        }
        new
    }

    /// Finds the path, and what is beside it, in the items before `closed`.
    fn follow(&mut self, closed: usize) {
        self.closed = closed;
        let end = closed.min(self.said.len());
        let follows = self.said[..end].iter().map(|said| said.follows);
        (self.path, self.beside) = paths(&follows.collect::<Vec<_>>());
    }
}

/// The items of a stream, given in the order of the store, in the order in which they were said.
///
/// The store's order is the harness's own, but for items that an older ai did not read and that a later sync
/// added: those are at the end. What came next after such an item was stored before it, as following the item
/// above both. So an item that is in the store after one that follows the same item, and was said before that
/// one, belongs between the two.
///
/// A message that the user took back, and that was added late, looks the same: it comes to stand on the path,
/// since the store does not tell the two apart.
fn arrange(items: Vec<(u64, Item)>) -> Vec<Said> {
    let places: HashMap<&SourceId, usize> = (items.iter().enumerate())
        .map(|(i, (_, item))| (&item.id, i))
        .collect();
    let mut after: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut parents: Vec<Option<usize>> = Vec::new();
    for (i, (_, item)) in items.iter().enumerate() {
        // An item whose parent is not here says of nothing that it follows it, so it follows the one before.
        let parent = item.parent.as_ref().and_then(|p| places.get(p).copied());
        let parent = parent.filter(|&p| p < i).or(i.checked_sub(1));
        if let Some(parent) = parent {
            after.entry(parent).or_default().push(i);
        }
        parents.push(parent);
    }
    let follows = |i: usize| {
        let ts = |i: usize| items[i].1.ts;
        let late = |&&other: &&usize| other > i && ts(other) < ts(i);
        let mut last = parents[i]?;
        while let Some(&next) = after
            .get(&last)
            .and_then(|all| all.iter().filter(late).max_by_key(|&&i| (ts(i), i)))
        {
            last = next;
        }
        Some(last)
    };
    let follows: Vec<Option<usize>> = (0..items.len()).map(follows).collect();
    let mut place: Vec<Option<usize>> = vec![None; items.len()];
    let mut order: Vec<usize> = Vec::new();
    for i in 0..items.len() {
        let above = std::iter::successors(Some(i), |&i| follows[i]);
        let new: Vec<usize> = above.take_while(|&i| place[i].is_none()).collect();
        for i in new.into_iter().rev() {
            place[i] = Some(order.len());
            order.push(i);
        }
    }
    let mut items: Vec<Option<(u64, Item)>> = items.into_iter().map(Some).collect();
    let said = order.into_iter().filter_map(|i| {
        let (seq, item) = items[i].take()?;
        Some(Said {
            seq,
            at: item.ts,
            clock: item.ts,
            item,
            follows: follows[i].and_then(|before| place[before]),
        })
    });
    said.collect()
}

/// The path to the last of some items, and those beside it. Each item says which one it follows.
fn paths(follows: &[Option<usize>]) -> (Vec<usize>, Vec<Beside>) {
    let mut path: Vec<usize> =
        std::iter::successors(follows.len().checked_sub(1), |&i| follows[i]).collect();
    path.reverse();
    let on_path: HashSet<usize> = path.iter().copied().collect();
    let mut after: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, before) in follows.iter().enumerate() {
        if let Some(before) = before {
            after.entry(*before).or_default().push(i);
        }
    }
    let mut beside: Vec<Beside> = Vec::new();
    // Which of them each item is in.
    let mut of: HashMap<usize, usize> = HashMap::new();
    for i in (0..follows.len()).filter(|i| !on_path.contains(i)) {
        let before = follows[i].expect("only the first item follows none, and it is on the path");
        let later = after[&before].iter().copied().find(|&other| other > i);
        match (of.get(&before).copied(), later) {
            // It goes on from there, for good.
            (Some(group), None) => {
                of.insert(i, group);
                beside[group].items.push(i);
            }
            (group, later) => {
                let goes_on = after[&before].iter().find(|other| on_path.contains(other));
                let is_late = group.is_none() && goes_on.is_some_and(|&other| other < i);
                of.insert(i, beside.len());
                beside.push(Beside {
                    refused: later.filter(|_| !is_late).unwrap_or(i),
                    is_late,
                    items: vec![i],
                });
            }
        }
    }
    (path, beside)
}

/// What a store has of a thread.
pub struct Stored {
    pub streams: Vec<Stream>,
    /// What was taken out of the streams.
    pub misfits: Vec<Misfit>,
    /// How many items it has, those that were taken out too.
    pub items: usize,
    /// How many sessions and subagents it knows, and has no item of.
    pub silent: usize,
    /// Every item that it has.
    pub ids: HashSet<Id>,
}

/// Reads every stream of a thread. Of an item that is there twice, the first is kept.
pub fn read(snap: &Snapshot, words: Words) -> Result<Stored> {
    let keep = |mut items: Vec<Item>| {
        if words == Words::InItems {
            items.iter_mut().for_each(calls::let_go);
        }
        items
    };
    let mut taken = Taken::default();
    let mut names: Vec<(String, String)> = Vec::new();
    let mut of_session: HashMap<(String, String), Vec<(u64, Item)>> = HashMap::new();
    let mut ids: Vec<Id> = Vec::new();
    for (seq, item) in (0..).zip(keep(snap.items()?)) {
        let session = (item.id.harness.clone(), item.id.session.clone());
        ids.push(item_id(&item.id));
        let items = of_session.entry(session.clone()).or_insert_with(|| {
            names.push(session);
            Vec::new()
        });
        items.push((seq, item));
    }
    let mut streams: Vec<Stream> = Vec::new();
    let mut calls: HashMap<Id, At> = HashMap::new();
    let rows = Arc::new(snap.rows());
    for (harness, name) in names {
        let items = of_session.remove(&(harness.clone(), name.clone()));
        let items = items.unwrap_or_default();
        let Some(stream) = taken.stream(harness, name, Of::Session, items, rows.clone()) else {
            continue;
        };
        let at = |i| At {
            stream: streams.len(),
            i,
        };
        let said = stream.said.iter().enumerate();
        calls.extend(said.map(|(i, said)| (item_id(&said.item.id), at(i))));
        streams.push(stream);
    }
    let sessions = streams.len();
    let attached = attached(snap)?;
    let has_spoken = |(harness, name): &&(String, String)| {
        let mut all = streams.iter();
        all.any(|s| s.harness == *harness && s.name == *name)
    };
    let mut silent = attached.len() - attached.keys().filter(has_spoken).count();
    for agent in snap.agents()? {
        let (items, rows) = snap.agent_items_and_rows(&agent.harness, &agent.agent)?;
        let items = keep(items);
        silent += usize::from(items.is_empty());
        let of = Of::Subagent {
            kind: agent.agent_type,
            description: agent.description,
            caller: (agent.call).and_then(|call| calls.get(&ids[call as usize]).copied()),
            depth: 1,
        };
        let items = (0..).zip(items).collect();
        streams.extend(taken.stream(agent.harness, agent.agent, of, items, Arc::new(rows)));
    }
    let Taken {
        mut misfits,
        items,
        seen: ids,
    } = taken;
    calls::find_callers(&mut streams);
    misfits.extend(take_copies(&mut streams));
    place_sessions(&mut streams[..sessions], &attached);
    place_subagents(&mut streams, sessions);
    Ok(Stored {
        streams,
        misfits,
        items,
        silent,
        ids,
    })
}

/// The items that were read, so that none is taken twice.
#[derive(Default)]
struct Taken {
    seen: HashSet<Id>,
    items: usize,
    misfits: Vec<Misfit>,
}

impl Taken {
    /// The stream that `items` make, without those that were read before. None if it has no other.
    fn stream(
        &mut self,
        harness: String,
        name: String,
        of: Of,
        mut items: Vec<(u64, Item)>,
        rows: Arc<Rows>,
    ) -> Option<Stream> {
        self.items += items.len();
        let mut again = Vec::new();
        items.retain(|(seq, item)| {
            let is_new = self.seen.insert(item_id(&item.id));
            if !is_new {
                again.push((*seq, item.id.entry.clone()));
            }
            is_new
        });
        let stream = Stream::new(harness, name, of, items, rows);
        self.misfits
            .extend(again.into_iter().map(|(item, entry)| Misfit {
                act: Act::AddItem,
                why: Why::Repeated,
                of: stream.name(),
                item,
                entry,
                left_out: vec![item],
                spot: None,
            }));
        Some(stream).filter(|stream| !stream.said.is_empty())
    }
}

/// Takes out what the file of a fork holds before its brief: a copy of the call that started it, and a line of
/// the harness's own in the place of the call's output.
fn take_copies(streams: &mut [Stream]) -> Vec<Misfit> {
    let mut misfits = Vec::new();
    let mut taken = vec![0; streams.len()];
    for s in 0..streams.len() {
        let Of::Subagent {
            caller: Some(call), ..
        } = streams[s].of
        else {
            continue;
        };
        let stream = &streams[s];
        let kind = |said: &Said| match &said.item.kind {
            Kind::ToolCall { id, .. } => Some(id.clone()),
            _ => None,
        };
        let sent = kind(&streams[call.stream].said[call.i]);
        let brief = stream.said.iter().position(|said| said.item.kind.opens());
        if let Some(brief) = brief
            && sent.is_some()
            && kind(&stream.said[0]) == sent
        {
            misfits.push(Misfit::new(
                Act::StartSidethread,
                Why::Copied,
                stream,
                brief,
                0..brief,
            ));
            taken[s] = brief;
        }
    }
    for (stream, taken) in streams.iter_mut().zip(&taken) {
        stream.said.drain(..taken);
        for (i, said) in stream.said.iter_mut().enumerate() {
            let follows = said.follows.and_then(|before| before.checked_sub(*taken));
            said.follows = follows.or(i.checked_sub(1));
        }
    }
    // What was taken out moved the calls after it.
    for stream in streams {
        if let Of::Subagent { caller, .. } = &mut stream.of {
            *caller = caller.and_then(|At { stream, i }| {
                let i = i.checked_sub(taken[stream])?;
                Some(At { stream, i })
            });
        }
    }
    misfits
}

/// When the thread first had each session.
fn attached(snap: &Snapshot) -> Result<HashMap<(String, String), Timestamp>> {
    let mut first = HashMap::new();
    for event in snap.events()? {
        if event.state == State::Attached {
            let session = (event.harness, event.session);
            first.entry(session).or_insert(event.at);
        }
    }
    Ok(first)
}

/// Finds when each session came to the branch, and from where on a newer one had it.
fn place_sessions(sessions: &mut [Stream], attached: &HashMap<(String, String), Timestamp>) {
    let mut entries: Vec<(Timestamp, usize, usize)> = Vec::new();
    for (s, stream) in sessions.iter_mut().enumerate() {
        let key = (stream.harness.clone(), stream.name.clone());
        let new = stream.enter(attached.get(&key).copied());
        entries.push((stream.said[new].at, s, new));
    }
    entries.sort_unstable();
    for (n, &(_, s, new)) in entries.iter().enumerate() {
        let stream = &mut sessions[s];
        let is_later = |said: &Said| {
            let next = entries.get(n + 1);
            next.is_some_and(|&(at, next, _)| (said.at, s) > (at, next))
        };
        let closed = stream.said.iter().position(is_later);
        stream.follow(closed.unwrap_or(usize::MAX));
        let before = stream.path.iter().rposition(|&i| i <= new).unwrap_or(0);
        let opens = |&k: &usize| stream.said[stream.path[k]].item.kind.opens();
        stream.opening = (0..=before).rev().find(opens).unwrap_or(0);
    }
}

/// Lets no subagent speak before the call that started it. Those that are after the first `placed` streams
/// are the subagents.
fn place_subagents(streams: &mut [Stream], placed: usize) {
    let mut waiting: Vec<usize> = (placed..streams.len()).collect();
    let mut is_placed: Vec<bool> = (0..streams.len()).map(|s| s < placed).collect();
    loop {
        let before = waiting.len();
        waiting.retain(|&s| {
            let Of::Subagent { caller, .. } = &streams[s].of else {
                return false;
            };
            let (at, clock, above) = match *caller {
                Some(At { stream, .. }) if !is_placed[stream] => return true,
                Some(At { stream, i }) => {
                    let above = streams[stream].depth();
                    let call = &streams[stream].said[i];
                    (call.at, call.clock, above)
                }
                None => {
                    let first = streams[s].said[0].item.ts;
                    (first, first, 0)
                }
            };
            if let Of::Subagent { depth, .. } = &mut streams[s].of {
                *depth = above + 1;
            }
            streams[s].settle(at, clock);
            streams[s].follow(usize::MAX);
            is_placed[s] = true;
            false
        });
        if waiting.len() == before {
            break;
        }
    }
    // Subagents that started each other, which only a broken store holds: none has a call to begin at.
    for s in waiting {
        if let Of::Subagent { caller, .. } = &mut streams[s].of {
            *caller = None;
        }
        streams[s].follow(usize::MAX);
    }
}

/// The items on the paths, and those of a closed session, as they were said: each its stream, and its place
/// there.
pub fn in_order(streams: &[Stream]) -> Vec<(usize, usize)> {
    let mut order = Vec::new();
    for (s, stream) in streams.iter().enumerate() {
        if matches!(stream.of, Of::Subagent { caller: None, .. }) {
            continue;
        }
        for i in stream.taken_from(0) {
            let (at, clock) = stream.times(i);
            order.push((moment(at, clock, stream.depth(), s), i));
        }
    }
    order.sort_unstable();
    order.into_iter().map(|((.., s), i)| (s, i)).collect()
}
