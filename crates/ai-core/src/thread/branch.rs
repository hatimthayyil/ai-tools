//! A branch: work in progress, with its stack and its base.

use super::{Id, Segment, State};

/// An ordered list of segments.
pub type Stack = Vec<Segment>;

/// A count of segments from the start of a trunk, from 0 to its tip.
pub type Base = usize;

/// An id, a base and a stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub id: Id,
    pub base: Base,
    pub stack: Stack,
}

/// Whether a stack has an open segment. It has at most one: Open a segment sees to that.
pub(super) fn has_open_segment(stack: &[Segment]) -> bool {
    stack.iter().any(|segment| segment.state == State::Open)
}

/// Ends the open segment of a stack, if it has one.
pub(super) fn end_open_segment(stack: &mut [Segment]) {
    for segment in stack {
        segment.state = State::Ended;
    }
}
