//! The blocks of a thread, and the part of them that the page holds.

use std::ops::Range;

use jiff::Timestamp;

use crate::{
    state::Limits,
    view::{BlockView, WindowView},
};

/// The unit of the feed: a message, a reply, or the tool calls between two of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// No other block of the list has it.
    pub id: BlockId,
    /// Goes up when the block's text changes.
    pub revision: u64,
    pub kind: Kind,
    /// The turn it is in. Blocks of one turn stand together, and all say the same of it.
    pub turn: Turn,
}

/// A block's name, which it keeps when the thread is read again.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub String);

/// Who speaks in a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    User,
    /// Another agent, with a message.
    Agent,
    Assistant,
    /// Tool calls and their results.
    Tools,
    /// Something that happened to the conversation, such as a compaction or an interrupt.
    Marker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub number: u64,
    /// When it began.
    pub time: Timestamp,
}

/// A thread's blocks once they are read, the window on them, and the selection.
#[derive(Debug)]
pub(crate) struct List {
    blocks: Vec<Block>,
    /// The window's greatest length. The list has its own, since it can grow.
    bound: usize,
    /// The position of the window's first block.
    first: usize,
    /// In the window. `None` only when there is no block.
    selected: Option<BlockId>,
}

impl List {
    /// Selects the newest block, with the window at the end.
    pub(crate) fn new(blocks: Vec<Block>, limits: Limits) -> List {
        List {
            bound: limits.bound(),
            first: blocks.len().saturating_sub(limits.bound()),
            selected: blocks.last().map(|b| b.id.clone()),
            blocks,
        }
    }

    pub(crate) fn selected(&self) -> Option<&BlockId> {
        self.selected.as_ref()
    }

    fn window(&self) -> Range<usize> {
        self.first..self.blocks.len().min(self.first + self.bound)
    }

    /// The first block of a turn, and so the list's first.
    fn starts_turn(&self, at: usize) -> bool {
        at == 0 || self.blocks[at - 1].turn != self.blocks[at].turn
    }

    pub(crate) fn view(&self) -> WindowView {
        let window = self.window();
        WindowView {
            above: window.start,
            below: self.blocks.len() - window.end,
            turn: self.blocks.get(window.start).map(|b| b.turn),
            blocks: window
                .map(|at| {
                    let b = &self.blocks[at];
                    BlockView {
                        id: b.id.clone(),
                        revision: b.revision,
                        kind: b.kind,
                        selected: self.selected.as_ref() == Some(&b.id),
                        starts: self.starts_turn(at).then_some(b.turn),
                    }
                })
                .collect(),
        }
    }
}
