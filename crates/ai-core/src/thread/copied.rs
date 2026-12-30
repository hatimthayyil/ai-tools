//! Which turns and items the segments of a thread have copies of, to be looked up by id. A thread can
//! have many, so an operation asks here and does not go through them.

use std::collections::HashMap;

use super::{Id, Segment, Turn};

/// By the id of each turn, and of each item, the session that it is of. It is of one session: an
/// operation refuses a session that has a turn or an item of another.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Copied {
    turns: HashMap<Id, Id>,
    items: HashMap<Id, Id>,
}

impl Copied {
    pub fn by<'a>(segments: impl IntoIterator<Item = &'a Segment>) -> Self {
        let mut copied = Self::default();
        for segment in segments {
            copied.add(segment.session_id, &segment.turns);
        }
        copied
    }

    /// Adds the turns of a session, and their items. Those that are there already may be among them.
    pub fn add(&mut self, session_id: Id, turns: &[Turn]) {
        for turn in turns {
            self.turns.insert(turn.id, session_id);
            let items = turn.items.iter().map(|item| (item.id, session_id));
            self.items.extend(items);
        }
    }

    pub fn has_turn(&self, id: Id) -> bool {
        self.turns.contains_key(&id)
    }

    pub fn has_item(&self, id: Id) -> bool {
        self.items.contains_key(&id)
    }

    /// Whether the turn is of a session other than this one.
    pub fn has_turn_of_another(&self, session_id: Id, turn_id: Id) -> bool {
        self.turns
            .get(&turn_id)
            .is_some_and(|its| *its != session_id)
    }

    /// Whether the item is of a session other than this one.
    pub fn has_item_of_another(&self, session_id: Id, item_id: Id) -> bool {
        self.items
            .get(&item_id)
            .is_some_and(|its| *its != session_id)
    }
}
