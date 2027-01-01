//! What the core asks for. The requests for data go to the server and are answered; the others go to
//! the page and are not. Each of the two is numbered from 1.

use crux_core::{
    OperationKind, Request, capability::Operation, operation, render::RenderOperation,
};

use crate::{
    index::{Project, ThreadKey},
    list::{BlockId, BranchKey, Reading},
};

/// One thing for the program around the core to do. The core returns them in the order to do them.
#[derive(Debug)]
pub enum Effect {
    /// The view changed. There is none when it did not.
    Render(Request<RenderOperation>),
    ReadIndex(Request<ReadIndex>),
    ReadList(Request<ReadList>),
    BringIntoSight(Request<BringIntoSight>),
}

/// Asks for every project and thread, in any order. Asked once, at the start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadIndex {
    pub number: u64,
}

/// Asks for what was read of a thread, once a part of it is read too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadList {
    pub number: u64,
    pub thread: ThreadKey,
    pub part: Part,
    /// The branch to read from now on, where the reader has asked for one.
    pub branch: Option<BranchKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Its end, as nothing was read of it.
    End,
    /// What it has gained at its end.
    News,
    /// More of it, before what was read.
    Earlier,
}

/// Asks the page to show this block of the list shown whole or, when it is taller than the screen,
/// to fill the screen with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BringIntoSight {
    pub number: u64,
    pub block: BlockId,
}

impl Operation for ReadIndex {
    type Output = Result<Vec<Project>, String>;
    const KIND: Option<OperationKind> = Some(OperationKind::Request);
}

impl operation::Request for ReadIndex {}

impl Operation for ReadList {
    type Output = Result<Reading, String>;
    const KIND: Option<OperationKind> = Some(OperationKind::Request);
}

impl operation::Request for ReadList {}

impl Operation for BringIntoSight {
    type Output = ();
    const KIND: Option<OperationKind> = Some(OperationKind::Notify);
}

impl operation::Notify for BringIntoSight {}

impl crux_core::Effect for Effect {}

impl From<Request<RenderOperation>> for Effect {
    fn from(request: Request<RenderOperation>) -> Effect {
        Effect::Render(request)
    }
}

impl From<Request<ReadIndex>> for Effect {
    fn from(request: Request<ReadIndex>) -> Effect {
        Effect::ReadIndex(request)
    }
}

impl From<Request<ReadList>> for Effect {
    fn from(request: Request<ReadList>) -> Effect {
        Effect::ReadList(request)
    }
}

impl From<Request<BringIntoSight>> for Effect {
    fn from(request: Request<BringIntoSight>) -> Effect {
        Effect::BringIntoSight(request)
    }
}
