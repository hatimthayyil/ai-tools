//! The acts that add to an open segment: Add a turn and Add an item.
//!
//! The open segment is a branch's or a sidethread's. Both acts name it by its id, and do not ask
//! which it is.
//!
//! The turn or the item goes to the end of the segment's session too, which is for the caller to
//! see to.

use super::{Id, Item, Refused, Thread, Turn};

impl Thread {
    pub fn can_add_turn(&self, segment_id: Id) -> bool {
        self.open_segment_by_id(segment_id).is_some()
    }

    /// Add a turn: adds a turn to the end of an open segment. The turn holds one item.
    ///
    /// That the turn comes directly after the segment's last turn, in the segment's session, is for
    /// the caller to see to.
    pub fn add_turn(&mut self, segment_id: Id, turn_id: Id, first: Item) -> Result<(), Refused> {
        if !self.can_add_turn(segment_id) {
            return Err(Refused);
        }
        let open = self.open_segment_by_id_mut(segment_id).ok_or(Refused)?;
        open.turns.push(Turn {
            id: turn_id,
            items: vec![first],
        });
        Ok(())
    }

    /// The segment must have a last turn. Each has one, but the type does not say so.
    pub fn can_add_item(&self, segment_id: Id) -> bool {
        self.open_segment_by_id(segment_id)
            .is_some_and(|open| !open.turns.is_empty())
    }

    /// Add an item: adds an item to the end of the last turn of an open segment.
    pub fn add_item(&mut self, segment_id: Id, added: Item) -> Result<(), Refused> {
        if !self.can_add_item(segment_id) {
            return Err(Refused);
        }
        let open = self.open_segment_by_id_mut(segment_id).ok_or(Refused)?;
        let turn = open.turns.last_mut().ok_or(Refused)?;
        turn.items.push(added);
        Ok(())
    }
}
