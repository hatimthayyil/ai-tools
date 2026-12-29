//! A sidethread: the work of a subagent or fork, and its links to the rest of the thread.

use super::{Id, Segment};

/// The ids of two items from two different segments. The operations put the item in the sidethread
/// first.
///
/// Which of them is first has no meaning. `==` does compare it.
pub type Link = (Id, Id);

/// An id, a count given by Start a sidethread, a segment and an ordered list of links. Each link has
/// the id of one item in that segment and the id of one item outside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidethread {
    pub id: Id,
    pub count: usize,
    pub segment: Segment,
    pub links: Vec<Link>,
}

/// Whether one of some sidethreads has a link of these two ids.
pub(super) fn has_link_of<'a>(
    sidethreads: impl IntoIterator<Item = &'a Sidethread>,
    one: Id,
    other: Id,
) -> bool {
    sidethreads
        .into_iter()
        .flat_map(|sidethread| &sidethread.links)
        .any(|&link| link == (one, other) || link == (other, one))
}
