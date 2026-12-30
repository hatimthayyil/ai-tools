//! The trees of summaries over the notes. A tree has at most one summary for each run; every tree has the
//! same notes. The memory is read from the current one.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Run, Writer};
use crate::api::{SummaryId, TreeId};

/// `GET`: the [`Trees`]. `POST` with a [`TreeChange`]: makes the change and answers with them, or with 409
/// if it is refused. `POST` with [`NewSummaries`] of `/<n>/summaries` under it: adds them all to tree n and
/// answers with [`AddedSummaries`], or adds none and answers with 409.
pub const TREES: &str = "/v1/memory/trees";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trees {
    /// The tree that a view reads.
    pub current: u64,
    /// The tree that is being written in place of the current one. New summaries go to it while there is
    /// one, and else to the current tree.
    pub building: Option<u64>,
    /// How many trees were made. The latest has this number.
    pub made: u64,
    /// By number. A dropped one is not here, and its number is not given again.
    pub trees: Vec<Tree>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    pub number: u64,
    /// `None` for the first tree while there is no note.
    pub id: Option<TreeId>,
    /// How many of its summaries are to be written again. They hold until then.
    pub stale: u64,
    /// How many summaries can be written now. Others wait for these.
    pub due: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeChange {
    /// A tree is made that has no summary, and becomes the one being built. It is refused while there is
    /// one. One with this id that was made before stays as it is.
    New(TreeId),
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

/// Summaries that were written elsewhere, to add to a tree in this order: a summary after those that it was
/// made from.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSummaries {
    pub summaries: Vec<NewSummary>,
}

/// A summary that was written elsewhere. What it was made from is not known. The client gives its id, so
/// one that is sent again is known for what it is.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSummary {
    pub id: SummaryId,
    pub run: Run,
    /// It can be longer than a line is to be: a model that is asked for a shorter one does not always give it.
    pub text: String,
    #[serde(default)]
    pub writer: Writer,
    pub time: Timestamp,
    /// The name of the store that it was first written to, if that is another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Whether it is to be written again. It holds until then.
    #[serde(default)]
    pub is_stale: bool,
}

/// The answer to [`NewSummaries`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct AddedSummaries {
    /// How many of them were not there before.
    pub added: usize,
}
