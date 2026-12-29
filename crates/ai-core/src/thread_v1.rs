//! The first version of the thread model, frozen. Only the prototype reader (`src/thread/shape`)
//! and pages (`src/app/shape`) use it, and it goes when they are rewritten. Its specification was
//! `spec/thread/` as of commit `4f01c363d`; the test that replayed that specification is gone with
//! it. The current model is [`crate::thread`].
//!
//! A thread is one long conversation and all its work in progress. Each file but `refused.rs` has
//! the name of the specification's file that it follows, and each type and act has its definition
//! from there.
//!
//! An act is a method that changes the [`Thread`]. Its condition is the method `can_…` beside it.
//! An act whose condition does not hold is [`Refused`] and changes nothing. The caller gives the
//! ids.
//!
//! The sessions stay with the harness, so they are not here. A type may not enforce all of its
//! definition: that no two things have the same id is up to the caller.

mod branch;
mod branch_acts;
mod number;
mod refused;
mod segment;
mod segment_acts;
mod sidethread;
mod sidethread_acts;
mod thread_acts;
mod thread_segments;
mod trunk;
mod turn;
mod turn_acts;

use std::collections::BTreeMap;

pub use self::{
    branch::{Base, Branch, Stack, view},
    number::{item_number, segment_number, turn_number},
    refused::Refused,
    segment::{Segment, State},
    sidethread::{Link, Sidethread},
    trunk::{LandedSegment, Trunk, segments_of_trunk, tip},
    turn::{Id, Item, Turn},
};

/// An id, a trunk, a set of branches, an ordered list of deleted branches, and a set of
/// sidethreads. Each of its branches has its own name. Each deleted branch has the name it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: Id,
    pub trunk: Trunk,
    /// By name, so that no two have the same one.
    pub branches: BTreeMap<String, Branch>,
    /// Each with the name it had, in the order in which they were deleted. Two of them may have had
    /// the same name.
    pub deleted_branches: Vec<(String, Branch)>,
    /// A set: their order has no meaning. `==` does compare it.
    pub sidethreads: Vec<Sidethread>,
}
