//! The trees of summaries over the notes. A tree has at most one summary for each run; every tree has the
//! same notes. The memory is read from the current one.

use serde::{Deserialize, Serialize};

use super::Run;

/// `GET`: the [`Trees`]. `POST` with a [`TreeChange`]: makes the change and answers with them, or with 409
/// if it is refused.
pub const TREES: &str = "/v1/memory/trees";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trees {
    /// The tree that a view reads.
    pub current: u64,
    /// The tree that is being written in place of the current one. New summaries go to it while there is
    /// one, and else to the current tree.
    pub building: Option<u64>,
    /// By number. A dropped one is not here, and its number is not given again.
    pub trees: Vec<Tree>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    pub number: u64,
    /// How many of its summaries are to be written again. They hold until then.
    pub stale: u64,
    /// How many summaries can be written now. Others wait for these.
    pub due: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeChange {
    /// Every summary that covers one of these notes is to be written again, in the tree being built. If
    /// there is none, a copy of the current tree becomes it.
    RewriteOver(Run),
    /// The summary of this run is to be written again, in the same tree as with [`TreeChange::RewriteOver`].
    RewriteSummary(Run),
    /// This tree becomes the current one.
    Use(u64),
    /// This tree is dropped. It cannot be the current one.
    Drop(u64),
}
