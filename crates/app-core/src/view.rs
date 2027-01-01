//! What is on the screen.

use std::sync::Arc;

use crate::{
    index::{Project, ThreadKey},
    list::{BlockId, Kind, Other, Turn},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The sidebar: every project and its threads, in order.
    pub index: Load<Arc<[Project]>>,
    pub open: Option<ThreadKey>,
    /// The thread that the page's address names and the index does not hold. Then none is open.
    pub missing: Option<ThreadKey>,
    /// The list shown in the feed, that of the open thread.
    pub list: Option<ListView>,
}

/// Something the core asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Load<T> {
    #[default]
    Waiting,
    /// With the error, as text for the user.
    Failed(String),
    Loaded(T),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListView {
    pub thread: ThreadKey,
    pub window: Load<WindowView>,
    pub is_working: bool,
    /// The other branches that have gained turns since the thread was opened.
    pub others: Vec<Other>,
    pub trouble: Trouble,
}

/// What could not be read of a thread that was read before, and why. The window shows what was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    /// What it has gained.
    pub news: Option<String>,
    /// More of it, before what was read. It is not asked for again but by the reader.
    pub earlier: Option<String>,
}

/// The run of a list's blocks that the page holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowView {
    /// How many blocks of the list stand above the window.
    pub above: usize,
    /// Whether the thread has more above those, which was not read.
    pub has_earlier: bool,
    /// The turn of the first block, which can have started above. `None` when there is no block.
    pub turn: Option<Turn>,
    pub blocks: Vec<BlockView>,
    /// How many blocks of the list stand below the window.
    pub below: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockView {
    pub id: BlockId,
    pub revision: u64,
    pub kind: Kind,
    pub selected: bool,
    /// The turn that this block starts.
    pub starts: Option<Turn>,
}
