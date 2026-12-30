//! The operation that makes a thread: New thread. It is always possible, so it has no condition.

use std::collections::BTreeMap;

use super::{Branch, Id, Sidethread, Thread, Trunk, copied::Copied};

impl Thread {
    /// New thread: makes a thread with an empty trunk, no branches, no deleted branches and no
    /// sidethreads.
    pub fn new(id: Id) -> Self {
        Self {
            id,
            trunk: Trunk::new(),
            branches: BTreeMap::new(),
            deleted_branches: Vec::new(),
            sidethreads: BTreeMap::new(),
            copied: Copied::default(),
        }
    }

    /// A thread of these parts, for a test to compare with one that the operations made. It does not
    /// check that they are as the operations leave them.
    #[doc(hidden)]
    pub fn of_parts(
        id: Id,
        trunk: Trunk,
        branches: BTreeMap<Id, Branch>,
        deleted_branches: Vec<Branch>,
        sidethreads: BTreeMap<Id, Sidethread>,
    ) -> Self {
        let mut thread = Self {
            id,
            trunk,
            branches,
            deleted_branches,
            sidethreads,
            copied: Copied::default(),
        };
        thread.copied = Copied::by(thread.segments());
        thread
    }
}
