//! How the session of a conversation comes to be open on a branch: in the segment that its [`Landing`]
//! names.

use ai_core::thread::State;
use anyhow::Result;

use super::{Store, ingest::session_of, model::Model};
use crate::api::{
    ConversationId, ItemId, NewSession, OnThread, OperationId, SessionId, ThreadOperation,
    conversation::Landing,
};

impl Store {
    /// Why the session that `harness` names `key`, or a new one without a key, could not be opened as
    /// `landing` says, if it could not. It changes nothing.
    pub fn could_land(
        &self,
        landing: &Landing,
        harness: &str,
        key: Option<&str>,
    ) -> Result<Result<(), String>> {
        // A harness has no session of such a name.
        let key = key.map_or_else(|| ConversationId::new().to_string(), str::to_owned);
        let session = NewSession {
            id: session_of(harness, &key),
            harness: harness.to_owned(),
            key,
        };
        self.read(|model| Ok(model.could_land(landing, session)))
    }

    /// Opens the session as `landing` says, unless an open segment of that branch names it. Refused, it
    /// changes nothing and says why.
    pub fn land(&self, landing: &Landing, session: SessionId) -> Result<Result<(), String>> {
        self.change(|change| {
            if change.model.has_landed(landing, session) {
                return Ok(Ok(()));
            }
            match change.model.is_free(landing, session) {
                Ok(()) => change.thread(&opens(landing, session)),
                refused => Ok(refused),
            }
        })
    }

    /// The items of each turn of a session, in their order.
    pub fn items_of(&self, session: SessionId) -> Result<Vec<Vec<ItemId>>> {
        self.read(|model| Ok(model.items_of(session)))
    }
}

/// The operation that opens the session.
fn opens(landing: &Landing, session: SessionId) -> ThreadOperation {
    ThreadOperation {
        id: OperationId::new(),
        thread: landing.thread,
        operation: OnThread::OpenSegment {
            branch: landing.branch,
            session,
            segment: landing.segment,
        },
    }
}

impl Model {
    /// Whether the open segment of the branch names the session.
    fn has_landed(&self, landing: &Landing, session: SessionId) -> bool {
        let Some(branch) = self.branch(landing.thread, landing.branch) else {
            return false;
        };
        let last = branch.stack.last();
        last.is_some_and(|its| its.state == State::Open && self.is(its.session_id, session))
    }

    /// Refuses a segment that is there already, which `ai_core` would refuse by its id alone.
    fn is_free(&self, landing: &Landing, session: SessionId) -> Result<(), String> {
        match self.record_of(landing.segment) {
            None => Ok(()),
            Some(_) => Err(format!(
                "the segment {} is there already, and is not open on that branch for the session {session}",
                landing.segment
            )),
        }
    }

    /// Opens the session on a copy.
    fn could_land(&self, landing: &Landing, session: NewSession) -> Result<(), String> {
        let id = session.id;
        if self.has_landed(landing, id) {
            return Ok(());
        }
        self.is_free(landing, id)?;
        self.on_a_copy(session, &opens(landing, id))
    }
}
