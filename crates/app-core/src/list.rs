//! The blocks of a thread that were read, and the part of them that the page holds.
//!
//! A thread is read from its end upwards, so what was read always goes to its end.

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
    /// Tool calls and their results, and what cannot be told.
    Tools,
    /// Something that happened to the conversation, such as a compaction or an interrupt.
    Marker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub number: u64,
    /// When it began; `None` when that is not known.
    pub time: Option<Timestamp>,
}

/// What was read of a thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// Oldest first, up to the thread's end.
    pub blocks: Vec<Block>,
    /// Whether the thread has more before them.
    pub has_earlier: bool,
    /// Whether the turn of the first of them began before it.
    pub is_within_turn: bool,
    /// Whether its last item tells that somebody is at work on it.
    pub is_working: bool,
    /// The branches that are not read, and have gained turns since the thread was opened.
    pub others: Vec<Other>,
}

/// A branch of a thread, beside the one that is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    pub branch: BranchKey,
    /// What the user reads.
    pub name: String,
}

/// Which branch of a thread: the id that `ai`'s server gave it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BranchKey(pub String);

/// An end of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    First,
    Last,
}

/// A thread's blocks once they are read, the window on them, and the selection.
#[derive(Debug)]
pub(crate) struct List {
    read: Reading,
    /// The window's greatest length. The list has its own, since it can grow.
    bound: usize,
    /// How far the window moves at once.
    step: usize,
    /// The position of the window's first block.
    first: usize,
    /// `None` only when there is no block.
    selected: Option<BlockId>,
    /// Whether the window is to move up once more was read.
    is_to_move_up: bool,
}

impl List {
    /// Selects the newest block, with the window at the end.
    pub(crate) fn new(read: Reading, limits: Limits) -> List {
        List {
            bound: limits.bound(),
            step: 2 * limits.margin(),
            first: read.blocks.len().saturating_sub(limits.bound()),
            selected: read.blocks.last().map(|b| b.id.clone()),
            read,
            is_to_move_up: false,
        }
    }

    pub(crate) fn selected(&self) -> Option<&BlockId> {
        self.selected.as_ref()
    }

    pub(crate) fn is_working(&self) -> bool {
        self.read.is_working
    }

    pub(crate) fn others(&self) -> &[Other] {
        &self.read.others
    }

    /// Takes in the thread as it was read again: more of it, if `is_earlier`, or what it has gained. A window
    /// at the end stays there, and so does a selection of the newest block. Any other window stays where it
    /// is, unless it waits for more to move up to.
    pub(crate) fn take(&mut self, read: Reading, is_earlier: bool) {
        let blocks = &self.read.blocks;
        let moves_up = is_earlier && std::mem::take(&mut self.is_to_move_up);
        // Who waits for more above is not at the end, though the window may be.
        let is_at_end = self.window().end == blocks.len() && !moves_up;
        let is_newest = blocks.last().map(|b| &b.id) == self.selected.as_ref();
        // The first of them that is there still: one at the start of what was read can have grown upwards,
        // and then has another id.
        let kept = blocks[self.window()].iter().enumerate().find_map(|(n, b)| {
            let at = read.blocks.iter().position(|new| new.id == b.id)?;
            Some(at.saturating_sub(n))
        });
        let most = read.blocks.len().saturating_sub(self.bound);
        self.first = match kept {
            Some(at) if !is_at_end => at.min(most),
            Some(at) => at.max(most),
            None => most,
        };
        if is_newest
            || !read
                .blocks
                .iter()
                .any(|b| Some(&b.id) == self.selected.as_ref())
        {
            self.selected = read.blocks.last().map(|b| b.id.clone());
        }
        self.read = read;
        if moves_up {
            self.first = self.first.saturating_sub(self.step);
        }
    }

    /// Moves the window on, as the reader has come near to its `edge`, where the block `at` stands. Whether
    /// more is to be read for it. Nothing happens if another block stands there by now.
    pub(crate) fn reach(&mut self, edge: Edge, at: &BlockId) -> bool {
        let window = self.window();
        let blocks = &self.read.blocks[window.clone()];
        let stands = match edge {
            Edge::First => blocks.first(),
            Edge::Last => blocks.last(),
        };
        if stands.is_none_or(|b| b.id != *at) {
            return false;
        }
        match edge {
            Edge::First => {
                self.is_to_move_up = self.first == 0 && self.read.has_earlier;
                self.first = self.first.saturating_sub(self.step);
                self.first <= self.step && self.read.has_earlier
            }
            Edge::Last => {
                let most = self.read.blocks.len().saturating_sub(self.bound);
                self.first = (self.first + self.step).min(most);
                false
            }
        }
    }

    /// Moves the window to the thread's end.
    pub(crate) fn go_to_end(&mut self) {
        self.is_to_move_up = false;
        self.first = self.read.blocks.len().saturating_sub(self.bound);
    }

    fn window(&self) -> Range<usize> {
        self.first..self.read.blocks.len().min(self.first + self.bound)
    }

    fn starts_turn(&self, at: usize) -> bool {
        let blocks = &self.read.blocks;
        match at {
            0 => !self.read.is_within_turn,
            _ => blocks[at - 1].turn != blocks[at].turn,
        }
    }

    pub(crate) fn view(&self) -> WindowView {
        let window = self.window();
        WindowView {
            above: window.start,
            has_earlier: self.read.has_earlier,
            below: self.read.blocks.len() - window.end,
            turn: self.read.blocks.get(window.start).map(|b| b.turn),
            blocks: window
                .map(|at| {
                    let b = &self.read.blocks[at];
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
