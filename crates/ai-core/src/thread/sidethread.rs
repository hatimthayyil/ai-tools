//! A sidethread: the work of a subagent or fork, and its links to the rest of the thread.

use super::{Id, Segment};

/// The ids of two items from two different segments.
///
/// Which of them is first has no meaning. `==` does compare it.
pub type Link = (Id, Id);

/// An id, a segment and an ordered list of links. Each link has the id of one item in that segment
/// and the id of one item outside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidethread {
    pub id: Id,
    pub segment: Segment,
    pub links: Vec<Link>,
}

/// Whether one of some sidethreads has a link of these two ids.
pub(super) fn has_link_of(sidethreads: &[Sidethread], one: Id, other: Id) -> bool {
    sidethreads
        .iter()
        .flat_map(|sidethread| &sidethread.links)
        .any(|&link| link == (one, other) || link == (other, one))
}
