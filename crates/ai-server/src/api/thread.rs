//! What the server tells of a thread: its model as `ai_core::thread` defines it, by permanent ids and
//! with the addresses, and without the contents of items; its latest session; and its items, as they are and
//! in a form to read.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    BranchId, Content, ItemId, ProjectId, SegmentId, SessionId, SidethreadId, ThreadId, TurnId,
};

/// `GET`, with [`OfProject`] as its query: the [`Threads`]. Under it, `/<thread>` is a [`Thread`], and
/// `/<thread>/items/<address>`, with a [`Portion`], the [`Items`] at an address of it: all of a branch, of a
/// sidethread or of a turn, one item, or a run of turns or of items.
pub const THREADS: &str = "/v1/threads";

/// `GET` of `/<item>` under it: the [`ToldItem`].
pub const ITEMS: &str = "/v1/items";

/// How many bytes the items of one answer take at most, but for an item that takes more by itself.
pub const LONGEST_ITEMS: usize = 4 << 20;

/// How many bytes of the archive are read to tell the items of one answer at most, but for an item that
/// takes more by itself: 16 MiB. The others of its line are told with it, as they are read by then. An item
/// may say far less than its line has, as one with a picture does. The archive is read in blocks of up to
/// 1 MiB, each of which counts whole. Where this cuts an answer, the first item of the
/// [`rest`](Items::rest) was read too.
pub const LONGEST_READ: u64 = 16 << 20;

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
    /// Null where the project was given none.
    pub project_name: Option<String>,
    pub name: String,
}

/// The query that asks for a part of the items at an address.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Portion {
    /// The item to begin with, as [`Items::rest`] tells it. Without it, they begin with the first.
    pub from: Option<ItemId>,
    /// How many bytes the items may take in the answer, if fewer than [`LONGEST_ITEMS`]. One that takes more
    /// by itself is given alone. Of what is read for them, [`LONGEST_READ`] is the limit in any case.
    pub most: Option<usize>,
}

/// Items in the order of the thread.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Items {
    pub items: Vec<ToldItem>,
    /// The first of those that this answer had no room for: [`Portion::from`] of the request for them. Null
    /// where there are none.
    pub rest: Option<ItemId>,
}

/// An item as it is, and as its harness's reader tells it, which is not stored but made for each answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToldItem {
    pub id: ItemId,
    /// The harness of its session.
    pub harness: String,
    /// When it was said, as its harness wrote. Null where that tells no time, or cannot be read. The time of
    /// a turn is that of its first item.
    pub time: Option<Timestamp>,
    pub says: Says,
    /// What could not be told of it: why it is unknown, or what the reader does not know in its line, which
    /// what it says lacks. Each is a sentence, or the reader's name for what it does not know. Where a line
    /// has several items, each has all the notes of the line. Empty where there are none.
    pub notes: Vec<String>,
    /// Of an item in the archive, where its line is there, whose bytes the archive gives as they are.
    pub content: Content,
}

/// What an item says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Says {
    /// The user's words; in the session of a subagent, those of whoever gave it its task.
    User { text: String },
    /// A message from another agent.
    Agent {
        from: String,
        text: String,
        /// What the harness put before the agent's words, for the model to read.
        notice: Option<String>,
    },
    /// The assistant's words.
    Assistant { text: String },
    ToolCall {
        /// The harness's own, which the result of the call has too.
        call: String,
        name: String,
        input: Value,
    },
    ToolResult {
        call: String,
        output: String,
        /// Whether the tool failed. Null where the harness does not write that.
        has_failed: Option<bool>,
    },
    /// An event of the harness, which is nobody's words.
    Marker(Marker),
    /// It cannot be told what it says. The [`notes`](ToldItem::notes) of the item say why.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "marker", rename_all = "kebab-case")]
pub enum Marker {
    /// The harness compacted its context here.
    Compaction,
    /// The harness has its own summary of what it compacted here.
    Summary,
    /// The user stopped the run.
    Interrupt,
    /// The model's run failed.
    Failed {
        /// What the harness wrote of it, which may be nothing.
        error: String,
        /// The harness tells that the turn goes on all the same, as where a tool still runs.
        #[serde(default)]
        goes_on: bool,
    },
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
    /// Null where no segment of a branch or of the trunk names one.
    pub latest_session: Option<LatestSession>,
}

/// The session of a thread's segment that was opened last, of those on its trunk and its branches, the
/// deleted ones too. That of a sidethread is a subagent's or a fork's, and is none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestSession {
    pub id: SessionId,
    pub harness: String,
    /// The folder that it began in, as the first lines of its file in the archive tell it. Null where they
    /// tell none in the first 4 MiB or cannot be read, or the session was never read in.
    pub folder: Option<PathBuf>,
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
