//! A branch: work in progress, with its stack and its base.

use super::{Id, Segment};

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
