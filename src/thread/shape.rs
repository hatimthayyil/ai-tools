//! A stored thread as the model in `ai-core` has it, and what of it the model does not take.
//!
//! The store holds items and what each follows. The model holds a trunk, branches of segments, and
//! sidethreads. This reads the first and makes the second, by the model's own acts and in the order in
//! which things happened, so that the model checks each step. It writes nothing.
//!
//! The store records no fold, no landing and no branch. So there is one branch, [`MAIN`], a fold where
//! another session takes it over, and an empty trunk. A subagent is a sidethread.
//!
//! An act that is refused is a [`Misfit`]: what it was to add is left out, and the reading goes on.
//! Some of an act's conditions are about the harness's session, which `ai-core` does not see and leaves
//! to its caller. Those are asked here, and [`Why`] says which they are.
//!
//! A thread that is read once and then grows can be brought on by what is new alone: see [`Growth`].

mod calls;
mod growth;
mod places;
mod print;
mod stream;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

use ai_core::thread_v1::{self as core, Id, Refused, State};
use anyhow::Result;
use ring::digest::{Context, SHA256};

use self::{
    calls::{Reports, Sent},
    stream::{At, Of, Said, Stored, Stream},
};
pub use self::{
    growth::{Growth, NewItem},
    places::{Holder, Place},
    print::ranges,
    stream::FILES,
};
use crate::thread::{
    model::{Item, Kind, Marker, SourceId},
    render::{Cut, item_text},
    store::{Rows, Snapshot},
};

/// The one branch: the store tells of no other.
pub const MAIN: &str = "main";

/// The acts of the model that a reading needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Open,
    AddTurn,
    AddItem,
    StartSidethread,
    AddLink,
}

/// By the name that the table of concepts gives it.
impl fmt::Display for Act {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Act::Open => "Open a segment",
            Act::AddTurn => "Add a turn",
            Act::AddItem => "Add an item",
            Act::StartSidethread => "Start a sidethread",
            Act::AddLink => "Add a link",
        })
    }
}

/// A stored thread, as the model has it.
#[derive(Debug, PartialEq)]
pub struct Shape {
    pub thread: core::Thread,
    /// What the harness calls each session, by the id that the model has for it.
    pub names: HashMap<Id, String>,
    /// What each subagent was started for, by the id of its session.
    pub tasks: HashMap<Id, String>,
    /// Each item of the thread as the store has it. The model has its words alone, and this its kind and
    /// its time too.
    pub items: HashMap<Id, StoredItem>,
    /// How many items the store has: those of the thread, and those that the misfits leave out.
    pub stored: usize,
    pub misfits: Vec<Misfit>,
    pub seen: Seen,
}

/// An item, and where the store has it: `rows` is its file, and `seq` its number there.
#[derive(Debug, PartialEq)]
pub struct StoredItem {
    pub item: Item,
    pub rows: Arc<Rows>,
    pub seq: u64,
}

/// An act that was refused.
#[derive(Clone, Debug, PartialEq)]
pub struct Misfit {
    pub act: Act,
    pub why: Why,
    /// The session or subagent whose item the act was to add or to link, as its harness names it.
    pub of: String,
    /// That item: its number in the store's file of them, and its harness's id of it.
    pub item: u64,
    pub entry: String,
    /// The numbers of the items of the same session or subagent that are not in the thread for it.
    pub left_out: Vec<u64>,
    /// Where they would have been. A subagent of which nothing is in the thread has its place after the item
    /// that started it. None if that is not in the thread either.
    pub spot: Option<Spot>,
}

/// A place between two items, told by the one that is in the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Before(Id),
    After(Id),
}

impl Spot {
    /// The one that is in the thread.
    pub fn item(self) -> Id {
        let (Spot::Before(id) | Spot::After(id)) = self;
        id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    Rewind,
    Late,
    TwoSessions,
    Closed,
    NoCaller,
    CallerLeftOut,
    CallerEnded,
    ReporterLeftOut,
    NoReporter,
    Copied,
    Repeated,
    Unforeseen,
}

/// What fits, and says less in the model than one may want.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// The harness compacted its context inside a segment.
    pub compactions: usize,
    /// Sidethreads whose first item is not a message, so the store does not hold what they were given.
    pub without_brief: usize,
    /// Sidethreads whose items have the ids of several sessions.
    pub of_several_sessions: usize,
    /// Sessions whose first item is not a message, while the turn before had ended: the store does not hold
    /// what began the turn.
    pub without_message: usize,
    /// Turns that a message opens in a sidethread, after its first, and that no link tells the sender of.
    pub unlinked: usize,
    /// Messages in a session from an agent that is no subagent of the thread.
    pub from_elsewhere: usize,
    /// Sessions whose first item follows another item than the one that it comes after.
    pub apart: usize,
    /// Sessions and subagents that the store knows, and has no item of.
    pub silent: usize,
}

/// Which words of a thread a reading keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words {
    All,
    /// Those in [`Shape::items`] alone, and there without most of what the tool calls and their outputs say,
    /// which is most of a thread.
    InItems,
}

/// Reads the thread that `snap` holds. `project` and `name` say which it is.
pub fn shape(snap: &Snapshot, project: &str, name: &str, words: Words) -> Result<Shape> {
    Ok(read(snap, project, name, words)?.0)
}

/// The same, for a thread that is held while it grows: by the [`Growth`] what comes later is taken in.
pub fn growing(snap: &Snapshot, project: &str, name: &str) -> Result<(Shape, Growth)> {
    read(snap, project, name, Words::InItems)
}

fn read(snap: &Snapshot, project: &str, name: &str, words: Words) -> Result<(Shape, Growth)> {
    let Stored {
        streams,
        misfits,
        items,
        silent,
        ids,
    } = stream::read(snap, words)?;
    let mut making = Making {
        shape: Shape {
            thread: core::Thread::new(id("thread", &[project, name])),
            names: HashMap::new(),
            tasks: HashMap::new(),
            items: HashMap::new(),
            stored: items,
            misfits,
            seen: Seen {
                silent,
                ..Seen::default()
            },
        },
        streams: &streams,
        words,
        segments: vec![None; streams.len()],
        rest: vec![None; streams.len()],
        held: HashSet::new(),
        last: None,
        reports: Reports::new(&streams),
        reported: Vec::new(),
    };
    let thread = &mut making.shape.thread;
    thread.start_branch(MAIN, id("branch", &[project, name, MAIN]))?;
    for (s, stream) in streams.iter().enumerate() {
        if matches!(stream.of, Of::Subagent { caller: None, .. }) {
            making.give_up(
                Act::StartSidethread,
                Why::NoCaller,
                s,
                0,
                0..stream.said.len(),
            );
        }
    }
    for (s, i) in stream::in_order(&streams) {
        making.say(s, i);
    }
    making.link_reports();
    let Making {
        mut shape,
        held,
        segments,
        rest,
        reports,
        reported,
        ..
    } = making;
    let last = growth::Last::of(&streams, &reported);
    let ends = growth::ends(&streams, &segments, &rest);
    let growth = Growth::new(snap, &streams, ends, ids, reports, last);
    find_spots(&mut shape.misfits, &streams, &held);
    let items = streams.into_iter().flat_map(|Stream { said, rows, .. }| {
        said.into_iter().map(move |Said { seq, item, .. }| {
            let rows = rows.clone();
            (item_id(&item.id), StoredItem { item, rows, seq })
        })
    });
    shape.items = items.filter(|(id, _)| held.contains(id)).collect();
    Ok((shape, growth))
}

/// Finds where what each misfit leaves out would have been: after the last item before it that the same
/// session or subagent has in the thread, or else before the first. One that leaves nothing out is at its
/// own item. One that has its place keeps it.
fn find_spots(misfits: &mut [Misfit], streams: &[Stream], held: &HashSet<Id>) {
    let named: HashMap<String, &Stream> = streams.iter().map(|s| (s.name(), s)).collect();
    for misfit in misfits.iter_mut().filter(|misfit| misfit.spot.is_none()) {
        let Some(stream) = named.get(&misfit.of) else {
            continue;
        };
        // An item that was taken out of the stream is told by those before it in the store.
        let first = misfit.left_out.first().copied().unwrap_or(misfit.item);
        let place = stream.said.iter().position(|said| said.seq == first);
        let end = place.unwrap_or_else(|| {
            let before = stream.said.iter().rposition(|said| said.seq < first);
            before.map_or(0, |i| i + 1)
        });
        let end = end + usize::from(misfit.left_out.is_empty());
        let end = end.min(stream.said.len());
        let (before, after) = stream.said.split_at(end);
        let id = |said: &Said| Some(item_id(&said.item.id)).filter(|id| held.contains(id));
        let before = before.iter().rev().find_map(id).map(Spot::After);
        misfit.spot = before.or_else(|| after.iter().find_map(id).map(Spot::Before));
    }
}

/// A thread while it is being made.
struct Making<'s> {
    shape: Shape,
    streams: &'s [Stream],
    words: Words,
    /// The segment of each stream, once it has one.
    segments: Vec<Option<Id>>,
    /// The misfit that leaves out the rest of each stream, by its number in the shape's list.
    rest: Vec<Option<usize>>,
    /// The items that are in the thread.
    held: HashSet<Id>,
    /// The session that opened the last segment.
    last: Option<usize>,
    reports: Reports,
    /// The messages of agents, any of which may be a report.
    reported: Vec<At>,
}

impl Making<'_> {
    /// Takes in item `i` of stream `s`, which was said now.
    fn say(&mut self, s: usize, i: usize) {
        if self.rest[s].is_some() {
            return;
        }
        let stream = &self.streams[s];
        match (self.segments[s], &stream.of) {
            (Some(segment), _) => self.add(s, i, segment),
            (None, Of::Session) if i == stream.opening() => self.open_segment(s),
            // It comes in with the turn that the session opens its segment with.
            (None, Of::Session) => {}
            (None, Of::Subagent { caller, .. }) => {
                if let Some(caller) = caller {
                    self.start_sidethread(s, i, *caller);
                }
            }
        }
    }

    /// The session's first turn on the branch, with those before it: a session that is new to the thread
    /// comes in whole. If another session had the branch, it folds first.
    fn open_segment(&mut self, s: usize) {
        let stream = &self.streams[s];
        self.follows_on(s);
        let last = self.shape.thread.branches[MAIN].stack.last();
        let folded = match last.map(|segment| segment.state) {
            Some(State::Open) => self.shape.thread.fold_branch(MAIN),
            _ => Ok(()),
        };
        let opening = stream.opening();
        let before: Vec<usize> = stream.path_to(opening).collect();
        let segment = id("segment", &stream.key(opening));
        let opened = folded.and_then(|()| {
            self.shape.thread.open_segment(
                MAIN,
                stream.id(),
                self.turns(stream, &before),
                segment,
                turn_id(stream, opening),
                self.item(stream, opening),
            )
        });
        if let Err(Refused) = opened {
            let all = 0..stream.said.len();
            return self.give_up(Act::Open, Why::Unforeseen, s, opening, all);
        }
        self.last = Some(s);
        self.place(s, segment);
        for i in before.into_iter().chain([opening]) {
            self.hold(s, i);
        }
    }

    /// Looks at how session `s` begins, beside the one that had the branch before it.
    fn follows_on(&mut self, s: usize) {
        let first = self.streams[s].path[0];
        let of = &self.streams[s].said[first].item;
        let before = self.last.map(|last| &self.streams[last]);
        let before: Vec<&Item> = (before.iter())
            .flat_map(|stream| stream.path.iter().map(|&i| &stream.said[i].item))
            .collect();
        let is_marker = |item: &&&Item| matches!(item.kind, Kind::Marker(_));
        let words = before.iter().rfind(|item| !is_marker(item));
        let goes_on = words.is_some_and(|item| !item.ends_turn);
        if let Some(last) = before.last() {
            self.shape.seen.apart += usize::from(of.parent.as_ref() != Some(&last.id));
        }
        match (of.kind.opens(), goes_on) {
            (true, _) => {}
            (false, true) => self.refuse(Act::AddItem, Why::TwoSessions, s, first, []),
            (false, false) => self.shape.seen.without_message += 1,
        }
    }

    fn start_sidethread(&mut self, s: usize, i: usize, caller: At) {
        let stream = &self.streams[s];
        let sender = item_id(&self.streams[caller.stream].said[caller.i].item.id);
        let segment = id("segment", &stream.key(i));
        let first = self.item(stream, i);
        let started = self.shape.thread.start_sidethread(
            sender,
            stream.id(),
            stream.sidethread_id(),
            segment,
            turn_id(stream, i),
            first,
        );
        if let Err(Refused) = started {
            let why = match self.held.contains(&sender) {
                true => Why::CallerEnded,
                false => Why::CallerLeftOut,
            };
            self.give_up(Act::StartSidethread, why, s, i, 0..stream.said.len());
            if why == Why::CallerEnded
                && let Some(misfit) = self.shape.misfits.last_mut()
            {
                misfit.spot = Some(Spot::After(sender));
            }
            return;
        }
        if let Of::Subagent { description, .. } = &stream.of {
            let tasks = &mut self.shape.tasks;
            tasks.insert(stream.id(), description.clone());
        }
        let sessions = stream.said.iter().map(|said| &said.item.id.session);
        let seen = &mut self.shape.seen;
        seen.of_several_sessions += usize::from(sessions.collect::<HashSet<_>>().len() > 1);
        seen.without_brief += usize::from(!stream.said[i].item.kind.opens());
        self.place(s, segment);
        self.hold(s, i);
    }

    /// A turn, or an item of the last one, in the stream's segment.
    fn add(&mut self, s: usize, i: usize, segment: Id) {
        let stream = &self.streams[s];
        let item = self.item(stream, i);
        let thread = &mut self.shape.thread;
        let added = match stream.said[i].item.kind.opens() {
            true => thread.add_turn(segment, turn_id(stream, i), item),
            false => thread.add_item(segment, item),
        };
        match added {
            Ok(()) => self.hold(s, i),
            Err(Refused) => {
                let why = match stream.is_closed(i) {
                    true => Why::Closed,
                    false => Why::Unforeseen,
                };
                self.give_up(adding(stream, i), why, s, i, stream.taken_from(i));
            }
        }
    }

    /// Stream `s` has a segment now. What is beside its path does not go there.
    fn place(&mut self, s: usize, segment: Id) {
        let stream = &self.streams[s];
        self.segments[s] = Some(segment);
        self.shape.names.insert(stream.id(), stream.name());
        for beside in &stream.beside {
            let why = match beside.is_late {
                true => Why::Late,
                false => Why::Rewind,
            };
            let i = beside.refused;
            let items = beside.items.iter().copied();
            self.refuse(adding(stream, i), why, s, i, items);
        }
    }

    /// Item `i` of stream `s` came into the thread.
    fn hold(&mut self, s: usize, i: usize) {
        let stream = &self.streams[s];
        let of = &stream.said[i].item;
        self.held.insert(item_id(&of.id));
        let is_compaction = matches!(of.kind, Kind::Marker(Marker::Compaction));
        self.shape.seen.compactions += usize::from(is_compaction);
        let at = At { stream: s, i };
        self.reports.said(s, of);
        match of.kind {
            Kind::Work { .. } => self.reported.push(at),
            _ => self.shape.seen.unlinked += usize::from(self.is_later_turn(at)),
        }
    }

    /// Whether a message opens a turn there, after the first, in a sidethread.
    fn is_later_turn(&self, At { stream, i }: At) -> bool {
        let stream = &self.streams[stream];
        let is_later = stream.said[i].item.kind.opens() && i != stream.path[0];
        is_later && matches!(stream.of, Of::Subagent { .. })
    }

    /// Links each report to the item that sent it. This waits until all has been said: a session that comes
    /// in whole brings reports of sidethreads that start after it.
    fn link_reports(&mut self) {
        // One that is not in the thread can still be told as the sender.
        for (s, stream) in self.streams.iter().enumerate() {
            if self.segments[s].is_none() {
                let path = stream.path.iter();
                path.for_each(|&i| self.reports.said(s, &stream.said[i].item));
            }
        }
        for &at in &self.reported {
            let said = &self.streams[at.stream].said[at.i];
            let report = Report {
                stream: at.stream,
                of: self.streams[at.stream].name(),
                seq: said.seq,
                item: &said.item,
                is_later_turn: self.is_later_turn(at),
            };
            let is_held = |sent: Sent| self.segments[sent.stream].is_some();
            link_report(&mut self.shape, &self.reports, &report, is_held);
        }
    }

    /// The turns that items `at` of a stream make.
    fn turns(&self, stream: &Stream, at: &[usize]) -> Vec<core::Turn> {
        let mut turns: Vec<core::Turn> = Vec::new();
        for &i in at {
            match turns.last_mut() {
                Some(turn) if !stream.said[i].item.kind.opens() => {
                    turn.items.push(self.item(stream, i));
                }
                _ => turns.push(core::Turn {
                    id: turn_id(stream, i),
                    items: vec![self.item(stream, i)],
                }),
            }
        }
        turns
    }

    fn item(&self, stream: &Stream, i: usize) -> core::Item {
        let item = &stream.said[i].item;
        core::Item {
            id: item_id(&item.id),
            content: match self.words {
                Words::All => item_text(item, Cut::WHOLE),
                Words::InItems => String::new(),
            },
        }
    }

    /// An act for item `i` of stream `s` was refused, and `items` of the stream are left out for it.
    fn refuse(
        &mut self,
        act: Act,
        why: Why,
        s: usize,
        i: usize,
        items: impl IntoIterator<Item = usize>,
    ) {
        let misfit = Misfit::new(act, why, &self.streams[s], i, items);
        self.shape.misfits.push(misfit);
    }

    /// The same, and nothing more of the stream is taken in: `items` are all that was still to come.
    fn give_up(
        &mut self,
        act: Act,
        why: Why,
        s: usize,
        i: usize,
        items: impl IntoIterator<Item = usize>,
    ) {
        self.rest[s] = Some(self.shape.misfits.len());
        self.refuse(act, why, s, i, items);
    }
}

/// A message of an agent that is in the thread, and may be a report.
struct Report<'i> {
    stream: usize,
    /// The session or subagent that has it, as a person is told of it.
    of: String,
    seq: u64,
    item: &'i Item,
    /// Whether it opens a turn in a sidethread, after its first.
    is_later_turn: bool,
}

/// Links a report to the item that sent it, if there is one. `is_held` says whether an item of a subagent is in
/// the thread. Returns the link, and the sidethread that has it.
fn link_report(
    shape: &mut Shape,
    reports: &Reports,
    report: &Report,
    is_held: impl Fn(Sent) -> bool,
) -> Option<(Id, core::Link)> {
    let own = item_id(&report.item.id);
    let why = match reports.sender(report.stream, report.item) {
        Ok(Some(sent)) => {
            // It is of a subagent, as every sender is.
            let sidethread = reports.sidethread(sent.stream)?;
            match shape.thread.add_link(sidethread, sent.id, own) {
                Ok(()) => return Some((sidethread, (sent.id, own))),
                Err(Refused) if is_held(sent) => Why::Unforeseen,
                Err(Refused) => Why::ReporterLeftOut,
            }
        }
        Ok(None) => {
            let is_session = reports.sidethread(report.stream).is_none();
            shape.seen.from_elsewhere += usize::from(is_session);
            shape.seen.unlinked += usize::from(report.is_later_turn);
            return None;
        }
        Err(calls::Unclear) => Why::NoReporter,
    };
    shape.misfits.push(Misfit {
        act: Act::AddLink,
        why,
        of: report.of.clone(),
        item: report.seq,
        entry: report.item.id.entry.clone(),
        left_out: Vec::new(),
        spot: Some(Spot::After(own)),
    });
    None
}

impl Misfit {
    /// The same at each reading, also when the thread has grown.
    pub fn id(&self) -> Id {
        let (why, ..) = self.why.says();
        id("misfit", &[why, &self.of, &self.item.to_string()])
    }

    fn new(
        act: Act,
        why: Why,
        stream: &Stream,
        i: usize,
        items: impl IntoIterator<Item = usize>,
    ) -> Misfit {
        let said = &stream.said[i];
        Misfit {
            act,
            why,
            of: stream.name(),
            item: said.seq,
            entry: said.item.id.entry.clone(),
            left_out: items.into_iter().map(|i| stream.said[i].seq).collect(),
            spot: None,
        }
    }
}

/// The act that adds item `i` of a stream to a segment: a message opens a turn.
fn adding(stream: &Stream, i: usize) -> Act {
    match stream.said[i].item.kind.opens() {
        true => Act::AddTurn,
        false => Act::AddItem,
    }
}

/// The id of a turn, from its first item.
fn turn_id(stream: &Stream, first: usize) -> Id {
    turn_of(&stream.said[first].item.id)
}

fn turn_of(SourceId { harness, entry, .. }: &SourceId) -> Id {
    id("turn", &[harness, entry])
}

/// The id of an item. As in the store, its harness and entry tell it, in whichever session it was read.
pub fn item_id(SourceId { harness, entry, .. }: &SourceId) -> Id {
    id("item", &[harness, entry])
}

/// The id of a thing of some kind that the store knows by `key`: the same at each reading.
fn id(kind: &str, key: &[&str]) -> Id {
    let mut sum = Context::new(&SHA256);
    for part in [kind].iter().chain(key) {
        sum.update(&(part.len() as u64).to_le_bytes());
        sum.update(part.as_bytes());
    }
    let sum = sum.finish();
    let first = sum.as_ref().iter().take(8);
    Id(first.fold(0, |id, byte| id << 8 | u64::from(*byte)))
}
