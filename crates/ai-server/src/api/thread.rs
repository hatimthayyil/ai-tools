//! What the server tells of a thread: its model as `ai_core::thread` defines it, by permanent ids and
//! with the addresses, and without the contents of items.

use serde::{Deserialize, Serialize};

use super::{
    BranchId, Item, ItemId, ProjectId, SegmentId, SessionId, SidethreadId, ThreadId, TurnId,
};

/// `GET`, with [`OfProject`] as its query: the [`Threads`]. Under it, `/<thread>` is a [`Thread`], and
/// `/<thread>/items/<address>` the [`Items`] at an address of it, which is of a turn, of an item, or of a
/// run of either.
pub const THREADS: &str = "/v1/threads";

/// `GET` of `/<item>` under it: the [`Item`].
pub const ITEMS: &str = "/v1/items";

/// The query that asks for the threads of one project. Without it, those of every project are told.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfProject {
    pub project: Option<ProjectId>,
}

/// In the order in which they were made.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Threads {
    pub threads: Vec<ListedThread>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedThread {
    pub id: ThreadId,
    pub project: ProjectId,
    pub name: String,
}

/// Items with their contents, in the order of the thread.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Items {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: ThreadId,
    pub project: ProjectId,
    pub name: String,
    pub trunk: Vec<LandedSegment>,
    /// By count.
    pub branches: Vec<Branch>,
    /// In the order in which they were deleted.
    pub deleted_branches: Vec<Branch>,
    /// By count.
    pub sidethreads: Vec<Sidethread>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandedSegment {
    /// The branch that landed it.
    pub branch: BranchId,
    pub segment: Segment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub id: BranchId,
    pub address: String,
    pub count: usize,
    pub name: String,
    pub base: usize,
    pub stack: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sidethread {
    pub id: SidethreadId,
    pub address: String,
    pub count: usize,
    pub segment: Segment,
    pub links: Vec<Link>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// The item in the sidethread.
    pub inside: ItemId,
    pub outside: ItemId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub id: SegmentId,
    pub session: SessionId,
    pub is_open: bool,
    pub turns: Vec<Turn>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: TurnId,
    pub is_open: bool,
    /// The one on the trunk if it has landed, then the one on its branch; or the one in its sidethread.
    /// An item's address is one of these, a dot, and the item's place in `items`, from 0.
    pub addresses: Vec<String>,
    pub items: Vec<ItemId>,
}
