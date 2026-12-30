//! The operations on a thread's sidethreads: Start a sidethread and Add a link. Start a sidethread
//! reads the sessions. Both change the thread and no session. No operation ends a sidethread's
//! segment.

use super::{
    Id, Refused, Segment, Session, Sessions, Sidethread, State, Thread, sidethread::has_link_of,
    thread_segments::item_ids_of_segment,
};

impl Thread {
    pub fn can_start_sidethread(
        &self,
        sessions: &Sessions,
        session_id: Id,
        sender_id: Id,
    ) -> Result<(), Refused> {
        let session = self.read_session(sessions, session_id)?;
        if self.is_session_named(session_id) {
            return Err(Refused::SessionHasItsPlace(session_id));
        }
        first_item_of(session)?;
        if !self.copied.has_item(sender_id) {
            return Err(Refused::NoOtherItem(sender_id));
        }
        Ok(())
    }

    /// Start a sidethread: adds a sidethread to a thread. Its count is how many sidethreads the
    /// thread had before it. Its segment is open, names a session that no segment of the thread
    /// names and that has an item, and holds a whole copy of each of that session's turns. It has
    /// one link, which holds the id of that session's first item and the id of an item of another
    /// segment of the thread.
    ///
    /// For the caller to see to: that no other thread has the session, and that the sender is the
    /// item that the subagent or fork was sent from. The thread only knows that it has the item.
    pub fn start_sidethread(
        &mut self,
        sessions: &Sessions,
        session_id: Id,
        sender_id: Id,
        sidethread_id: Id,
        segment_id: Id,
    ) -> Result<(), Refused> {
        self.can_start_sidethread(sessions, session_id, sender_id)?;
        self.is_new_segment(segment_id)?;
        if self.sidethreads.contains_key(&sidethread_id) {
            return Err(Refused::IdIsTaken(sidethread_id));
        }
        let session = self.read_session(sessions, session_id)?;
        let sidethread = Sidethread {
            id: sidethread_id,
            count: self.sidethreads.len(),
            segment: Segment {
                id: segment_id,
                session_id,
                state: State::Open,
                turns: session.turns.clone(),
            },
            links: vec![(first_item_of(session)?, sender_id)],
        };
        self.copied.add(session_id, &sidethread.segment.turns);
        self.sidethreads.insert(sidethread_id, sidethread);
        Ok(())
    }

    pub fn can_add_link(
        &self,
        sidethread_id: Id,
        inside_id: Id,
        outside_id: Id,
    ) -> Result<(), Refused> {
        let sidethread = self
            .sidethreads
            .get(&sidethread_id)
            .ok_or(Refused::NoSidethread(sidethread_id))?;
        let has = |id| item_ids_of_segment(&sidethread.segment).any(|its| its == id);
        if !has(inside_id) {
            return Err(Refused::NotInTheSidethread(inside_id));
        }
        if has(outside_id) || !self.copied.has_item(outside_id) {
            return Err(Refused::NoOtherItem(outside_id));
        }
        if has_link_of(self.sidethreads.values(), inside_id, outside_id) {
            return Err(Refused::AlreadyLinked(inside_id, outside_id));
        }
        Ok(())
    }

    /// Add a link: adds a link to the end of a sidethread's links, if no sidethread of the thread
    /// has a link of the same two ids. The link holds the id of an item of the sidethread's segment
    /// and the id of an item of another segment of the thread.
    pub fn add_link(
        &mut self,
        sidethread_id: Id,
        inside_id: Id,
        outside_id: Id,
    ) -> Result<(), Refused> {
        self.can_add_link(sidethread_id, inside_id, outside_id)?;
        let sidethread = self
            .sidethreads
            .get_mut(&sidethread_id)
            .ok_or(Refused::NoSidethread(sidethread_id))?;
        sidethread.links.push((inside_id, outside_id));
        Ok(())
    }
}

/// The id of a session's first item. A turn has an item, so a session has one when it has a turn.
fn first_item_of(session: &Session) -> Result<Id, Refused> {
    let first = session.turns.first().and_then(|turn| turn.items.first());
    first
        .map(|item| item.id)
        .ok_or(Refused::SessionIsSilent(session.id))
}
