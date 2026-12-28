//! Where each item of a thread is, and how a person is told of it.

use std::collections::HashMap;

use ai_core::thread::{Id, Segment, item_number, segments_of_trunk, turn_number, view};

use super::Shape;

/// What holds an item, and numbers its turn. A branch and a sidethread are told by their ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Trunk,
    Branch(Id),
    Sidethread(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub holder: Holder,
    /// The number of its segment.
    pub segment: usize,
    /// How many items of its segment are before it.
    pub before: usize,
    pub turn: usize,
    pub item: usize,
}

/// The number of an item, from its turn's and its own. Every number of an item that a person reads is made
/// here; [`Shape::address`] adds the name of what holds it.
pub fn number(turn: usize, item: usize) -> String {
    format!("{turn}.{item}")
}

impl Shape {
    /// What the harness calls a session.
    pub fn name(&self, session: Id) -> &str {
        self.names.get(&session).map_or("?", String::as_str)
    }

    pub fn holder(&self, holder: Holder) -> &str {
        let thread = &self.thread;
        let name = match holder {
            Holder::Trunk => Some("trunk"),
            Holder::Branch(id) => {
                let deleted = thread.deleted_branches.iter().map(|(name, b)| (name, b));
                let mut all = thread.branches.iter().chain(deleted);
                all.find(|(_, b)| b.id == id).map(|(name, _)| name.as_str())
            }
            Holder::Sidethread(id) => {
                let sidethread = thread.sidethreads.iter().find(|s| s.id == id);
                sidethread.map(|s| self.name(s.segment.session_id))
            }
        };
        name.unwrap_or("?")
    }

    /// The address of the item at `place`, for someone who reads what `within` holds.
    pub fn address(&self, place: &Place, within: Holder) -> String {
        let number = number(place.turn, place.item);
        match place.holder == within {
            true => number,
            false => format!("{} {number}", self.holder(place.holder)),
        }
    }

    /// Where each item is, as the model numbers it.
    pub fn places(&self) -> HashMap<Id, Place> {
        let mut places = HashMap::new();
        let mut add = |holder, segments: Vec<&Segment>| {
            for (segment, of) in segments.iter().enumerate() {
                let mut before = 0;
                for turn in &of.turns {
                    let number = turn_number(segments.iter().copied(), turn.id);
                    for item in &turn.items {
                        if let Some((turn, item_number)) = number.zip(item_number(turn, item.id)) {
                            let place = Place {
                                holder,
                                segment,
                                before,
                                turn,
                                item: item_number,
                            };
                            places.insert(item.id, place);
                        }
                        before += 1;
                    }
                }
            }
        };
        let thread = &self.thread;
        for sidethread in &thread.sidethreads {
            let holder = Holder::Sidethread(sidethread.id);
            add(holder, vec![&sidethread.segment]);
        }
        let deleted = thread.deleted_branches.iter().map(|(_, b)| b);
        for branch in thread.branches.values().chain(deleted) {
            let holder = Holder::Branch(branch.id);
            add(holder, view(&thread.trunk, branch).collect());
        }
        // What is on the trunk is told of there, not in each branch that sees it.
        add(Holder::Trunk, segments_of_trunk(&thread.trunk).collect());
        places
    }
}
