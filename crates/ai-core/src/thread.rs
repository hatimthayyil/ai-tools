//! A thread: one long conversation and all its work in progress.
//!
//! The Rust of `spec/thread/`. Each file but `refused.rs` and `copied.rs` has the name of the
//! specification's file that it follows, and each type and operation has its definition from there.
//!
//! There are two steps. The harness writes: its operations are methods that change the
//! [`Sessions`]. The thread copies: its operations are methods that change the [`Thread`], and are
//! given the sessions to read. So no operation changes both.
//!
//! An operation's condition is the method `can_…` beside it. An operation whose condition does not
//! hold is [`Refused`]: it changes nothing and says why. An operation also refuses an id that is
//! taken; its condition is not given the id.
//!
//! The caller gives the ids, and sees to it that no two things have the same one. It reads the
//! sessions from the harness's files, and must read a turn the same way each time. It gives an
//! operation each session as it is now: Land and Open a segment can shut out what a session has
//! said since it was read, and there is no error.

mod address;
mod branch;
mod branch_operations;
mod copied;
mod copy;
mod harness_operations;
mod number;
mod refused;
mod segment;
mod segment_operations;
mod session;
mod sidethread;
mod sidethread_operations;
mod thread_operations;
mod thread_segments;
mod trunk;
mod turn;

use std::collections::BTreeMap;

pub use self::{
    address::{
        Address, ItemAddress, NotAnAddress, Place, Run, TurnAddress, address_in_sidethread,
        address_of_branch, address_of_item, address_of_sidethread, address_on_branch,
        address_on_trunk,
    },
    branch::{Base, Branch, Name, Stack, view},
    number::{
        number_in_sidethread, number_in_turn, number_on_branch, number_on_trunk, own_turns_of,
        turns_on_trunk,
    },
    refused::Refused,
    segment::{Segment, turns_of},
    session::{Harness, Session, Sessions},
    sidethread::{Link, Sidethread},
    trunk::{LandedSegment, Trunk, segments_of_trunk, tip},
    turn::{Id, Item, State, Turn},
};

/// The version of the rules: of what the operations here do, and when they are refused. A record of an
/// operation carries it. It goes up when an operation that is given the same may end otherwise.
pub const RULES_VERSION: u32 = 1;

/// An id, a trunk, a set of branches, an ordered list of deleted branches, and a set of sidethreads.
/// No two of its branches and deleted branches have the same count. No two of its sidethreads have
/// the same count. The segments of a thread are those of its trunk, of the stacks of its branches
/// and deleted branches, and of its sidethreads.
///
/// Its parts are open to be read. Only the operations may change them: they keep an index of its turns
/// and items, which a change made past them would leave wrong, and nothing would tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: Id,
    pub trunk: Trunk,
    /// By id.
    pub branches: BTreeMap<Id, Branch>,
    /// In the order in which they were deleted.
    pub deleted_branches: Vec<Branch>,
    /// By id.
    pub sidethreads: BTreeMap<Id, Sidethread>,
    /// The turns and items that its segments have. The operations keep it.
    copied: copied::Copied,
}

impl Thread {
    /// The branch with this id. A deleted branch is not one of the thread's branches.
    fn branch(&self, id: Id) -> Result<&Branch, Refused> {
        self.branches.get(&id).ok_or(Refused::NoBranch(id))
    }

    /// The same, to be changed.
    fn branch_mut(&mut self, id: Id) -> Result<&mut Branch, Refused> {
        self.branches.get_mut(&id).ok_or(Refused::NoBranch(id))
    }
}
