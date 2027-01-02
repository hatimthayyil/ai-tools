//! Where a conversation of a thread works and where it lands. It works with the harness of the thread's latest
//! session, unless the reader chooses another, in the folder where that one began. It lands on a branch, in
//! the session that is open there or in a new one.

use std::{collections::HashSet, path::PathBuf, time::Duration};

use crate::{error, harness::Harness};
use ai_server::{
    api::{
        self, BranchId, LatestSession, OnThread, OperationId, Segment, SegmentId, SessionFile,
        ThreadId, ThreadOperation, TurnId, conversation::Landing,
    },
    client::{Client, Error},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// That of the latest session.
    pub harness: Harness,
    pub directory: PathBuf,
}

impl Place {
    /// That of a thread whose latest session is `latest`. The error says to the user what is not known.
    pub fn of(latest: Option<&LatestSession>) -> Result<Place, String> {
        let latest = latest.ok_or(
            "This thread has no session yet that would say in which folder to work, so it cannot be \
             written to from here.",
        )?;
        let harness = latest.harness.parse().map_err(|e| error::line(&e))?;
        let directory = latest.folder.clone().ok_or_else(|| {
            format!(
                "It is not known in which folder the latest session of this thread, of {harness}, began, \
                 and so not in which to work."
            )
        })?;
        Ok(Place { harness, directory })
    }
}

/// Where a conversation is to land that a message begins, and in which session.
pub struct Ground {
    pub landing: Landing,
    /// Whether the branch was made for it.
    pub is_new: bool,
    /// The session that it continues; a new one without it.
    pub continues: Option<Continued>,
}

pub struct Continued {
    /// The harness's own id of it.
    pub key: String,
    /// Where it began, where the server tells that: of the latest session of the thread alone.
    pub directory: Option<PathBuf>,
    /// The turns that its segment has.
    pub turns: HashSet<TurnId>,
}

/// Where a conversation with `harness` lands, sent from a page that shows the branch `shown` of the thread
/// `told`, or the trunk.
///
/// On the branch that is shown it goes on in the session that is open there, if that is one of `harness`,
/// whoever began it. A new session takes its place on a branch where no session is open: one that is new, was
/// folded or has landed. Elsewhere it gets a new branch: what is on the trunk is shared, a deleted branch takes
/// nothing, and to close another session's segment would shut out what that one still says. A new branch stands on the trunk as it is now.
pub fn ground(
    client: &Client,
    told: &api::Thread,
    shown: Option<BranchId>,
    harness: Harness,
    limit: Duration,
) -> Result<Ground, Error> {
    let landing = |branch, segment| Landing {
        thread: told.id,
        branch,
        segment,
    };
    let branch = told.branches.iter().find(|b| Some(b.id) == shown);
    if let Some(branch) = branch {
        let open = branch.stack.last().filter(|last| last.is_open);
        let continues = match open {
            Some(open) => continued(client, told, open, harness, limit)?,
            None => None,
        };
        if open.is_none() || continues.is_some() {
            let segment = open.map_or_else(SegmentId::new, |open| open.id);
            return Ok(Ground {
                landing: landing(branch.id, segment),
                is_new: false,
                continues,
            });
        }
    }
    let branch = BranchId::new();
    let name = String::new();
    on_thread(
        client,
        told.id,
        OnThread::StartBranch { branch, name },
        limit,
    )?;
    Ok(Ground {
        landing: landing(branch, SegmentId::new()),
        is_new: true,
        continues: None,
    })
}

/// Removes `branch`, which was made for a conversation that did not start, and so is empty.
pub fn remove(
    client: &Client,
    thread: ThreadId,
    branch: BranchId,
    limit: Duration,
) -> Result<(), Error> {
    on_thread(client, thread, OnThread::DeleteBranch { branch }, limit)
}

fn on_thread(
    client: &Client,
    thread: ThreadId,
    operation: OnThread,
    limit: Duration,
) -> Result<(), Error> {
    let id = OperationId::new();
    let operation = ThreadOperation {
        id,
        thread,
        operation,
    };
    client.operate(vec![operation.into()], limit)
}

/// The session of the segment `open` of the thread `told`, if it is one of `harness`.
fn continued(
    client: &Client,
    told: &api::Thread,
    open: &Segment,
    harness: Harness,
    limit: Duration,
) -> Result<Option<Continued>, Error> {
    let file = SessionFile::of(open.session);
    let mut sessions = client.archived_sessions(limit)?.into_iter();
    let session = sessions.find(|s| s.files.iter().any(|f| f.file == file));
    let latest = told.latest_session.as_ref();
    let latest = latest.filter(|latest| latest.id == open.session);
    let its = session.filter(|s| s.harness == harness.name());
    Ok(its.map(|session| Continued {
        key: session.key,
        directory: latest.and_then(|latest| latest.folder.clone()),
        turns: open.turns.iter().map(|turn| turn.id).collect(),
    }))
}

#[cfg(test)]
mod tests {
    use ai_server::api::SessionId;

    use super::*;

    #[test]
    fn it_says_why_the_folder_is_not_known() {
        let of = |harness: &str, folder: Option<&str>| LatestSession {
            id: SessionId::new(),
            harness: harness.into(),
            folder: folder.map(Into::into),
        };
        let why = |latest: Option<&LatestSession>| Place::of(latest).unwrap_err();
        assert!(why(None).contains("no session yet"));
        assert!(why(Some(&of("codex", None))).contains("not known in which folder"));
        assert!(why(Some(&of("abacus", Some("/kiln")))).contains("abacus"));
        let place = Place::of(Some(&of("codex", Some("/kiln")))).unwrap();
        assert_eq!(
            (place.harness, place.directory),
            (Harness::Codex, "/kiln".into())
        );
    }
}
