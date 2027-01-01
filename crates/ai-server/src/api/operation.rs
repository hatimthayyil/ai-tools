//! The operations that a client asks the server to do: those that `ai_core::thread` defines, and the naming
//! of a project. What the store records of them has the same form.
//!
//! The client gives the ids of what an operation makes. So a request can name what an earlier
//! operation in it made, and one that is sent again is known for what it is.

use serde::{Deserialize, Serialize};

use super::{
    BranchId, Content, ItemId, OperationId, ProjectId, SegmentId, SessionId, SidethreadId,
    ThreadId, TurnId,
};

/// `POST` with [`Operations`]: does them and records them. It answers with [`Done`], or with 409 and a
/// [`Refusal`] if one is refused. It answers 403, with the reason, where the store takes no operation at all,
/// and records nothing then.
pub const OPERATIONS: &str = "/v1/operations";

/// Operations to do one after another, up to the first that is refused.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operations {
    pub operations: Vec<Operation>,
}

/// The answer to [`Operations`] that were all done, now or before.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Done {
    pub done: usize,
}

/// The answer, with 409, to [`Operations`] of which one was refused.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Refusal {
    /// Why, in a sentence for the user.
    pub error: String,
    /// How many come before the refused one. They are done, and those after it are not.
    pub done: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    /// The content of an item is text, what the harness wrote character for character. Only ingest makes
    /// an item that points into the archive.
    Harness(HarnessOperation<String>),
    Thread(ThreadOperation),
    NameProject(NameProject),
}

/// What a harness did on a session of its own, read from what it wrote. `C` is how the content of an
/// item is held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessOperation<C = Content> {
    BeginSession(NewSession),
    BeginTurn(NewTurn<C>),
    AddItem(NewItem<C>),
    EndTurn(TurnEnd),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSession {
    pub id: SessionId,
    pub harness: String,
    /// The harness's own id of the session.
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTurn<C = Content> {
    pub id: TurnId,
    pub session: SessionId,
    pub first_item: Item<C>,
}

/// An item of the last turn of a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewItem<C = Content> {
    pub session: SessionId,
    pub item: Item<C>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnEnd {
    pub session: SessionId,
    pub turn: TurnId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item<C = Content> {
    pub id: ItemId,
    pub content: C,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadOperation {
    pub id: OperationId,
    pub thread: ThreadId,
    pub operation: OnThread,
}

/// What a [`ThreadOperation`] does to its thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum OnThread {
    /// Makes the thread. Its name is one that [`check_thread_name`](super::check_thread_name) takes, and that
    /// no other thread of the project has. For a child thread, `<thread>.<child>`, the project has the
    /// thread `<thread>`. So it is after a rename or a move.
    NewThread {
        name: String,
        project: ProjectId,
    },
    /// Refused, as a move is, while the thread has child threads: they are not carried along, and would be
    /// left without it.
    RenameThread {
        name: String,
    },
    /// Moves the thread to another project. It keeps its name.
    MoveThread {
        project: ProjectId,
    },
    StartBranch {
        branch: BranchId,
        name: String,
    },
    RenameBranch {
        branch: BranchId,
        name: String,
    },
    OpenSegment {
        branch: BranchId,
        session: SessionId,
        segment: SegmentId,
    },
    Sync {
        segment: SegmentId,
    },
    FoldBranch {
        branch: BranchId,
    },
    LandBranch {
        branch: BranchId,
    },
    DeleteBranch {
        branch: BranchId,
    },
    RestoreBranch {
        branch: BranchId,
    },
    StartSidethread {
        session: SessionId,
        /// The item that the subagent or fork was sent from.
        sender: ItemId,
        sidethread: SidethreadId,
        segment: SegmentId,
    },
    AddLink {
        sidethread: SidethreadId,
        inside: ItemId,
        outside: ItemId,
    },
}

/// Gives a project its name, in place of the one it had. The store knows a project by its id alone, so it can
/// have a name before it has a thread. The name is one that
/// [`check_project_name`](super::check_project_name) takes, and that no other project has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameProject {
    pub id: OperationId,
    pub project: ProjectId,
    pub name: String,
}

impl From<HarnessOperation<String>> for Operation {
    fn from(operation: HarnessOperation<String>) -> Operation {
        Operation::Harness(operation)
    }
}

impl From<HarnessOperation<String>> for HarnessOperation {
    fn from(operation: HarnessOperation<String>) -> HarnessOperation {
        match operation {
            HarnessOperation::BeginSession(new) => HarnessOperation::BeginSession(new),
            HarnessOperation::BeginTurn(new) => HarnessOperation::BeginTurn(NewTurn {
                id: new.id,
                session: new.session,
                first_item: new.first_item.into(),
            }),
            HarnessOperation::AddItem(new) => HarnessOperation::AddItem(NewItem {
                session: new.session,
                item: new.item.into(),
            }),
            HarnessOperation::EndTurn(end) => HarnessOperation::EndTurn(end),
        }
    }
}

impl From<Item<String>> for Item {
    fn from(Item { id, content }: Item<String>) -> Item {
        Item {
            id,
            content: content.into(),
        }
    }
}

impl From<ThreadOperation> for Operation {
    fn from(operation: ThreadOperation) -> Operation {
        Operation::Thread(operation)
    }
}

impl From<NameProject> for Operation {
    fn from(operation: NameProject) -> Operation {
        Operation::NameProject(operation)
    }
}
