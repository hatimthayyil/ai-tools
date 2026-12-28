//! A turn: one step of the conversation, with the items in it. The ids that all things have are
//! here too, and the states of turns and segments.

/// A value given to a thing when it is made. The thing keeps it, and no other thing is ever given
/// the same value. A copy of a thing has the id of that thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(pub u64);

/// An id and a content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: Id,
    pub content: String,
}

/// One of two values: open or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Ended,
}

/// An id, a state and an ordered list of items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: Id,
    pub state: State,
    pub items: Vec<Item>,
}

/// Whether some turn among these is open.
pub(super) fn has_open_turn(turns: &[Turn]) -> bool {
    turns.iter().any(|turn| turn.state == State::Open)
}
