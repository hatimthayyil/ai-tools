//! The numbers of turns and items, which never change.
//!
//! Number: Counted from 0. Of a turn on a trunk: its position among the trunk's turns. Of a turn of
//! a branch: its position among the branch's own turns, which are those of the trunk's segments with
//! the branch's id, then those of its stack, taken in order. Of a turn of a sidethread: its position
//! in the sidethread's segment. Of an item: its position in its turn.
//!
//! What is not there has no number. The addresses in `address.rs` are made of these numbers.

use super::{Branch, Id, LandedSegment, Sidethread, Turn, segment::turns_of, segments_of_trunk};

/// The turns on a trunk, in their order.
pub fn turns_on_trunk(trunk: &[LandedSegment]) -> impl Iterator<Item = &Turn> {
    turns_of(segments_of_trunk(trunk))
}

/// A branch's own turns, in their order: the ones it has landed, then the ones of its stack.
pub fn own_turns_of<'a>(
    trunk: &'a [LandedSegment],
    branch: &'a Branch,
) -> impl Iterator<Item = &'a Turn> {
    let landed = trunk
        .iter()
        .filter(|landed| landed.branch_id == branch.id)
        .map(|landed| &landed.segment);
    turns_of(landed.chain(&branch.stack))
}

/// The number of the turn with this id, on a trunk.
pub fn number_on_trunk(trunk: &[LandedSegment], turn_id: Id) -> Option<usize> {
    turns_on_trunk(trunk).position(|turn| turn.id == turn_id)
}

/// The number of the turn with this id, on its branch.
pub fn number_on_branch(trunk: &[LandedSegment], branch: &Branch, turn_id: Id) -> Option<usize> {
    own_turns_of(trunk, branch).position(|turn| turn.id == turn_id)
}

/// The number of the turn with this id, in its sidethread.
pub fn number_in_sidethread(sidethread: &Sidethread, turn_id: Id) -> Option<usize> {
    let mut turns = sidethread.segment.turns.iter();
    turns.position(|turn| turn.id == turn_id)
}

/// The number of the item with this id, in its turn.
pub fn number_in_turn(turn: &Turn, item_id: Id) -> Option<usize> {
    turn.items.iter().position(|item| item.id == item_id)
}
