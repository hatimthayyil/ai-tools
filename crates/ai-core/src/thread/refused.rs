use std::{error::Error, fmt};

use super::Id;

/// Why an operation was not done. It changed nothing.
///
/// Each but the last four is a part of an operation's condition in the specification. Those four,
/// and `NoSession` where an operation only reads a session that the thread names, refuse what the
/// caller gave and what cannot be so there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another session of the harness has the key.
    KeyIsTaken,
    /// The last turn of this session is open.
    TurnIsOpen(Id),
    /// The last turn of this session is not open.
    NoOpenTurn(Id),
    /// None of the thread's branches has this id. A deleted branch may have it.
    NoBranch(Id),
    /// None of the thread's deleted branches has this id.
    NoDeletedBranch(Id),
    /// The stack of this branch has an open segment.
    SegmentIsOpen(Id),
    /// None of the thread's open segments has this id.
    NoOpenSegment(Id),
    /// This open segment is not as Sync would make it.
    SegmentIsBehind(Id),
    /// A segment of the thread names this session, which cannot open here.
    SessionHasItsPlace(Id),
    /// This session, the last on its branch, has a turn that no segment of the thread has a copy of.
    TurnsAreOutside(Id),
    /// This session has no item.
    SessionIsSilent(Id),
    /// None of the thread's sidethreads has this id.
    NoSidethread(Id),
    /// The sidethread does not have this item.
    NotInTheSidethread(Id),
    /// No other segment of the thread has this item.
    NoOtherItem(Id),
    /// A sidethread of the thread has a link of these two items.
    AlreadyLinked(Id, Id),
    /// This session is not among those given.
    NoSession(Id),
    /// This session does not begin with the turns that the thread has of it.
    SessionHasChanged(Id),
    /// This turn of the session has a copy in a segment of another session.
    TurnIsInTwoSessions(Id),
    /// This item of the session has a copy in a segment of another session.
    ItemIsInTwoSessions(Id),
    /// Another thing of the same kind has this id.
    IdIsTaken(Id),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::KeyIsTaken => write!(f, "another session of the harness has this key"),
            Self::TurnIsOpen(Id(id)) => write!(f, "the last turn of session {id} is open"),
            Self::NoOpenTurn(Id(id)) => write!(f, "session {id} has no open turn"),
            Self::NoBranch(Id(id)) => write!(f, "the thread has no branch {id}"),
            Self::NoDeletedBranch(Id(id)) => write!(f, "the thread has no deleted branch {id}"),
            Self::SegmentIsOpen(Id(id)) => write!(f, "branch {id} has an open segment"),
            Self::NoOpenSegment(Id(id)) => write!(f, "the thread has no open segment {id}"),
            Self::SegmentIsBehind(Id(id)) => {
                write!(
                    f,
                    "segment {id} does not hold all that its session has said"
                )
            }
            Self::SessionHasItsPlace(Id(id)) => {
                write!(
                    f,
                    "session {id} has its place in the thread, and cannot open here"
                )
            }
            Self::TurnsAreOutside(Id(id)) => {
                write!(f, "session {id} has turns that are not in the thread")
            }
            Self::SessionIsSilent(Id(id)) => write!(f, "session {id} has said nothing"),
            Self::NoSidethread(Id(id)) => write!(f, "the thread has no sidethread {id}"),
            Self::NotInTheSidethread(Id(id)) => write!(f, "item {id} is not in the sidethread"),
            Self::NoOtherItem(Id(id)) => {
                write!(f, "item {id} is in no other segment of the thread")
            }
            Self::AlreadyLinked(Id(one), Id(other)) => {
                write!(f, "items {one} and {other} are linked already")
            }
            Self::NoSession(Id(id)) => write!(f, "session {id} was not given"),
            Self::SessionHasChanged(Id(id)) => write!(
                f,
                "session {id} does not begin with the turns that the thread has of it"
            ),
            Self::TurnIsInTwoSessions(Id(id)) => {
                write!(f, "turn {id} has a copy in a segment of another session")
            }
            Self::ItemIsInTwoSessions(Id(id)) => {
                write!(f, "item {id} has a copy in a segment of another session")
            }
            Self::IdIsTaken(Id(id)) => write!(f, "the id {id} is taken"),
        }
    }
}

impl Error for Refused {}
