//! What the records add up to, in memory: the sessions and threads, as `ai_core::thread` defines them,
//! and the user's memory. It is worked out from them and kept nowhere else.
//!
//! `ai_core` numbers things for itself. Here each permanent id has such a number, given in the order of
//! the records, so a model that is read again from them has the same.

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
};

use ai_core::thread::{
    Address, Branch, Id, Item, Place, RULES_VERSION, Refused, Segment, Sessions, Sidethread, State,
    Thread, Turn, TurnAddress, address_of_branch, address_of_sidethread, own_turns_of, turns_of,
    turns_on_trunk,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde::de::IgnoredAny;

use super::{
    memory::{Memory, MemoryRecord},
    reached,
    record::{Operation, Record, Wrote},
};
use crate::api::{
    self, AnyId, Aside, HarnessOperation, NameProject, NotAProjectName, NotAThreadName, OnThread,
    OperationId, Point, ProjectId, ThreadId, ThreadOperation, check_project_name,
    check_thread_name,
};

/// Where a record is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    /// The device's place in [`Model::devices`].
    device: u32,
    sequence_number: u64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Model {
    ids: Ids,
    /// In the order in which they began to add to the store.
    devices: Vec<Device>,
    sessions: Sessions,
    threads: BTreeMap<Id, Named>,
    /// Of each project that was given one.
    project_names: HashMap<ProjectId, String>,
    pub archived: super::block::Archived,
    /// The log of operations on threads and of the namings of projects, by their places.
    log: Vec<Id>,
    pub memory: Memory,
}

/// A thread, and what `ai_core` does not know of it.
#[derive(Clone, Debug, PartialEq)]
struct Named {
    name: String,
    project: ProjectId,
    thread: Thread,
    /// The place in the log of the last operation on it, or the last naming of its project. Nothing else
    /// changes what is told of a thread.
    changed: u64,
}

#[derive(Debug, PartialEq)]
struct Device {
    id: String,
    /// The sequence number after the last of its records that the model has seen.
    next: u64,
}

/// The permanent ids by their numbers, and the numbers by the ids.
#[derive(Clone, Debug, Default, PartialEq)]
struct Ids {
    known: Vec<Known>,
    numbers: HashMap<AnyId, u64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Known {
    id: AnyId,
    /// The record that made the thing.
    at: At,
}

impl Ids {
    /// The number of a thing that is made.
    fn make(&mut self, id: impl Into<AnyId>, at: At) -> Result<Id, Refused> {
        let id = id.into();
        if let Some(&number) = self.numbers.get(&id) {
            return Err(Refused::IdIsTaken(Id(number)));
        }
        let number = self.known.len() as u64;
        self.known.push(Known { id, at });
        self.numbers.insert(id, number);
        Ok(Id(number))
    }

    fn known(&self, id: impl Into<AnyId>) -> Option<Id> {
        self.numbers.get(&id.into()).copied().map(Id)
    }

    /// The number of a thing that is there already. If it is not, a number that no thing has: what it is
    /// asked for refuses it, and tells of it.
    fn find(&mut self, id: impl Into<AnyId>, at: At) -> Id {
        let id = id.into();
        match self.make(id, at) {
            Ok(new) => new,
            Err(_) => Id(self.numbers[&id]),
        }
    }

    fn id(&self, Id(number): Id) -> AnyId {
        self.known[number as usize].id
    }

    /// The id of a thing that the model holds as being of the kind of `T`.
    fn of<T: TryFrom<AnyId, Error: fmt::Debug>>(&self, id: Id) -> T {
        T::try_from(self.id(id)).expect("the model holds each id as what it is of")
    }

    /// Forgets the ids numbered `from` and on.
    fn forget(&mut self, from: usize) {
        for known in self.known.drain(from..) {
            self.numbers.remove(&known.id);
        }
    }
}

/// A record that waits for its place in the log.
enum Unplaced {
    Operation(Operation),
    ProjectName(NameProject),
}

impl Unplaced {
    fn id(&self) -> OperationId {
        match self {
            Unplaced::Operation(operation) => operation.id,
            Unplaced::ProjectName(name) => name.id,
        }
    }
}

/// Why an operation was not done.
enum Why {
    Rule(Refused),
    NoThread(Id),
    Name(NotAThreadName),
    /// Another thread of the project has the name.
    NameIsTaken {
        name: String,
        project: ProjectId,
        thread: Id,
    },
    ProjectName(NotAProjectName),
    /// Another project has the name.
    ProjectNameIsTaken {
        name: String,
        project: ProjectId,
    },
    /// It would be a child thread without its parent.
    NoParent {
        name: String,
        parent: String,
        project: ProjectId,
    },
    HasChildren {
        name: String,
        children: Vec<String>,
    },
    /// `ai_core` leaves this to whoever keeps several threads.
    SessionIsInAnotherThread {
        session: Id,
        thread: Id,
    },
    NotTheLastTurn {
        turn: Id,
        session: Id,
    },
    /// In the memory's own words.
    Memory(String),
}

impl From<Refused> for Why {
    fn from(refused: Refused) -> Why {
        Why::Rule(refused)
    }
}

impl From<NotAThreadName> for Why {
    fn from(refused: NotAThreadName) -> Why {
        Why::Name(refused)
    }
}

impl From<NotAProjectName> for Why {
    fn from(refused: NotAProjectName) -> Why {
        Why::ProjectName(refused)
    }
}

impl Model {
    /// The model that the records of `db` say.
    pub fn read(db: &Connection) -> Result<Model> {
        let mut model = Model::default();
        for (device, last) in devices(db)? {
            let device_place = u32::try_from(model.devices.len())?;
            model.devices.push(Device {
                id: device.clone(),
                next: last + 1,
            });
            let mut records = db.prepare(
                "SELECT sequence_number, kind, body FROM record
                 WHERE device = ? AND sequence_number > 0 ORDER BY sequence_number",
            )?;
            let mut rows = records.query([&device])?;
            let mut waiting = None;
            let mut next = 1;
            while let Some(row) = rows.next()? {
                let sequence_number = row.get(0)?;
                let at = At {
                    device: device_place,
                    sequence_number,
                };
                let cannot = || format!("Record {sequence_number} of {device} cannot be read");
                ensure!(
                    sequence_number == next,
                    "Record {next} of {device} is missing."
                );
                next += 1;
                Record::read(row.get_ref(1)?.as_str()?, row.get_ref(2)?.as_str()?)
                    .and_then(|record| model.take_in(record, at, &mut waiting))
                    .with_context(cannot)?;
            }
            ensure!(next == last + 1, "Record {next} of {device} is missing.");
            if let Some((operation, _)) = waiting {
                bail!("The operation {} has no place in the log.", operation.id());
            }
        }
        Ok(model)
    }

    /// Repeats what a record says. An operation waits for its place in the log.
    fn take_in(
        &mut self,
        record: Record<IgnoredAny>,
        at: At,
        waiting: &mut Option<(Unplaced, At)>,
    ) -> Result<()> {
        let mut wait = |unplaced| {
            ensure!(
                waiting.replace((unplaced, at)).is_none(),
                "The operation before it has no place in the log."
            );
            Ok(())
        };
        let done = match record {
            Record::Device(_) => bail!("A device begins once."),
            Record::Harness(Wrote { rules, wrote }) => {
                knows(rules)?;
                self.harness(&wrote, at)
            }
            Record::Aside(aside) => self.put_aside(&aside, at),
            Record::Block(block) => self.archive(&block, at),
            Record::Operation(operation) => {
                knows(operation.rules)?;
                return wait(Unplaced::Operation(operation));
            }
            Record::ProjectName(name) => return wait(Unplaced::ProjectName(name)),
            Record::Placement(placement) => {
                let Some((operation, at)) = waiting.take() else {
                    bail!("No operation waits for a place in the log.");
                };
                ensure!(
                    placement.operation == operation.id() && placement.place == self.placed(),
                    "It is not the next in the log."
                );
                let placed = match operation {
                    Unplaced::Operation(operation) => self.thread(&operation.into(), at),
                    Unplaced::ProjectName(name) => self.name_project(&name, at),
                };
                placed.map(|_| ())
            }
            Record::Memory(record) => self.remember(record, at),
        };
        done.map_err(anyhow::Error::msg)
    }

    /// Where the records of `device` are, from `sequence_number` on. The device is one that has records.
    pub fn at(&self, device: &str, sequence_number: u64) -> Result<At> {
        let device = self.devices.iter().position(|its| its.id == device);
        Ok(At {
            device: u32::try_from(device.context("The device has no records")?)?,
            sequence_number,
        })
    }

    /// The number that the next record of `device` has, as far as the model has seen the records.
    pub fn next_of(&self, device: &str) -> Option<u64> {
        let device = self.devices.iter().find(|its| its.id == device);
        device.map(|device| device.next)
    }

    /// Notes that the model has seen the records of `device` up to the one before `next`.
    pub fn has_seen(&mut self, device: &str, next: u64) {
        if let Some(device) = self.devices.iter_mut().find(|its| its.id == device) {
            device.next = next;
        }
    }

    /// The device and the sequence number of the record that made the thing with this id.
    pub fn record_of(&self, id: impl Into<AnyId>) -> Option<(&str, u64)> {
        let Id(number) = self.ids.known(id)?;
        Some(self.name_of(self.ids.known[number as usize].at))
    }

    /// The device and the sequence number of the record at `at`.
    pub fn name_of(&self, at: At) -> (&str, u64) {
        (&self.devices[at.device as usize].id, at.sequence_number)
    }

    /// Whether the turn is one of the session's, and has ended.
    pub fn has_ended(&self, end: &api::TurnEnd) -> bool {
        let (session, turn) = (self.ids.known(end.session), self.ids.known(end.turn));
        let turns = session.and_then(|id| Some(&self.sessions.get(id)?.turns));
        // From the end, where it is most likely asked about.
        turns.is_some_and(|turns| {
            let mut turns = turns.iter().rev();
            turns.any(|its| Some(its.id) == turn && its.state == State::Ended)
        })
    }

    /// Takes in a block of the archive, which the record at `at` lists. Refused, it says why.
    pub fn archive(&mut self, block: &super::block::Block, at: At) -> Result<(), String> {
        let session = block.passage.span.file.session;
        if self.ids.known(session).is_none() {
            return Err(format!("there is no session {session}"));
        }
        self.archived.take_in(block, at)
    }

    /// Takes in an item that is in no turn of its session, which the record at `at` holds. Refused, it
    /// changes nothing and says why.
    pub fn put_aside<C>(&mut self, aside: &Aside<C>, at: At) -> Result<(), String> {
        self.try_to(|Model { ids, sessions, .. }| {
            let session = ids.find(aside.session, at);
            if sessions.get(session).is_none() {
                return Err(Refused::NoSession(session).into());
            }
            ids.make(aside.item.id, at)?;
            Ok(())
        })
    }

    /// The turn that a session is in.
    pub fn open_turn(&self, session: api::SessionId) -> Option<api::TurnId> {
        let last = self.sessions.get(self.ids.known(session)?)?.turns.last()?;
        (last.state == State::Open).then(|| self.ids.of(last.id))
    }

    /// The open segments that name a session, each with its thread.
    pub fn open_segments_of(&self, session: api::SessionId) -> Vec<(ThreadId, api::SegmentId)> {
        let session = self.ids.known(session);
        let is_its = |its: &&Segment| its.state == State::Open && Some(its.session_id) == session;
        let of = |(&thread, named): (&Id, &Named)| {
            let its = segments(&named.thread).filter(is_its);
            its.map(|its| (self.ids.of(thread), self.ids.of(its.id)))
                .collect::<Vec<_>>()
        };
        self.threads.iter().flat_map(of).collect()
    }

    /// A branch of a thread that is not deleted.
    pub fn branch(&self, thread: ThreadId, branch: api::BranchId) -> Option<&Branch> {
        let named = self.threads.get(&self.ids.known(thread)?)?;
        named.thread.branches.get(&self.ids.known(branch)?)
    }

    /// Whether `number` is that of the thing with this id.
    pub fn is(&self, number: Id, id: impl Into<AnyId>) -> bool {
        self.ids.known(id) == Some(number)
    }

    /// The items of each turn of a session, in their order.
    pub fn items_of(&self, session: api::SessionId) -> Vec<Vec<api::ItemId>> {
        let session = self.ids.known(session).and_then(|id| self.sessions.get(id));
        self.items_of_each(session.into_iter().flat_map(|session| &session.turns))
    }

    /// The items of each turn of the trunk up to the base of a branch, or up to its tip for a branch that is to
    /// be folded, and then of the branch, in their order. `None` if the thread has no such branch.
    pub fn items_on(
        &self,
        thread: ThreadId,
        branch: api::BranchId,
        is_to_fold: bool,
    ) -> Option<Vec<Vec<api::ItemId>>> {
        let branch = self.branch(thread, branch)?;
        let trunk = &self.threads.get(&self.ids.known(thread)?)?.thread.trunk;
        let base = match is_to_fold {
            true => trunk.len(),
            false => branch.base,
        };
        let below = trunk.iter().take(base).map(|landed| &landed.segment);
        Some(self.items_of_each(turns_of(below.chain(&branch.stack))))
    }

    fn items_of_each<'a>(&self, turns: impl Iterator<Item = &'a Turn>) -> Vec<Vec<api::ItemId>> {
        let of = |turn: &Turn| turn.items.iter().map(|item| self.ids.of(item.id)).collect();
        turns.map(of).collect()
    }

    /// Whether `operations` would be done, one after another, or why not; `begins` is a session that begins
    /// before them, unless it is there. They are tried on a copy of what they look at, which takes a while
    /// where the store is large.
    pub fn on_a_copy(
        &self,
        begins: Option<api::NewSession>,
        operations: &[api::Operation],
    ) -> Result<(), String> {
        let mut copy = Model {
            ids: self.ids.clone(),
            sessions: self.sessions.clone(),
            threads: self.threads.clone(),
            project_names: self.project_names.clone(),
            ..Model::default()
        };
        // No record is made, so it is never looked up.
        let at = At {
            device: 0,
            sequence_number: 0,
        };
        if let Some(session) = begins.filter(|its| copy.ids.known(its.id).is_none()) {
            let begin = HarnessOperation::<api::Content>::BeginSession(session);
            copy.harness(&begin, at)?;
        }
        operations.iter().try_for_each(|operation| match operation {
            api::Operation::Harness(operation) => copy.harness(operation, at),
            api::Operation::Thread(operation) => copy.thread(operation, at).map(|_| ()),
            api::Operation::NameProject(operation) => copy.name_project(operation, at).map(|_| ()),
        })
    }

    /// Does what a harness did, which the record at `at` says. Refused, it changes nothing and says why.
    pub fn harness<C>(&mut self, operation: &HarnessOperation<C>, at: At) -> Result<(), String> {
        self.try_to(|Model { ids, sessions, .. }| {
            match operation {
                HarnessOperation::BeginSession(new) => {
                    let id = ids.make(new.id, at)?;
                    sessions.begin_session(id, &new.harness, &new.key)?;
                }
                HarnessOperation::BeginTurn(new) => {
                    let turn = ids.make(new.id, at)?;
                    let first = without_content(ids.make(new.first_item.id, at)?);
                    sessions.begin_turn(ids.find(new.session, at), turn, first)?;
                }
                HarnessOperation::AddItem(new) => {
                    let item = without_content(ids.make(new.item.id, at)?);
                    sessions.add_item(ids.find(new.session, at), item)?;
                }
                HarnessOperation::EndTurn(end) => {
                    let (session, turn) = (ids.find(end.session, at), ids.find(end.turn, at));
                    let last = sessions
                        .get(session)
                        .and_then(|session| session.turns.last());
                    if last.is_some_and(|last| last.id != turn) {
                        return Err(Why::NotTheLastTurn { turn, session });
                    }
                    sessions.end_turn(session)?;
                }
            }
            Ok(())
        })
    }

    /// Does an operation on a thread, which the record at `at` says, and tells its place in the log.
    /// Refused, it changes nothing and says why.
    pub fn thread(&mut self, operation: &ThreadOperation, at: At) -> Result<u64, String> {
        let place = self.placed();
        self.try_to(|model| {
            let id = model.ids.make(operation.id, at)?;
            model.on_thread(operation.thread, &operation.operation, at)?;
            model.log.push(id);
            let thread = model.ids.find(operation.thread, at);
            if let Some(named) = model.threads.get_mut(&thread) {
                named.changed = place;
            }
            Ok(())
        })?;
        Ok(place)
    }

    /// Names a project, which the record at `at` says, and tells the place of that in the log. Refused, it
    /// changes nothing and says why.
    pub fn name_project(&mut self, operation: &NameProject, at: At) -> Result<u64, String> {
        let place = self.placed();
        self.try_to(|model| {
            let NameProject { id, project, name } = operation;
            let id = model.ids.make(*id, at)?;
            check_project_name(name)?;
            let mut names = model.project_names.iter();
            if let Some((&other, _)) = names.find(|&(its, other)| its != project && other == name) {
                return Err(Why::ProjectNameIsTaken {
                    name: name.clone(),
                    project: other,
                });
            }
            model.project_names.insert(*project, name.clone());
            model.log.push(id);
            let threads = model.threads.values_mut();
            for named in threads.filter(|named| named.project == *project) {
                named.changed = place;
            }
            Ok(())
        })?;
        Ok(place)
    }

    /// How many operations are in the log.
    pub fn placed(&self) -> u64 {
        self.log.len() as u64
    }

    /// The threads that changed since a point, and the present point.
    pub fn changes(&self, since: Option<&Point>) -> api::Changes {
        let from = match since {
            Some(point) => self.place_of(point),
            None => Some(self.placed()),
        };
        let changed = self.threads.iter();
        let changed = changed.filter(|(_, its)| from.is_none_or(|from| its.changed >= from));
        api::Changes {
            point: self.point(),
            is_whole: from.is_none(),
            threads: changed.map(|its| self.listed(its)).collect(),
        }
    }

    /// Behind the last operation in the log: its place and its id. Another store, or an older copy of this
    /// one that went on, has another operation there. Before the first operation it is empty.
    fn point(&self) -> Point {
        Point(match self.log.last() {
            Some(last) => format!("{}.{}", self.placed(), self.ids.id(*last)),
            None => String::new(),
        })
    }

    /// The place of the next operation after a point; `None` if the point is none of this log's.
    fn place_of(&self, Point(text): &Point) -> Option<u64> {
        if text.is_empty() {
            // Every log begins there, and whoever has it knows of no thread.
            return Some(0);
        }
        let (place, last) = text.split_once('.')?;
        let (place, last): (u64, OperationId) = (place.parse().ok()?, last.parse().ok()?);
        let at = usize::try_from(place).ok()?.checked_sub(1)?;
        let is_there = self.ids.known(last)? == *self.log.get(at)?;
        is_there.then_some(place)
    }

    /// Takes in what a record of the user's memory says, which is at `at`. Refused, it changes nothing and
    /// says why.
    pub fn remember(&mut self, record: MemoryRecord, at: At) -> Result<(), String> {
        self.try_to(|model| {
            if let Some(id) = record.makes() {
                model.ids.make(id, at)?;
            }
            model.memory.take_in(record).map_err(Why::Memory)
        })
    }

    fn on_thread(&mut self, thread: ThreadId, operation: &OnThread, at: At) -> Result<(), Why> {
        let Model {
            ids,
            sessions,
            threads,
            ..
        } = self;
        if let OnThread::NewThread { name, project } = operation {
            let id = ids.make(thread, at)?;
            can_be_named(threads, id, name, *project)?;
            let named = Named {
                name: name.clone(),
                project: *project,
                thread: Thread::new(id),
                changed: 0,
            };
            threads.insert(id, named);
            return Ok(());
        }
        let id = ids.find(thread, at);
        if let OnThread::OpenSegment { session, .. } | OnThread::StartSidethread { session, .. } =
            operation
        {
            let session = ids.find(*session, at);
            let other = threads
                .values()
                .map(|other| &other.thread)
                .find(|other| other.id != id && has_session(other, session));
            if let Some(other) = other {
                return Err(Why::SessionIsInAnotherThread {
                    session,
                    thread: other.id,
                });
            }
        }
        let named = threads.get(&id).ok_or(Why::NoThread(id))?;
        let renamed = match operation {
            OnThread::RenameThread { name } => Some((name.clone(), named.project)),
            OnThread::MoveThread { project } => Some((named.name.clone(), *project)),
            _ => None,
        };
        if let Some((name, project)) = &renamed {
            has_no_children(threads, named)?;
            can_be_named(threads, id, name, *project)?;
        }
        let named = threads.get_mut(&id).ok_or(Why::NoThread(id))?;
        if let Some((name, project)) = renamed {
            (named.name, named.project) = (name, project);
            return Ok(());
        }
        let thread = &mut named.thread;
        match operation {
            OnThread::NewThread { .. }
            | OnThread::RenameThread { .. }
            | OnThread::MoveThread { .. } => unreachable!("it was done above"),
            OnThread::StartBranch { branch, name } => {
                thread.start_branch(ids.make(*branch, at)?, name.clone())
            }
            OnThread::RenameBranch { branch, name } => {
                thread.rename_branch(ids.find(*branch, at), name.clone())
            }
            OnThread::OpenSegment {
                branch,
                session,
                segment,
            } => {
                let segment = ids.make(*segment, at)?;
                let (branch, session) = (ids.find(*branch, at), ids.find(*session, at));
                thread.open_segment(sessions, branch, session, segment)
            }
            OnThread::Sync { segment } => thread.sync(sessions, ids.find(*segment, at)),
            OnThread::FoldBranch { branch } => thread.fold_branch(sessions, ids.find(*branch, at)),
            OnThread::LandBranch { branch } => thread.land_branch(sessions, ids.find(*branch, at)),
            OnThread::DeleteBranch { branch } => {
                thread.delete_branch(sessions, ids.find(*branch, at))
            }
            OnThread::RestoreBranch { branch } => thread.restore_branch(ids.find(*branch, at)),
            OnThread::StartSidethread {
                session,
                sender,
                sidethread,
                segment,
            } => {
                let sidethread = ids.make(*sidethread, at)?;
                let segment = ids.make(*segment, at)?;
                let (session, sender) = (ids.find(*session, at), ids.find(*sender, at));
                thread.start_sidethread(sessions, session, sender, sidethread, segment)
            }
            OnThread::AddLink {
                sidethread,
                inside,
                outside,
            } => thread.add_link(
                ids.find(*sidethread, at),
                ids.find(*inside, at),
                ids.find(*outside, at),
            ),
        }?;
        Ok(())
    }

    /// Runs `change`. If it is refused, the ids it was given that are new are forgotten: `ai_core` changes
    /// nothing then, and `change` asks it last.
    fn try_to(&mut self, change: impl FnOnce(&mut Model) -> Result<(), Why>) -> Result<(), String> {
        let before = self.ids.known.len();
        change(self).map_err(|why| {
            let why = self.tell(why);
            self.ids.forget(before);
            why
        })
    }

    fn tell(&self, why: Why) -> String {
        let id = |id| self.ids.id(id);
        match why {
            Why::NoThread(thread) => format!("there is no thread {}", id(thread)),
            Why::Name(refused) => refused.to_string(),
            Why::NameIsTaken {
                name,
                project,
                thread,
            } => format!(
                "the project {project} has a thread named '{name}', {}",
                id(thread)
            ),
            Why::ProjectName(refused) => refused.to_string(),
            Why::ProjectNameIsTaken { name, project } => {
                format!("the project {project} has the name '{name}'")
            }
            Why::NoParent {
                name,
                parent,
                project,
            } => format!(
                "'{name}' names a child thread, and no other thread of the project {project} is named \
                 '{parent}'"
            ),
            Why::HasChildren { name, children } => format!(
                "the thread '{name}' has child threads, which would be left without it: {}",
                children.join(", ")
            ),
            Why::SessionIsInAnotherThread { session, thread } => {
                format!(
                    "the session {} is in the thread {}",
                    id(session),
                    id(thread)
                )
            }
            Why::NotTheLastTurn { turn, session } => format!(
                "the turn {} is not the last of the session {}",
                id(turn),
                id(session)
            ),
            Why::Memory(why) => why,
            // Its sentences name things by their numbers, and hold no other number.
            Why::Rule(refused) => {
                let text = refused.to_string();
                let words = text.split(' ').map(|word| match word.parse() {
                    Ok(number) => id(Id(number)).to_string(),
                    Err(_) => word.to_owned(),
                });
                words.collect::<Vec<_>>().join(" ")
            }
        }
    }

    /// The session with this number, as it began.
    pub fn session(&self, id: Id) -> Option<api::NewSession> {
        let session = self.sessions.get(id)?;
        Some(api::NewSession {
            id: self.ids.of(id),
            harness: session.harness.clone(),
            key: session.key.clone(),
        })
    }

    pub fn segment_id(&self, segment: &Segment) -> api::SegmentId {
        self.ids.of(segment.id)
    }

    /// The harness of a session, and the harness's own id of it.
    pub fn harness_of(&self, session: api::SessionId) -> Option<(&str, &str)> {
        let session = self.sessions.get(self.ids.known(session)?)?;
        Some((&session.harness, &session.key))
    }

    /// The threads of `project`, or of every project.
    pub fn threads(&self, project: Option<ProjectId>) -> Vec<api::ListedThread> {
        self.threads
            .iter()
            .filter(|(_, named)| project.is_none_or(|project| named.project == project))
            .map(|its| self.listed(its))
            .collect()
    }

    fn listed(&self, (&id, named): (&Id, &Named)) -> api::ListedThread {
        api::ListedThread {
            id: self.ids.of(id),
            project: named.project,
            project_name: self.project_names.get(&named.project).cloned(),
            name: named.name.clone(),
        }
    }

    pub fn told(&self, id: ThreadId) -> Option<api::Thread> {
        let named = self.threads.get(&self.ids.known(id)?)?;
        let told = Told {
            ids: &self.ids,
            sessions: &self.sessions,
            addresses: addresses(&named.thread),
        };
        Some(told.thread(named))
    }

    /// The items at an address of a thread: that item, or all of that turn, branch or sidethread, or of each
    /// in the run. `None` if the thread does not have all of them.
    pub fn items_at(&self, thread: ThreadId, address: Address) -> Option<Vec<api::ItemId>> {
        let thread = &self.threads.get(&self.ids.known(thread)?)?.thread;
        let (turns, first_item, items) = match address {
            Address::Branch(count) => (turns_on(thread, Place::Branch(count))?.collect(), 0, None),
            Address::Sidethread(count) => {
                let turns = turns_on(thread, Place::Sidethread(count))?;
                (turns.collect(), 0, None)
            }
            Address::Turn(turn) => (turns_at(thread, turn, 1)?, 0, None),
            Address::Turns(run) => (turns_at(thread, run.first(), run.how_many())?, 0, None),
            Address::Item(item) => (turns_at(thread, item.turn, 1)?, item.number, Some(1)),
            Address::Items(run) => {
                let first = run.first();
                let turns = turns_at(thread, first.turn, 1)?;
                (turns, first.number, Some(run.how_many()))
            }
        };
        let all = turns.iter().flat_map(|turn| &turn.items);
        let chosen: Vec<_> = all
            .skip(first_item)
            .take(items.unwrap_or(usize::MAX))
            .map(|item| self.ids.of(item.id))
            .collect();
        items
            .is_none_or(|items| items == chosen.len())
            .then_some(chosen)
    }
}

/// Refuses a record that was checked under other rules than these, which could take it otherwise. The
/// version that changes the rules says how it takes older records.
fn knows(rules: u32) -> Result<()> {
    ensure!(
        rules <= RULES_VERSION,
        "It was checked under version {rules} of the rules, and this ai knows none after \
         {RULES_VERSION}. Update ai."
    );
    ensure!(
        rules == RULES_VERSION,
        "It was checked under version {rules} of the rules, which this ai, of version \
         {RULES_VERSION}, no longer repeats."
    );
    Ok(())
}

/// Every device that has records, in the order in which they began, with its last sequence number.
fn devices(db: &Connection) -> Result<Vec<(String, u64)>> {
    let mut devices = Vec::new();
    for (device, last) in reached(db)? {
        let (kind, body): (String, String) = db.query_row(
            "SELECT kind, body FROM record WHERE device = ? AND sequence_number = 0",
            [&device],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let Record::<IgnoredAny>::Device(begun) = Record::read(&kind, &body)? else {
            bail!("The first record of {device} does not say what the store held before it.");
        };
        devices.push((begun.after, device, last));
    }
    devices.sort_by_key(|(after, ..)| after.len());
    let mut before = BTreeMap::new();
    for (after, device, last) in &devices {
        ensure!(
            *after == before,
            "Records of several devices were added at the same time, which this ai cannot put in order. \
             Update ai."
        );
        before.insert(device.clone(), *last);
    }
    Ok(devices
        .into_iter()
        .map(|(_, device, last)| (device, last))
        .collect())
}

/// `ai_core` compares contents to see whether a turn of a session is still the one that was copied. Here
/// it always is, as a record never changes. So the contents stay in the database.
fn without_content(id: Id) -> Item {
    Item {
        id,
        content: String::new(),
    }
}

/// Whether the thread `id` can have this name in this project: it is a thread's name, no other thread there
/// has it, and for a child thread its parent is there.
fn can_be_named(
    threads: &BTreeMap<Id, Named>,
    id: Id,
    name: &str,
    project: ProjectId,
) -> Result<(), Why> {
    check_thread_name(name)?;
    let other = |name: &str| {
        let mut others = threads.iter().filter(|&(&its, _)| its != id);
        others.find(|(_, other)| other.project == project && other.name == name)
    };
    if let Some((&thread, _)) = other(name) {
        return Err(Why::NameIsTaken {
            name: name.to_owned(),
            project,
            thread,
        });
    }
    match parent(name) {
        Some(parent) if other(parent).is_none() => Err(Why::NoParent {
            name: name.to_owned(),
            parent: parent.to_owned(),
            project,
        }),
        _ => Ok(()),
    }
}

/// Refuses a thread that has child threads in its project.
fn has_no_children(threads: &BTreeMap<Id, Named>, named: &Named) -> Result<(), Why> {
    let mut children: Vec<_> = threads
        .values()
        .filter(|its| its.project == named.project && parent(&its.name) == Some(&named.name))
        .map(|its| its.name.clone())
        .collect();
    if children.is_empty() {
        return Ok(());
    }
    children.sort();
    Err(Why::HasChildren {
        name: named.name.clone(),
        children,
    })
}

/// The name of the parent, if this is the name of a child thread.
fn parent(name: &str) -> Option<&str> {
    name.split_once('.').map(|(parent, _)| parent)
}

fn has_session(thread: &Thread, session: Id) -> bool {
    segments(thread).any(|segment| segment.session_id == session)
}

fn segments(thread: &Thread) -> impl Iterator<Item = &Segment> {
    let of_sidethreads = thread.sidethreads.values().map(|its| &its.segment);
    segments_of_branches(thread).chain(of_sidethreads)
}

/// Those on the trunk and on the branches.
fn segments_of_branches(thread: &Thread) -> impl Iterator<Item = &Segment> {
    let on_trunk = thread.trunk.iter().map(|landed| &landed.segment);
    let on_stacks = branches(thread).flat_map(|branch| &branch.stack);
    on_trunk.chain(on_stacks)
}

/// The session of the segment of a branch that was opened last: ids are numbered in the order of the records
/// that make them.
fn latest_session(thread: &Thread) -> Option<Id> {
    let latest = segments_of_branches(thread).max_by_key(|segment| segment.id)?;
    Some(latest.session_id)
}

/// The branches, the deleted ones too.
fn branches(thread: &Thread) -> impl Iterator<Item = &Branch> {
    thread.branches.values().chain(&thread.deleted_branches)
}

/// The turn with this address and those after it, `how_many` in all.
fn turns_at(thread: &Thread, first: TurnAddress, how_many: usize) -> Option<Vec<&Turn>> {
    let turns = turns_on(thread, first.on)?.skip(first.number);
    let turns: Vec<_> = turns.take(how_many).collect();
    (turns.len() == how_many).then_some(turns)
}

/// The turns that have numbers there, in order; `None` if there is no such branch or sidethread.
fn turns_on(thread: &Thread, on: Place) -> Option<Box<dyn Iterator<Item = &Turn> + '_>> {
    Some(match on {
        Place::Trunk => Box::new(turns_on_trunk(&thread.trunk)),
        Place::Branch(count) => {
            let branch = branches(thread).find(|branch| branch.count == count)?;
            Box::new(own_turns_of(&thread.trunk, branch))
        }
        Place::Sidethread(count) => {
            let mut sidethreads = thread.sidethreads.values();
            let sidethread = sidethreads.find(|sidethread| sidethread.count == count)?;
            Box::new(sidethread.segment.turns.iter())
        }
    })
}

/// The addresses of every turn of a thread. To ask `ai_core` for each would go through the thread for
/// each.
fn addresses(thread: &Thread) -> HashMap<Id, Vec<String>> {
    let mut addresses: HashMap<Id, Vec<String>> = HashMap::new();
    let mut add = |on, turns: &mut dyn Iterator<Item = &Turn>| {
        for (number, turn) in turns.enumerate() {
            let address = TurnAddress { on, number }.to_string();
            addresses.entry(turn.id).or_default().push(address);
        }
    };
    add(Place::Trunk, &mut turns_on_trunk(&thread.trunk));
    for branch in branches(thread) {
        let mut turns = own_turns_of(&thread.trunk, branch);
        add(Place::Branch(branch.count), &mut turns);
    }
    for sidethread in thread.sidethreads.values() {
        let mut turns = sidethread.segment.turns.iter();
        add(Place::Sidethread(sidethread.count), &mut turns);
    }
    addresses
}

/// A thread's parts as the server tells them.
struct Told<'a> {
    ids: &'a Ids,
    sessions: &'a Sessions,
    addresses: HashMap<Id, Vec<String>>,
}

impl Told<'_> {
    fn thread(&self, named: &Named) -> api::Thread {
        let thread = &named.thread;
        let mut branches: Vec<_> = thread.branches.values().map(|b| self.branch(b)).collect();
        branches.sort_by_key(|branch| branch.count);
        let sidethreads = thread.sidethreads.values();
        let mut sidethreads: Vec<_> = sidethreads.map(|s| self.sidethread(s)).collect();
        sidethreads.sort_by_key(|sidethread| sidethread.count);
        api::Thread {
            id: self.ids.of(thread.id),
            project: named.project,
            name: named.name.clone(),
            trunk: thread
                .trunk
                .iter()
                .map(|landed| api::LandedSegment {
                    branch: self.ids.of(landed.branch_id),
                    segment: self.segment(&landed.segment),
                })
                .collect(),
            branches,
            deleted_branches: thread
                .deleted_branches
                .iter()
                .map(|b| self.branch(b))
                .collect(),
            sidethreads,
            latest_session: latest_session(thread).and_then(|id| self.latest_session(id)),
        }
    }

    fn latest_session(&self, id: Id) -> Option<api::LatestSession> {
        Some(api::LatestSession {
            id: self.ids.of(id),
            harness: self.sessions.get(id)?.harness.clone(),
            // The archive tells it.
            folder: None,
        })
    }

    fn branch(&self, branch: &Branch) -> api::Branch {
        api::Branch {
            id: self.ids.of(branch.id),
            address: address_of_branch(branch).to_string(),
            count: branch.count,
            name: branch.name.clone(),
            base: branch.base,
            stack: branch.stack.iter().map(|s| self.segment(s)).collect(),
        }
    }

    fn sidethread(&self, sidethread: &Sidethread) -> api::Sidethread {
        let link = |&(inside, outside): &(Id, Id)| api::Link {
            inside: self.ids.of(inside),
            outside: self.ids.of(outside),
        };
        api::Sidethread {
            id: self.ids.of(sidethread.id),
            address: address_of_sidethread(sidethread).to_string(),
            count: sidethread.count,
            segment: self.segment(&sidethread.segment),
            links: sidethread.links.iter().map(link).collect(),
        }
    }

    fn segment(&self, segment: &Segment) -> api::Segment {
        api::Segment {
            id: self.ids.of(segment.id),
            session: self.ids.of(segment.session_id),
            is_open: segment.state == State::Open,
            turns: segment.turns.iter().map(|turn| self.turn(turn)).collect(),
        }
    }

    fn turn(&self, turn: &Turn) -> api::Turn {
        api::Turn {
            id: self.ids.of(turn.id),
            is_open: turn.state == State::Open,
            addresses: self.addresses.get(&turn.id).cloned().unwrap_or_default(),
            items: turn.items.iter().map(|item| self.ids.of(item.id)).collect(),
        }
    }
}
