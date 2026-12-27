//! The trunk: the settled part of a thread, shared by its branches.

use super::{Id, Segment};

/// A segment on a trunk, with the id of the branch that landed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LandedSegment {
    pub segment: Segment,
    pub branch_id: Id,
}

/// An ordered list of segments, each with the id of the branch that landed it.
pub type Trunk = Vec<LandedSegment>;

/// The segments of a trunk, in their order, without the ids of the branches.
pub fn segments_of_trunk(trunk: &[LandedSegment]) -> impl Iterator<Item = &Segment> {
    trunk.iter().map(|landed| &landed.segment)
}

/// Of a trunk: how many segments it has.
pub fn tip(trunk: &[LandedSegment]) -> usize {
    trunk.len()
}
