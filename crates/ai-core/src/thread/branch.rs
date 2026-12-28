//! A branch: work in progress, with its count, its name, its stack, its base and its view.

use super::{Id, LandedSegment, Segment, State, segments_of_trunk};

/// An ordered list of segments.
pub type Stack = Vec<Segment>;

/// How many segments of a trunk, taken from its start: from 0 to its tip.
pub type Base = usize;

/// A text that a person gives to a thing, and may change.
pub type Name = String;

/// An id, a count given by Start, a name, a base and a stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub id: Id,
    pub count: usize,
    pub name: Name,
    pub base: Base,
    pub stack: Stack,
}

/// Of a trunk and a branch with base n: the first n segments of the trunk, then the segments of the
/// branch's stack.
pub fn view<'a>(
    trunk: &'a [LandedSegment],
    branch: &'a Branch,
) -> impl Iterator<Item = &'a Segment> {
    segments_of_trunk(trunk)
        .take(branch.base)
        .chain(&branch.stack)
}

/// The open segment of a stack, if it has one. It is the last one: Open a segment adds at the end,
/// and only when no segment is open.
pub(super) fn open_segment_of(stack: &[Segment]) -> Option<&Segment> {
    stack.last().filter(|last| last.state == State::Open)
}

/// Leaves nothing open in a stack. If it has an open segment, that one is ended, or taken away if
/// it holds no turn.
pub(super) fn leave_nothing_open(stack: &mut Stack) {
    if open_segment_of(stack).is_some_and(|open| open.turns.is_empty()) {
        stack.pop();
    } else if let Some(last) = stack.last_mut() {
        last.state = State::Ended;
    }
}
