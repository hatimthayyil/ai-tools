//! A segment: the unit that is placed in a thread.

use super::{Id, Turn};

/// One of two values: open or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Ended,
}

/// An id, the id of a session, a state and an ordered list of turns. In that session, these turns
/// stand next to each other, in the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub id: Id,
    pub session_id: Id,
    pub state: State,
    pub turns: Vec<Turn>,
}
