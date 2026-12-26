//! What is on the screen.

use std::sync::Arc;

use crate::{
    index::{Project, ThreadId},
    list::{BlockId, Kind, Turn},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The sidebar: every project and its threads, in order.
    pub index: Load<Arc<[Project]>>,
    pub open: Option<ThreadId>,
    /// The thread that the page's address names and the index does not hold. Then none is open.
    pub missing: Option<ThreadId>,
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
    pub thread: ThreadId,
    pub window: Load<WindowView>,
}

/// The run of a list's blocks that the page holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowView {
    /// How many blocks of the list stand above the window.
    pub above: usize,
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
