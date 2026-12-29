//! The operation that makes a thread: New thread. It is always possible, so it has no condition.

use std::collections::BTreeMap;

use super::{Id, Thread, Trunk};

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
        }
    }
}
