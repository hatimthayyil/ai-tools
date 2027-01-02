//! How the session of a conversation comes to be open on a branch: in the segment that its [`Landing`]
//! names.
//!
//! A new session takes the place of the one that is open there. That one's turn ends, as the next turn of the
//! branch begins; its segment takes in all that it said, and is ended by a fold. What it says after that
//! reaches no thread.

use ai_core::thread::{Segment, State};
use anyhow::Result;

use super::{Store, do_and_record, ingest::session_of, model::Model};
use crate::api::{
    ConversationId, HarnessOperation, ItemId, NewSession, OnThread, Operation, OperationId,
    SessionId, ThreadOperation, TurnEnd, conversation::Landing,
};

impl Store {
    /// Why the session that `harness` names `key`, or a new one without a key, could not be opened as
    /// `landing` says, if it could not. A new one takes the place of the one that is open there. It changes
    /// nothing.
    pub fn could_land(
        &self,
        landing: &Landing,
        harness: &str,
        key: Option<&str>,
    ) -> Result<Result<(), String>> {
        let is_new = key.is_none();
        // A harness has no session of such a name.
        let key = key.map_or_else(|| ConversationId::new().to_string(), str::to_owned);
        let session = NewSession {
            id: session_of(harness, &key),
            harness: harness.to_owned(),
            key,
        };
        self.read(|model| {
            let before = model.open_on(landing).filter(|_| is_new);
            Ok(model.could_land(landing, session, before.map(|its| its.id)))
        })
    }

    /// Opens the session as `landing` says, unless an open segment of that branch names it. Where the open
    /// one names the session `before`, this one takes its place. Refused, it changes nothing and says why.
    pub fn land(
        &self,
        landing: &Landing,
        session: SessionId,
        before: Option<SessionId>,
    ) -> Result<Result<(), String>> {
        self.change(|change| {
            if change.model.has_landed(landing, session) {
                return Ok(Ok(()));
            }
            if let Err(why) = change.model.is_free(landing, session) {
                return Ok(Err(why));
            }
            let steps = change.model.opens(landing, session, before);
            // Refused on the way, it would leave what was done before that.
            if steps.len() > 1
                && let Err(why) = change.model.on_a_copy(None, &steps)
            {
                return Ok(Err(why));
            }
            Ok(do_and_record(change, &steps)?.map_err(|refusal| refusal.error))
        })
    }

    /// The session that is open on the branch of `landing`.
    pub fn open_on(&self, landing: &Landing) -> Result<Option<NewSession>> {
        self.read(|model| Ok(model.open_on(landing)))
    }

    /// The items of each turn that will stand before a new session on the branch of `landing`: first those of the
    /// trunk below the branch. Where a session is open there, the fold that ends it brings the branch to the
    /// trunk's tip. `None` if there is no such branch.
    pub fn items_before(&self, landing: &Landing) -> Result<Option<Vec<Vec<ItemId>>>> {
        self.read(|model| {
            let is_to_fold = model.open_segment(landing).is_some();
            Ok(model.items_on(landing.thread, landing.branch, is_to_fold))
        })
    }

    /// The items of each turn of a session, in their order.
    pub fn items_of(&self, session: SessionId) -> Result<Vec<Vec<ItemId>>> {
        self.read(|model| Ok(model.items_of(session)))
    }
}

impl Model {
    fn open_segment(&self, landing: &Landing) -> Option<&Segment> {
        let last = self.branch(landing.thread, landing.branch)?.stack.last();
        last.filter(|its| its.state == State::Open)
    }

    fn open_on(&self, landing: &Landing) -> Option<NewSession> {
        self.session(self.open_segment(landing)?.session_id)
    }

    /// Whether the open segment of the branch names the session.
    fn has_landed(&self, landing: &Landing, session: SessionId) -> bool {
        let open = self.open_segment(landing);
        open.is_some_and(|its| self.is(its.session_id, session))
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

    /// The operations that open the session, one after another, in place of `before` if that is open there.
    fn opens(
        &self,
        landing: &Landing,
        session: SessionId,
        before: Option<SessionId>,
    ) -> Vec<Operation> {
        let on_thread = |operation| {
            Operation::Thread(ThreadOperation {
                id: OperationId::new(),
                thread: landing.thread,
                operation,
            })
        };
        let mut steps = Vec::new();
        if let Some(before) = before
            && let Some(open) = self.open_segment(landing)
            && self.is(open.session_id, before)
        {
            if let Some(turn) = self.open_turn(before) {
                let session = before;
                steps.push(HarnessOperation::EndTurn(TurnEnd { session, turn }).into());
            }
            let segment = self.segment_id(open);
            steps.push(on_thread(OnThread::Sync { segment }));
            let branch = landing.branch;
            steps.push(on_thread(OnThread::FoldBranch { branch }));
        }
        steps.push(on_thread(OnThread::OpenSegment {
            branch: landing.branch,
            session,
            segment: landing.segment,
        }));
        steps
    }

    /// Opens the session on a copy.
    fn could_land(
        &self,
        landing: &Landing,
        session: NewSession,
        before: Option<SessionId>,
    ) -> Result<(), String> {
        let id = session.id;
        if self.has_landed(landing, id) {
            return Ok(());
        }
        self.is_free(landing, id)?;
        self.on_a_copy(Some(session), &self.opens(landing, id, before))
    }
}
