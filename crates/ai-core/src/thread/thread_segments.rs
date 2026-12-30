//! The segments of a thread, wherever they are: on the trunk, in the stacks of its branches and
//! deleted branches, and in its sidethreads. And what they hold of a session.

use std::collections::HashSet;

use super::{
    Branch, Id, Item, Refused, Segment, Session, Sessions, State, Thread, Turn, copied::Copied,
    copy::is_copy_of, segment::turns_of, segments_of_trunk,
};

impl Thread {
    /// The branches and the deleted branches of the thread.
    pub(super) fn branches_and_deleted(&self) -> impl Iterator<Item = &Branch> {
        self.branches.values().chain(&self.deleted_branches)
    }

    /// The segments of the thread. Those of one session are in the order in which they were opened.
    pub(super) fn segments(&self) -> impl Iterator<Item = &Segment> {
        let on_stacks = self.branches_and_deleted().flat_map(|branch| &branch.stack);
        let of_sidethreads = self
            .sidethreads
            .values()
            .map(|sidethread| &sidethread.segment);
        segments_of_trunk(&self.trunk)
            .chain(on_stacks)
            .chain(of_sidethreads)
    }

    /// The segments of the thread that name the session with this id, in the order in which they were
    /// opened.
    fn segments_of(&self, session_id: Id) -> impl Iterator<Item = &Segment> {
        self.segments()
            .filter(move |segment| segment.session_id == session_id)
    }

    /// Whether some segment of the thread names the session with this id.
    pub(super) fn is_session_named(&self, session_id: Id) -> bool {
        self.segments_of(session_id).next().is_some()
    }

    /// The session with this id, for an operation to read. Every operation that reads a session
    /// gets it here.
    ///
    /// It must be as the thread has copied it: its first turns are those that the thread has of it,
    /// and no segment of another session has any of its turns or items. In the specification this is always so, because
    /// nothing but the harness's operations changes a session. Here the caller reads the session
    /// again from the harness's files each time. If it is not as it was, a sync would drop what the
    /// thread holds, and later words would be passed over as if they were there. So the operation
    /// is refused.
    pub(super) fn read_session<'s>(
        &self,
        sessions: &'s Sessions,
        id: Id,
    ) -> Result<&'s Session, Refused> {
        let session = sessions.get(id).ok_or(Refused::NoSession(id))?;
        let mut turns = session.turns.iter();
        for copy in turns_of(self.segments_of(id)) {
            if !turns.next().is_some_and(|turn| is_copy_of(copy, turn)) {
                return Err(Refused::SessionHasChanged(id));
            }
        }
        for turn in &session.turns {
            if self.copied.has_turn_of_another(id, turn.id) {
                return Err(Refused::TurnIsInTwoSessions(turn.id));
            }
            let is_of_another = |item: &&Item| self.copied.has_item_of_another(id, item.id);
            if let Some(item) = turn.items.iter().find(is_of_another) {
                return Err(Refused::ItemIsInTwoSessions(item.id));
            }
        }
        Ok(session)
    }

    /// Whether every turn of a session has a copy in the thread.
    pub(super) fn is_all_in(&self, session: &Session) -> bool {
        session
            .turns
            .iter()
            .all(|turn| self.copied.has_turn(turn.id))
    }

    /// The turns of a session that no segment of the thread has a copy of, but for the segment with
    /// this id if one is given. They are in the session's order.
    ///
    /// The session is one that [`Self::read_session`] gave, so no segment of another session has any of
    /// its turns.
    pub(super) fn turns_outside<'s>(
        &self,
        session: &'s Session,
        but_for: Option<Id>,
    ) -> Vec<&'s Turn> {
        let named = self.segments_of(session.id);
        let others = named.filter(|segment| Some(segment.id) != but_for);
        let copies: HashSet<Id> = turns_of(others).map(|turn| turn.id).collect();
        let is_outside = |turn: &&Turn| !copies.contains(&turn.id);
        session.turns.iter().filter(is_outside).collect()
    }

    /// Whether an open segment of the thread, of this session, is as Sync would make it.
    pub(super) fn is_as_sync_would_make_it(&self, open: &Segment, session: &Session) -> bool {
        open.turns
            .iter()
            .eq(self.turns_outside(session, Some(open.id)))
    }

    /// Whether no segment of the thread has this id, so that a new one can have it.
    pub(super) fn is_new_segment(&self, id: Id) -> Result<(), Refused> {
        if self.segments().any(|segment| segment.id == id) {
            return Err(Refused::IdIsTaken(id));
        }
        Ok(())
    }

    pub(super) fn open_segments(&self) -> impl Iterator<Item = &Segment> {
        self.segments()
            .filter(|segment| segment.state == State::Open)
    }

    /// The open segment with this id.
    pub(super) fn open_segment_by_id(&self, id: Id) -> Result<&Segment, Refused> {
        self.open_segments()
            .find(|open| open.id == id)
            .ok_or(Refused::NoOpenSegment(id))
    }

    /// The same, to be changed where it is: in the stack of one of the branches, or in one of the
    /// sidethreads. The trunk and the deleted branches have no open segment. The index comes with it,
    /// to be changed too.
    pub(super) fn open_segment_by_id_mut(
        &mut self,
        id: Id,
    ) -> Result<(&mut Segment, &mut Copied), Refused> {
        let on_stacks = self
            .branches
            .values_mut()
            .flat_map(|branch| &mut branch.stack);
        let of_sidethreads = self
            .sidethreads
            .values_mut()
            .map(|sidethread| &mut sidethread.segment);
        on_stacks
            .chain(of_sidethreads)
            .find(|segment| segment.id == id && segment.state == State::Open)
            .map(|open| (open, &mut self.copied))
            .ok_or(Refused::NoOpenSegment(id))
    }
}

/// The ids of the items of a segment, in all its turns.
pub(super) fn item_ids_of_segment(segment: &Segment) -> impl Iterator<Item = Id> {
    let items = segment.turns.iter().flat_map(|turn| &turn.items);
    items.map(|item| item.id)
}
