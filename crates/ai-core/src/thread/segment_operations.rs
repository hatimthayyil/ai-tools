//! The operations that take in what the harness wrote: Open a segment and Sync. They read the
//! sessions and change the thread.

use super::{Id, Refused, Segment, Sessions, State, Thread, Turn, branch::open_segment_of};

impl Thread {
    pub fn can_open_segment(
        &self,
        sessions: &Sessions,
        branch_id: Id,
        session_id: Id,
    ) -> Result<(), Refused> {
        let stack = &self.branch(branch_id)?.stack;
        self.read_session(sessions, session_id)?;
        if open_segment_of(stack).is_some() {
            return Err(Refused::SegmentIsOpen(branch_id));
        }
        self.may_come_next_on(stack, sessions, session_id)
    }

    /// Whether the session with this id may be the session of a new segment, at the end of a stack
    /// of this thread.
    fn may_come_next_on(
        &self,
        stack: &[Segment],
        sessions: &Sessions,
        session_id: Id,
    ) -> Result<(), Refused> {
        let last = stack.last().map(|segment| segment.session_id);
        if last == Some(session_id) {
            return Ok(());
        }
        if self.is_session_named(session_id) {
            return Err(Refused::SessionHasItsPlace(session_id));
        }
        if let Some(last) = last
            && !self.is_all_in(self.read_session(sessions, last)?)
        {
            return Err(Refused::TurnsAreOutside(last));
        }
        Ok(())
    }

    /// Open a segment: on one of a thread's branches, if its stack has no open segment: adds an open
    /// segment to the end of the stack. If the stack was empty, its session is one that no other
    /// segment of the thread names. If not, its session is the one that the segment before it names;
    /// or, if every turn of that session has a copy in the thread, one that no other segment of the
    /// thread names. The new segment holds a whole copy of each turn of its session that no other
    /// segment of the thread has a copy of, in the session's order; there may be none.
    ///
    /// For the caller to see to:
    /// - No other thread has the session.
    /// - The session is not a subagent's. Such a session, once it has spoken on a branch, can never
    ///   become a sidethread.
    /// - Each session is given as it is now. When a newer session comes after an older one, a turn
    ///   that the older one has said since it was read is shut out, without an error.
    pub fn open_segment(
        &mut self,
        sessions: &Sessions,
        branch_id: Id,
        session_id: Id,
        segment_id: Id,
    ) -> Result<(), Refused> {
        self.can_open_segment(sessions, branch_id, session_id)?;
        self.is_new_segment(segment_id)?;
        let session = self.read_session(sessions, session_id)?;
        let segment = Segment {
            id: segment_id,
            session_id,
            state: State::Open,
            turns: copies(self.turns_outside(session, None)),
        };
        let branch = self.branches.get_mut(&branch_id);
        let branch = branch.ok_or(Refused::NoBranch(branch_id))?;
        self.copied.add(session_id, &segment.turns);
        branch.stack.push(segment);
        Ok(())
    }

    pub fn can_sync(&self, sessions: &Sessions, segment_id: Id) -> Result<(), Refused> {
        let open = self.open_segment_by_id(segment_id)?;
        self.read_session(sessions, open.session_id)?;
        Ok(())
    }

    /// Sync: on an open segment of a thread: makes its turns whole copies of those turns of its
    /// session that no other segment of the thread has a copy of, in the session's order.
    ///
    /// The segment is a branch's or a sidethread's. The operation is possible also when there is
    /// nothing to take in.
    pub fn sync(&mut self, sessions: &Sessions, segment_id: Id) -> Result<(), Refused> {
        self.can_sync(sessions, segment_id)?;
        let open = self.open_segment_by_id(segment_id)?;
        let session = self.read_session(sessions, open.session_id)?;
        let turns = self.turns_outside(session, Some(segment_id));
        // It has the first of them already. Only what the session has added is copied.
        let pairs = open.turns.iter().zip(&turns);
        let whole = pairs.take_while(|(copy, turn)| copy == *turn).count();
        let new = copies(turns.into_iter().skip(whole));
        let (open, copied) = self.open_segment_by_id_mut(segment_id)?;
        copied.add(session.id, &new);
        open.turns.truncate(whole);
        open.turns.extend(new);
        Ok(())
    }
}

/// Whole copies of some turns.
fn copies<'a>(turns: impl IntoIterator<Item = &'a Turn>) -> Vec<Turn> {
    turns.into_iter().cloned().collect()
}
