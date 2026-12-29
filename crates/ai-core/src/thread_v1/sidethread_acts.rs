//! The acts on a thread's sidethreads: Start a sidethread and Add a link. No act ends a
//! sidethread's segment.

use super::{
    Id, Item, Refused, Segment, Sidethread, State, Thread, Turn, sidethread::has_link_of,
    thread_segments::item_ids_of_segment,
};

impl Thread {
    /// That the session has no turns yet, and that no other session has its harness and name, is
    /// for the caller to see to.
    pub fn can_start_sidethread(&self, sender_id: Id, session_id: Id) -> bool {
        self.open_segments()
            .flat_map(item_ids_of_segment)
            .any(|id| id == sender_id)
            && !self.is_session_named(session_id)
    }

    /// Start a sidethread: adds a sidethread to a thread. Its segment is open and holds one turn,
    /// which holds one item. Its session is one that no segment of the thread names, and holds this
    /// turn only. It has one link, which holds the ids of this item and of an item of another open
    /// segment of the thread.
    ///
    /// The link's other item is the sender: the one that the subagent or fork was sent from.
    /// That the turn is added to the session is for the caller to see to.
    pub fn start_sidethread(
        &mut self,
        sender_id: Id,
        session_id: Id,
        sidethread_id: Id,
        segment_id: Id,
        turn_id: Id,
        first: Item,
    ) -> Result<(), Refused> {
        if !self.can_start_sidethread(sender_id, session_id) {
            return Err(Refused);
        }
        let links = vec![(sender_id, first.id)];
        self.sidethreads.push(Sidethread {
            id: sidethread_id,
            segment: Segment {
                id: segment_id,
                session_id,
                state: State::Open,
                turns: vec![Turn {
                    id: turn_id,
                    items: vec![first],
                }],
            },
            links,
        });
        Ok(())
    }

    /// The item inside must be in the sidethread's segment. The item outside must be in any other
    /// segment of the thread, open or ended.
    pub fn can_add_link(&self, sidethread_id: Id, inside_id: Id, outside_id: Id) -> bool {
        self.sidethreads
            .iter()
            .find(|sidethread| sidethread.id == sidethread_id)
            .is_some_and(|sidethread| {
                let has = |id| item_ids_of_segment(&sidethread.segment).any(|its| its == id);
                has(inside_id) && !has(outside_id)
            })
            && self.item_ids().any(|id| id == outside_id)
            && !has_link_of(&self.sidethreads, inside_id, outside_id)
    }

    /// Add a link: adds a link to the end of a sidethread's links, if no sidethread of the thread
    /// has a link of the same two ids.
    pub fn add_link(
        &mut self,
        sidethread_id: Id,
        inside_id: Id,
        outside_id: Id,
    ) -> Result<(), Refused> {
        if !self.can_add_link(sidethread_id, inside_id, outside_id) {
            return Err(Refused);
        }
        let sidethread = self
            .sidethreads
            .iter_mut()
            .find(|sidethread| sidethread.id == sidethread_id)
            .ok_or(Refused)?;
        sidethread.links.push((inside_id, outside_id));
        Ok(())
    }
}
