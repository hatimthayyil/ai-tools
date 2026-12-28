//! A segment: the unit that is placed in a thread.

use super::{Id, State, Turn};

/// An id, the id of a session, a state and an ordered list of turns. Each is a copy of a turn of
/// that session. In that session, these turns stand next to each other, in the same order. Only the
/// last turn of an open segment may be other than a whole copy of an ended turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub id: Id,
    pub session_id: Id,
    pub state: State,
    pub turns: Vec<Turn>,
}

/// The turns of some segments, taken in order.
pub fn turns_of<'a>(
    segments: impl IntoIterator<Item = &'a Segment>,
) -> impl Iterator<Item = &'a Turn> {
    segments.into_iter().flat_map(|segment| &segment.turns)
}
