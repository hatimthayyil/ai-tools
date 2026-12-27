//! The types of `spec/thread/machine_replay.qnt`, as Quint writes their values, and what each is in
//! Rust. A field that a type here does not name fails the test, so that a new one is not
//! passed over. The fields of an act or a look itself are not held to that: `switch!` passes over
//! one that `main.rs` does not name.

use std::collections::BTreeMap;

use ai_core::thread::{self, Id};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    id: u64,
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    id: u64,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(tag = "tag")]
enum State {
    Open,
    Ended,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Segment {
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
    base: usize,
    stack: Vec<Segment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidethread {
    id: u64,
    segment: Segment,
    links: Vec<(u64, u64)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Thread {
    id: u64,
    trunk: Vec<LandedSegment>,
    branches: BTreeMap<String, Branch>,
    deleted_branches: Vec<(String, Branch)>,
    sidethreads: Vec<Sidethread>,
}

pub type TurnNumbers = BTreeMap<u64, usize>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Seen {
    pub view: Vec<Segment>,
    pub segment_numbers: BTreeMap<u64, usize>,
    pub turn_numbers: TurnNumbers,
    pub item_numbers: BTreeMap<u64, usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskedToOpen {
    pub session: u64,
    pub turns: Vec<Turn>,
    pub holds: BTreeMap<String, bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Conditions {
    pub start_branch: BTreeMap<String, bool>,
    pub open_segment: Vec<AskedToOpen>,
    pub fold_branch: BTreeMap<String, bool>,
    pub land_branch: BTreeMap<String, bool>,
    pub delete_branch: BTreeMap<String, bool>,
    pub restore_branch: BTreeMap<(String, String), bool>,
    pub add_turn: BTreeMap<u64, bool>,
    pub add_item: BTreeMap<u64, bool>,
    pub start_sidethread: BTreeMap<(u64, u64), bool>,
    pub add_link: BTreeMap<(u64, u64, u64), bool>,
}

pub fn all<T, U: From<T>>(things: Vec<T>) -> Vec<U> {
    things.into_iter().map(U::from).collect()
}

impl From<Item> for thread::Item {
    fn from(item: Item) -> Self {
        Self {
            id: Id(item.id),
            content: item.content,
        }
    }
}

impl From<Turn> for thread::Turn {
    fn from(turn: Turn) -> Self {
        Self {
            id: Id(turn.id),
            items: all(turn.items),
        }
    }
}

impl From<Segment> for thread::Segment {
    fn from(segment: Segment) -> Self {
        Self {
            id: Id(segment.id),
            session_id: Id(segment.session_id),
            state: match segment.state {
                State::Open => thread::State::Open,
                State::Ended => thread::State::Ended,
            },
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
            base: branch.base,
            stack: all(branch.stack),
        }
    }
}

impl From<Sidethread> for thread::Sidethread {
    fn from(sidethread: Sidethread) -> Self {
        Self {
            id: Id(sidethread.id),
            segment: sidethread.segment.into(),
            links: sidethread
                .links
                .into_iter()
                .map(|(one, other)| (Id(one), Id(other)))
                .collect(),
        }
    }
}

impl From<Thread> for thread::Thread {
    /// The specification's sidethreads are a set. Here they are in the order of their ids, which is
    /// the order in which a run starts them.
    fn from(mut thread: Thread) -> Self {
        thread.sidethreads.sort_by_key(|sidethread| sidethread.id);
        Self {
            id: Id(thread.id),
            trunk: all(thread.trunk),
            branches: thread
                .branches
                .into_iter()
                .map(|(name, branch)| (name, branch.into()))
                .collect(),
            deleted_branches: thread
                .deleted_branches
                .into_iter()
                .map(|(name, branch)| (name, branch.into()))
                .collect(),
            sidethreads: all(thread.sidethreads),
        }
    }
}
