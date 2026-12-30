//! A session: one continuous context, which belongs to a harness.

use std::collections::{BTreeMap, BTreeSet};

use super::{Id, Turn};

/// A program that runs the assistant.
pub type Harness = String;

/// An id, a harness, a key given by that harness, and an ordered list of turns. No other session
/// has the same harness and key. Only its last turn may be open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: Id,
    pub harness: Harness,
    pub key: String,
    pub turns: Vec<Turn>,
    /// The ids of the turns. A look-up here does not go through the turns, which can be many.
    pub(super) turn_ids: BTreeSet<Id>,
    /// The ids of the items of all the turns.
    pub(super) item_ids: BTreeSet<Id>,
}

impl Session {
    /// Takes the sets of ids from the turns. From here on the harness's operations keep them.
    pub fn new(id: Id, harness: Harness, key: String, turns: Vec<Turn>) -> Self {
        let items = turns.iter().flat_map(|turn| &turn.items);
        Self {
            turn_ids: turns.iter().map(|turn| turn.id).collect(),
            item_ids: items.map(|item| item.id).collect(),
            id,
            harness,
            key,
            turns,
        }
    }
}

/// A set of sessions, by id.
///
/// Only the harness's operations change it, and they are its only methods that do. An operation of
/// a thread is given it to read. So whoever reads a harness's files repeats here what the harness
/// did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sessions {
    pub(super) by_id: BTreeMap<Id, Session>,
    /// The keys of the sessions of each harness.
    pub(super) keys: BTreeMap<Harness, BTreeSet<String>>,
}

impl Sessions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: Id) -> Option<&Session> {
        self.by_id.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Session> {
        self.by_id.values()
    }
}
