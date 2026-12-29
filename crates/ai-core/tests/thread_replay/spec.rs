//! The types of `spec/thread/machine_replay.qnt`, as Quint writes their values, and what each is in
//! Rust. A field that a type here does not name fails the test, so that a new one is not
//! passed over. The fields of an operation or a look itself are not held to that: `switch!` passes
//! over one that `main.rs` does not name.

use std::collections::{BTreeMap, BTreeSet};

use ai_core::thread::{self, Id};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: u64,
    content: String,
}

#[derive(Deserialize)]
#[serde(tag = "tag")]
enum State {
    Open,
    Ended,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    id: u64,
    state: State,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    id: u64,
    harness: String,
    key: String,
    turns: Vec<Turn>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Segment {
    id: u64,
    session_id: u64,
    state: State,
    turns: Vec<Turn>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LandedSegment {
    segment: Segment,
    branch_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    id: u64,
    count: usize,
    name: String,
    base: usize,
    stack: Vec<Segment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidethread {
    id: u64,
    count: usize,
    segment: Segment,
    links: Vec<(u64, u64)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Thread {
    id: u64,
    trunk: Vec<LandedSegment>,
    branches: Vec<Branch>,
    deleted_branches: Vec<Branch>,
    sidethreads: Vec<Sidethread>,
}

/// An address in its parts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    letter: String,
    numbers: Vec<usize>,
}

impl Address {
    /// The parts make one text: the letter, and the numbers with a dot between each two.
    pub fn text(&self) -> String {
        let numbers: Vec<String> = self.numbers.iter().map(usize::to_string).collect();
        format!("{}{}", self.letter, numbers.join("."))
    }
}

/// What each operation can be given so that its condition holds.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Possible {
    pub begin_session: BTreeSet<(String, String)>,
    pub begin_turn: BTreeSet<u64>,
    pub add_item: BTreeSet<u64>,
    pub end_turn: BTreeSet<u64>,
    pub rename_branch: BTreeSet<u64>,
    pub open_segment: BTreeSet<(u64, u64)>,
    pub sync: BTreeSet<u64>,
    pub fold_branch: BTreeSet<u64>,
    pub land_branch: BTreeSet<u64>,
    pub delete_branch: BTreeSet<u64>,
    pub restore_branch: BTreeSet<u64>,
    pub start_sidethread: BTreeSet<(u64, u64)>,
    pub add_link: BTreeSet<(u64, u64, u64)>,
}

pub fn all<T, U: From<T>>(things: Vec<T>) -> Vec<U> {
    things.into_iter().map(U::from).collect()
}

/// A set in the specification, and by id in Rust.
fn by_id<T, U: From<T>>(things: Vec<T>, id_of: impl Fn(&U) -> Id) -> BTreeMap<Id, U> {
    let things = things.into_iter().map(U::from);
    things.map(|thing| (id_of(&thing), thing)).collect()
}

impl From<Item> for thread::Item {
    fn from(item: Item) -> Self {
        Self {
            id: Id(item.id),
            content: item.content,
        }
    }
}

impl From<State> for thread::State {
    fn from(state: State) -> Self {
        match state {
            State::Open => Self::Open,
            State::Ended => Self::Ended,
        }
    }
}

impl From<Turn> for thread::Turn {
    fn from(turn: Turn) -> Self {
        Self {
            id: Id(turn.id),
            state: turn.state.into(),
            items: all(turn.items),
        }
    }
}

impl From<Session> for thread::Session {
    fn from(session: Session) -> Self {
        Self::new(
            Id(session.id),
            session.harness,
            session.key,
            all(session.turns),
        )
    }
}

impl From<Segment> for thread::Segment {
    fn from(segment: Segment) -> Self {
        Self {
            id: Id(segment.id),
            session_id: Id(segment.session_id),
            state: segment.state.into(),
            turns: all(segment.turns),
        }
    }
}

impl From<LandedSegment> for thread::LandedSegment {
    fn from(landed: LandedSegment) -> Self {
        Self {
            segment: landed.segment.into(),
            branch_id: Id(landed.branch_id),
        }
    }
}

impl From<Branch> for thread::Branch {
    fn from(branch: Branch) -> Self {
        Self {
            id: Id(branch.id),
            count: branch.count,
            name: branch.name,
            base: branch.base,
            stack: all(branch.stack),
        }
    }
}

impl From<Sidethread> for thread::Sidethread {
    fn from(sidethread: Sidethread) -> Self {
        let links = sidethread.links.into_iter();
        Self {
            id: Id(sidethread.id),
            count: sidethread.count,
            segment: sidethread.segment.into(),
            links: links.map(|(one, other)| (Id(one), Id(other))).collect(),
        }
    }
}

impl From<Thread> for thread::Thread {
    fn from(thread: Thread) -> Self {
        Self {
            id: Id(thread.id),
            trunk: all(thread.trunk),
            branches: by_id(thread.branches, |branch: &thread::Branch| branch.id),
            deleted_branches: all(thread.deleted_branches),
            sidethreads: by_id(thread.sidethreads, |its: &thread::Sidethread| its.id),
        }
    }
}
