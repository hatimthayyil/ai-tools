//! Where each item of a thread is, and how a person is told of it.

use std::collections::HashMap;

use ai_core::thread_v1::{Id, Segment, item_number, segments_of_trunk, turn_number, view};

use super::Shape;

/// What holds an item, and numbers its turn. A branch and a sidethread are told by their ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

impl Place {
    /// The place of an item that comes after this one, at the end of its segment. One that `opens` a turn is
    /// its first.
    pub fn next(self, opens: bool) -> Place {
        let (turn, item) = match opens {
            true => (self.turn + 1, 0),
            false => (self.turn, self.item + 1),
        };
        Place {
            before: self.before + 1,
            turn,
            item,
            ..self
        }
    }
}

impl Shape {
    /// What the harness calls a session.
    pub fn name(&self, session: Id) -> &str {
        self.names.get(&session).map_or("?", String::as_str)
    }

    // Every address that a person reads is made by these three, as the table of concepts has it: `b0.12.3`.

    /// The address of a branch or a sidethread: a letter and its count. What is on the trunk has numbers alone,
    /// so the trunk has none.
    pub fn holder(&self, holder: Holder) -> String {
        match holder {
            Holder::Trunk => String::new(),
            // A reading starts the one branch.
            Holder::Branch(_) => "b0".into(),
            // The reading starts them in the order in which they were started, so its place is its count.
            Holder::Sidethread(id) => {
                let count = self.thread.sidethreads.iter().position(|s| s.id == id);
                count.map_or("s?".into(), |count| format!("s{count}"))
            }
        }
    }

    pub fn turn(&self, holder: Holder, turn: usize) -> String {
        match self.holder(holder) {
            of if of.is_empty() => turn.to_string(),
            of => format!("{of}.{turn}"),
        }
    }

    /// The address of the item at `place`.
    pub fn address(&self, place: &Place) -> String {
        format!("{}.{}", self.turn(place.holder, place.turn), place.item)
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
