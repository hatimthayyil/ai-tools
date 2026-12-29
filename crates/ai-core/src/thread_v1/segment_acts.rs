//! The act that adds a segment to a stack: Open a segment.

use super::{Id, Item, Refused, Segment, State, Thread, Turn, branch::has_open_segment};

impl Thread {
    /// The turns are all those that the session has, as its harness has them. A session that goes
    /// on must begin with the turns that the thread has of it, unchanged. After them come those
    /// that wait in the harness, if any: said after a fold, or while the branch was deleted.
    ///
    /// For the caller to see to: that these are all the turns of the session, that one which goes
    /// on has the harness and the name it had, and that no other session has its harness and name.
    /// Whether another thread has the session is not asked.
    pub fn can_open_segment(&self, name: &str, session_id: Id, session_turns: &[Turn]) -> bool {
        self.branches.get(name).is_some_and(|branch| {
            !has_open_segment(&branch.stack)
                && (!self.is_session_named(session_id)
                    || (is_session_named_last(&branch.stack, session_id)
                        && goes_on_from(session_turns, known_turns(&branch.stack, session_id))))
        })
    }

    /// Open a segment: on one of a thread's branches, if its stack has no open segment: adds an
    /// open segment to the end of the stack. Its session is one that no segment of the thread
    /// names, or the one that the last segment of the stack names. The segment holds the turns of
    /// that session that are in no segment, and one new turn, which holds one item. The new turn is
    /// added to the end of the session.
    ///
    /// That the new turn is added to the session is for the caller to see to.
    pub fn open_segment(
        &mut self,
        name: &str,
        session_id: Id,
        session_turns: Vec<Turn>,
        segment_id: Id,
        turn_id: Id,
        first: Item,
    ) -> Result<(), Refused> {
        if !self.can_open_segment(name, session_id, &session_turns) {
            return Err(Refused);
        }
        let mut turns = self.turns_outside(session_turns);
        turns.push(Turn {
            id: turn_id,
            items: vec![first],
        });
        let branch = self.branches.get_mut(name).ok_or(Refused)?;
        branch.stack.push(Segment {
            id: segment_id,
            session_id,
            state: State::Open,
            turns,
        });
        Ok(())
    }
}

/// Whether the last segment of a stack names this session.
fn is_session_named_last(stack: &[Segment], session_id: Id) -> bool {
    stack
        .last()
        .is_some_and(|segment| segment.session_id == session_id)
}

/// The turns that the thread has of the session that the last segment of a stack names. All of its
/// segments are in that stack.
fn known_turns(stack: &[Segment], session_id: Id) -> impl Iterator<Item = &Turn> {
    stack
        .iter()
        .filter(move |segment| segment.session_id == session_id)
        .flat_map(|segment| &segment.turns)
}

/// Whether the turns of a session begin with the known ones, unchanged.
fn goes_on_from<'a>(session_turns: &[Turn], mut known: impl Iterator<Item = &'a Turn>) -> bool {
    let mut turns = session_turns.iter();
    known.all(|turn| turns.next() == Some(turn))
}
