//! A thread: one long conversation and all its work in progress.
//!
//! The Rust of `spec/thread/`. Each file has the name of the specification's file that it
//! follows, and each type has its definition from there.
//!
//! The sessions stay with the harness, so they are not here. A type may not enforce all of its
//! definition: that no two things have the same id is up to the caller.

mod branch;
mod segment;
mod trunk;
mod turn;

use std::collections::BTreeMap;

pub use self::{
    branch::{Base, Branch, Stack},
    segment::{Segment, State},
    trunk::{LandedSegment, Trunk, segments_of_trunk, tip},
    turn::{Id, Item, Turn},
};

/// An id, a trunk and a set of branches. Each of its branches has its own name.
///
/// The specification's thread also has deleted branches and sidethreads. They are not here yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: Id,
    pub trunk: Trunk,
    /// By name, so that no two have the same one.
    pub branches: BTreeMap<String, Branch>,
}
