//! A copy of a turn: what a thread holds of a turn that the harness wrote.
//!
//! Copy of a turn: A turn with the id of the other, whose items are the first items of the other,
//! one or more, each with the same id and content, in the same order. It is whole when it has every
//! item that the other now has, and the other's state. A copy that is not whole is open.
//!
//! A copy is a turn, so it has the type of one. The turns of sessions are the harness's, and the
//! turns of segments are copies.

use super::{State, Turn};

/// Whether a turn is a whole copy of another. An operation makes one by cloning the turn.
fn is_whole_copy_of(turn: &Turn, other: &Turn) -> bool {
    turn == other
}

/// Whether a turn is a copy of another, whole or behind.
pub(super) fn is_copy_of(turn: &Turn, other: &Turn) -> bool {
    turn.id == other.id
        && !turn.items.is_empty()
        && other.items.starts_with(&turn.items)
        && (is_whole_copy_of(turn, other) || turn.state == State::Open)
}

/// Whether some turns have a copy of this one among them. The id says so.
pub(super) fn have_a_copy_of<'a>(turns: impl IntoIterator<Item = &'a Turn>, other: &Turn) -> bool {
    turns.into_iter().any(|turn| turn.id == other.id)
}
